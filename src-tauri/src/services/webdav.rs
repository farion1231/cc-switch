//! WebDAV HTTP transport layer.
//!
//! Low-level HTTP primitives for WebDAV operations (PUT, GET, HEAD, MKCOL, PROPFIND).
//! The sync protocol logic lives in [`super::webdav_sync`].

use bytes::Bytes;
use reqwest::{Method, RequestBuilder, StatusCode, Url};
use std::error::Error;
use std::time::Duration;

use crate::error::AppError;
use crate::proxy::http_client;
use crate::services::sync_protocol::{
    transfer_timeout, transport_failure_reason, TRANSFER_IDLE_TIMEOUT,
};
use futures::StreamExt;

const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Auth pair: `(username, Some(password))`.
pub type WebDavAuth = Option<(String, Option<String>)>;

// ─── WebDAV extension methods ────────────────────────────────

fn method_propfind() -> Method {
    Method::from_bytes(b"PROPFIND").expect("PROPFIND is a valid HTTP method")
}

fn method_mkcol() -> Method {
    Method::from_bytes(b"MKCOL").expect("MKCOL is a valid HTTP method")
}

// ─── URL utilities ───────────────────────────────────────────

/// Parse and validate a WebDAV base URL (must be http or https).
pub fn parse_base_url(raw: &str) -> Result<Url, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::localized(
            "webdav.base_url.required",
            "WebDAV 地址不能为空",
            "WebDAV URL is required.",
        ));
    }
    let url = Url::parse(trimmed).map_err(|e| {
        AppError::localized(
            "webdav.base_url.invalid",
            format!("WebDAV 地址无效: {e}"),
            format!("Invalid WebDAV URL: {e}"),
        )
    })?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        _ => Err(AppError::localized(
            "webdav.base_url.scheme_invalid",
            "WebDAV 仅支持 http/https 地址",
            "WebDAV URL must use http or https.",
        )),
    }
}

/// Build a full URL from a base URL string and path segments.
///
/// Each segment is individually percent-encoded by the `url` crate.
pub fn build_remote_url(base_url: &str, segments: &[String]) -> Result<String, AppError> {
    let mut url = parse_base_url(base_url)?;
    {
        let mut path = url.path_segments_mut().map_err(|_| {
            AppError::localized(
                "webdav.base_url.unusable",
                "WebDAV 地址格式不支持追加路径",
                "WebDAV URL format does not support appending path segments.",
            )
        })?;
        path.pop_if_empty();
        for seg in segments {
            path.push(seg);
        }
    }
    Ok(url.to_string())
}

/// Split a slash-delimited path into non-empty segments.
pub fn path_segments(raw: &str) -> impl Iterator<Item = &str> {
    raw.trim_matches('/').split('/').filter(|s| !s.is_empty())
}

// ─── Auth ────────────────────────────────────────────────────

/// Build auth from username/password. Returns `None` if username is blank.
pub fn auth_from_credentials(username: &str, password: &str) -> WebDavAuth {
    let user = username.trim();
    if user.is_empty() {
        return None;
    }
    Some((user.to_string(), Some(password.to_string())))
}

/// Apply Basic-Auth to a request builder if auth is present.
fn apply_auth(builder: RequestBuilder, auth: &WebDavAuth) -> RequestBuilder {
    match auth {
        Some((user, pass)) => builder.basic_auth(user, pass.as_deref()),
        None => builder,
    }
}

fn webdav_transport_error(
    key: &'static str,
    op_zh: &str,
    op_en: &str,
    target_url: &str,
    err: reqwest::Error,
) -> AppError {
    let (zh_reason, en_reason) = transport_failure_reason(err);

    let safe_url = redact_url(target_url);
    AppError::localized(
        key,
        format!("WebDAV {op_zh}失败（{zh_reason}）: {safe_url}"),
        format!("WebDAV {op_en} failed ({en_reason}): {safe_url}"),
    )
}

fn webdav_stalled_error(key: &'static str, op_zh: &str, op_en: &str, target_url: &str) -> AppError {
    let secs = TRANSFER_IDLE_TIMEOUT.as_secs();
    let safe_url = redact_url(target_url);
    AppError::localized(
        key,
        format!("WebDAV {op_zh}失败（{secs} 秒未收到数据）: {safe_url}"),
        format!("WebDAV {op_en} failed (no data received for {secs}s): {safe_url}"),
    )
}

// ─── HTTP operations ─────────────────────────────────────────

/// Test WebDAV connectivity via PROPFIND Depth=0 on the base URL.
pub async fn test_connection(base_url: &str, auth: &WebDavAuth) -> Result<(), AppError> {
    let url = parse_base_url(base_url)?;
    let client = http_client::get();

    let resp = apply_auth(
        client
            .request(method_propfind(), url)
            .header("Depth", "0")
            .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS)),
        auth,
    )
    .send()
    .await
    .map_err(|e| {
        webdav_transport_error(
            "webdav.connection_failed",
            "连接",
            "connection",
            base_url,
            e,
        )
    })?;

    if resp.status().is_success() || resp.status() == StatusCode::MULTI_STATUS {
        return Ok(());
    }
    Err(webdav_status_error("PROPFIND", resp.status(), base_url))
}

/// Ensure a chain of remote directories exists.
///
/// Uses optimistic MKCOL: try creating first, fall back to PROPFIND verification
/// on ambiguous responses. This halves the round-trips vs PROPFIND-first approach.
pub async fn ensure_remote_directories(
    base_url: &str,
    segments: &[String],
    auth: &WebDavAuth,
) -> Result<(), AppError> {
    if segments.is_empty() {
        return Ok(());
    }
    let client = http_client::get();

    for depth in 1..=segments.len() {
        let prefix = &segments[..depth];
        let url = build_remote_url(base_url, prefix)?;
        let dir_url = if url.ends_with('/') {
            url
        } else {
            format!("{url}/")
        };

        let resp = apply_auth(
            client
                .request(method_mkcol(), &dir_url)
                .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS)),
            auth,
        )
        .send()
        .await
        .map_err(|e| {
            webdav_transport_error(
                "webdav.mkcol_failed",
                "MKCOL 请求",
                "MKCOL request",
                &dir_url,
                e,
            )
        })?;

        let status = resp.status();
        match status {
            s if s == StatusCode::CREATED || s.is_success() => {
                log::info!("[WebDAV] MKCOL ok: {}", redact_url(&dir_url));
            }
            // Ambiguous — verify directory actually exists via PROPFIND.
            // Some servers (e.g. several NAS WebDAV implementations) return
            // `400 Bad Request` when MKCOL targets a path that already exists
            // (e.g. an existing shared folder root) instead of the standard
            // `405 Method Not Allowed`. Treat it as ambiguous and confirm with
            // PROPFIND rather than failing outright.
            s if s == StatusCode::METHOD_NOT_ALLOWED
                || s == StatusCode::CONFLICT
                || s == StatusCode::BAD_REQUEST
                || s.is_redirection() =>
            {
                if !propfind_exists(&client, &dir_url, auth).await? {
                    return Err(webdav_status_error("MKCOL", status, &dir_url));
                }
            }
            _ => {
                return Err(webdav_status_error("MKCOL", status, &dir_url));
            }
        }
    }
    Ok(())
}

/// Check an immutable object's length before reusing it in a new snapshot.
pub(crate) async fn resource_has_size(
    url: &str,
    auth: &WebDavAuth,
    expected: u64,
) -> Result<bool, AppError> {
    let response = apply_auth(
        http_client::get()
            .head(url)
            .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS)),
        auth,
    )
    .send()
    .await
    .map_err(|e| {
        webdav_transport_error(
            "webdav.connection_failed",
            "HEAD 请求",
            "HEAD request",
            url,
            e,
        )
    })?;
    match response.status() {
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => {
            Ok(false)
        }
        status if status.is_success() => Ok(response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            == Some(expected)),
        status => Err(webdav_status_error("HEAD", status, url)),
    }
}

/// PUT bytes to a remote WebDAV URL.
pub async fn put_bytes(
    url: &str,
    auth: &WebDavAuth,
    bytes: Vec<u8>,
    content_type: &str,
) -> Result<(), AppError> {
    put_bytes_with_client(&http_client::get(), url, auth, bytes, content_type).await
}

async fn put_bytes_with_client(
    client: &reqwest::Client,
    url: &str,
    auth: &WebDavAuth,
    bytes: Vec<u8>,
    content_type: &str,
) -> Result<(), AppError> {
    let timeout = transfer_timeout(bytes.len() as u64);
    let bytes = Bytes::from(bytes);
    let request = || {
        apply_auth(
            client
                .put(url)
                .header("Content-Type", content_type)
                .timeout(timeout)
                .body(bytes.clone()),
            auth,
        )
    };
    let mut result = request().send().await;
    // PUT replaces the same resource. Its immutable body can be replayed once after a dropped response.
    if result.as_ref().is_err_and(is_incomplete_http_response) {
        result = request().send().await;
    }
    let resp = result.map_err(|e| {
        webdav_transport_error("webdav.put_failed", "PUT 请求", "PUT request", url, e)
    })?;

    if resp.status().is_success() {
        return Ok(());
    }
    Err(webdav_status_error("PUT", resp.status(), url))
}

fn is_incomplete_http_response(error: &reqwest::Error) -> bool {
    let mut source = error.source();
    while let Some(cause) = source {
        if cause
            .downcast_ref::<hyper::Error>()
            .is_some_and(hyper::Error::is_incomplete_message)
        {
            return true;
        }
        source = cause.source();
    }
    false
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConditionalPutResult {
    Written,
    PreconditionFailed,
}

pub(crate) fn is_strong_etag(value: &str) -> bool {
    value.len() >= 2
        && value.starts_with('"')
        && value.ends_with('"')
        && value[1..value.len() - 1]
            .bytes()
            .all(|byte| byte >= 0x21 && byte != b'"' && byte != 0x7f)
}

/// A failed response can hide a successful commit, so callers reconcile its identity.
pub(crate) async fn put_bytes_conditional(
    url: &str,
    auth: &WebDavAuth,
    bytes: Vec<u8>,
    expected_etag: Option<&str>,
) -> Result<ConditionalPutResult, AppError> {
    put_bytes_conditional_with_client(&http_client::get(), url, auth, bytes, expected_etag).await
}

async fn put_bytes_conditional_with_client(
    client: &reqwest::Client,
    url: &str,
    auth: &WebDavAuth,
    bytes: Vec<u8>,
    expected_etag: Option<&str>,
) -> Result<ConditionalPutResult, AppError> {
    let request = client
        .put(url)
        .header("Content-Type", "application/octet-stream")
        .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS))
        .body(bytes);
    let request = match expected_etag {
        Some(etag) if is_strong_etag(etag) => request.header("If-Match", etag),
        Some(_) => return Err(conditional_writes_unsupported()),
        None => request.header("If-None-Match", "*"),
    };
    let response = apply_auth(request, auth).send().await.map_err(|error| {
        webdav_transport_error(
            "webdav.put_failed",
            "条件 PUT 请求",
            "conditional PUT request",
            url,
            error,
        )
    })?;
    if response.status() == StatusCode::PRECONDITION_FAILED {
        return Ok(ConditionalPutResult::PreconditionFailed);
    }
    if response.status().is_success() {
        return Ok(ConditionalPutResult::Written);
    }
    Err(webdav_status_error(
        "conditional PUT",
        response.status(),
        url,
    ))
}

pub(crate) fn conditional_writes_unsupported() -> AppError {
    AppError::localized(
        "webdav.sync.conditional_writes_unsupported",
        "WebDAV 服务未通过强 ETag 和条件写入验证，无法安全执行双向同步。",
        "The WebDAV server did not pass strong ETag and conditional-write verification required for safe bidirectional sync.",
    )
}

/// Probe a unique disposable resource, leaving published snapshots untouched.
pub(crate) async fn verify_conditional_writes(
    probe_url: &str,
    auth: &WebDavAuth,
) -> Result<(), AppError> {
    let outcome = async {
        let first = b"cc-switch-conditional-probe-1".to_vec();
        let second = b"cc-switch-conditional-probe-2".to_vec();
        if put_bytes_conditional(probe_url, auth, first.clone(), None).await?
            != ConditionalPutResult::Written
        {
            return Err(conditional_writes_unsupported());
        }
        let Some((bytes, Some(etag))) = get_bytes(probe_url, auth, 1024).await? else {
            return Err(conditional_writes_unsupported());
        };
        if bytes != first || !is_strong_etag(&etag) {
            return Err(conditional_writes_unsupported());
        }
        let stale_etag = format!("\"cc-switch-{}\"", uuid::Uuid::new_v4());
        for condition in [None, Some(stale_etag.as_str())] {
            if put_bytes_conditional(probe_url, auth, second.clone(), condition).await?
                != ConditionalPutResult::PreconditionFailed
            {
                return Err(conditional_writes_unsupported());
            }
        }
        if put_bytes_conditional(probe_url, auth, second.clone(), Some(&etag)).await?
            != ConditionalPutResult::Written
        {
            return Err(conditional_writes_unsupported());
        }
        let Some((bytes, Some(next_etag))) = get_bytes(probe_url, auth, 1024).await? else {
            return Err(conditional_writes_unsupported());
        };
        if bytes != second || !is_strong_etag(&next_etag) || next_etag == etag {
            return Err(conditional_writes_unsupported());
        }
        if put_bytes_conditional(probe_url, auth, first, Some(&etag)).await?
            != ConditionalPutResult::PreconditionFailed
        {
            return Err(conditional_writes_unsupported());
        }
        if get_bytes(probe_url, auth, 1024)
            .await?
            .map(|(bytes, _)| bytes)
            != Some(second)
        {
            return Err(conditional_writes_unsupported());
        }
        Ok(())
    }
    .await;
    let cleanup = apply_auth(
        http_client::get()
            .delete(probe_url)
            .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS)),
        auth,
    )
    .send()
    .await;
    if cleanup.is_err() {
        log::debug!("[WebDAV] Could not remove disposable conditional-write probe");
    }
    outcome
}

/// GET bytes from a remote WebDAV URL. Returns `None` on 404.
///
/// On success returns `(body_bytes, optional_etag)`.
pub async fn get_bytes(
    url: &str,
    auth: &WebDavAuth,
    max_bytes: usize,
) -> Result<Option<(Vec<u8>, Option<String>)>, AppError> {
    let client = http_client::get();
    let request = apply_auth(
        client.get(url).timeout(transfer_timeout(max_bytes as u64)),
        auth,
    );
    let resp = tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, request.send())
        .await
        .map_err(|_| webdav_stalled_error("webdav.get_failed", "GET 请求", "GET request", url))?
        .map_err(|e| {
            webdav_transport_error("webdav.get_failed", "GET 请求", "GET request", url, e)
        })?;

    if resp.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(webdav_status_error("GET", resp.status(), url));
    }
    ensure_content_length_within_limit(resp.headers(), max_bytes, url)?;

    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let mut bytes = Vec::new();
    let mut stream = resp.bytes_stream();
    // Slow transfers may run long; only a stretch without any data fails them.
    while let Some(chunk) = tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, stream.next())
        .await
        .map_err(|_| {
            webdav_stalled_error(
                "webdav.response_read_failed",
                "读取响应",
                "response read",
                url,
            )
        })?
    {
        let chunk = chunk.map_err(|e| {
            AppError::localized(
                "webdav.response_read_failed",
                format!("读取 WebDAV 响应失败: {e}"),
                format!("Failed to read WebDAV response: {e}"),
            )
        })?;
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(response_too_large_error(url, max_bytes));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Some((bytes, etag)))
}

// ─── Internal helpers ────────────────────────────────────────

/// PROPFIND Depth=0 to check if a remote resource exists.
async fn propfind_exists(
    client: &reqwest::Client,
    url: &str,
    auth: &WebDavAuth,
) -> Result<bool, AppError> {
    let resp = apply_auth(
        client
            .request(method_propfind(), url)
            .header("Depth", "0")
            .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS)),
        auth,
    )
    .send()
    .await;
    match resp {
        Ok(r) => Ok(r.status().is_success() || r.status() == StatusCode::MULTI_STATUS),
        Err(e) => {
            log::warn!(
                "[WebDAV] PROPFIND check failed for {}: {e}",
                redact_url(url)
            );
            Ok(false)
        }
    }
}

// ─── Service detection & error helpers ───────────────────────

/// Check if a URL points to Jianguoyun (坚果云).
pub fn is_jianguoyun(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_lowercase()))
        .map(|host| host.contains("jianguoyun.com") || host.contains("nutstore"))
        .unwrap_or(false)
}

/// Build an `AppError` with service-specific hints for WebDAV failures.
pub fn webdav_status_error(op: &str, status: StatusCode, url: &str) -> AppError {
    let safe_url = redact_url(url);
    let mut zh = format!("WebDAV {op} 失败: {status} ({safe_url})");
    let mut en = format!("WebDAV {op} failed: {status} ({safe_url})");
    let jgy = is_jianguoyun(url);

    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        if jgy {
            zh.push_str("。坚果云请使用「第三方应用密码」，并确认地址指向 /dav/ 下的目录。");
            en.push_str(
                ". For Jianguoyun, use an app-specific password and ensure the URL points under /dav/.",
            );
        } else {
            zh.push_str("。请检查 WebDAV 用户名、密码及目录读写权限。");
            en.push_str(". Please check WebDAV username/password and directory permissions.");
        }
    } else if jgy && (status == StatusCode::NOT_FOUND || status.is_redirection()) {
        zh.push_str("。坚果云常见原因：地址不在 /dav/ 可写目录下。");
        en.push_str(". Common Jianguoyun cause: URL is outside a writable /dav/ directory.");
    } else if op == "MKCOL" && status == StatusCode::CONFLICT {
        if jgy {
            zh.push_str("。坚果云不允许自动创建顶层文件夹，请先在网页端手动创建后重试。");
            en.push_str(
                ". Jianguoyun does not allow creating top-level folders automatically; create it manually first.",
            );
        } else {
            zh.push_str("。请确认上级目录存在。");
            en.push_str(". Please ensure the parent directory exists.");
        }
    }

    AppError::localized("webdav.http.status", zh, en)
}

fn redact_url(raw: &str) -> String {
    crate::redact_url_for_log(raw)
}

fn response_too_large_error(url: &str, max_bytes: usize) -> AppError {
    let max_mb = max_bytes / 1024 / 1024;
    AppError::localized(
        "webdav.response_too_large",
        format!(
            "WebDAV 响应体超过上限（{} MB）: {}",
            max_mb,
            redact_url(url)
        ),
        format!(
            "WebDAV response body exceeds limit ({} MB): {}",
            max_mb,
            redact_url(url)
        ),
    )
}

fn ensure_content_length_within_limit(
    headers: &reqwest::header::HeaderMap,
    max_bytes: usize,
    url: &str,
) -> Result<(), AppError> {
    let Some(content_length) = headers.get(reqwest::header::CONTENT_LENGTH) else {
        return Ok(());
    };
    let Ok(raw) = content_length.to_str() else {
        return Ok(());
    };
    let Ok(value) = raw.parse::<u64>() else {
        return Ok(());
    };
    if value > max_bytes as u64 {
        return Err(response_too_large_error(url, max_bytes));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderValue, CONTENT_LENGTH};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn conditional_updates_require_a_strong_quoted_etag() {
        for value in ["\"abc\"", "\"\"", "\"opaque-tag!\""] {
            assert!(is_strong_etag(value));
        }
        for value in ["abc", "W/\"abc\"", "\"a b\"", "\"a\r\nb\"", "\"a\"b\""] {
            assert!(!is_strong_etag(value));
        }
    }

    #[tokio::test]
    async fn conditional_put_does_not_replay_after_a_lost_commit_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/head.json", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut line = String::new();
            let mut saw_precondition = false;
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line.to_ascii_lowercase().starts_with("if-match: \"old\"") {
                    saw_precondition = true;
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = [0; 4];
            reader.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"head");
            assert!(saw_precondition);
            drop(reader);
            socket.shutdown().await.unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(200), listener.accept())
                    .await
                    .is_err()
            );
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert!(put_bytes_conditional_with_client(
            &client,
            &url,
            &None,
            b"head".to_vec(),
            Some("\"old\"")
        )
        .await
        .is_err());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn put_retries_once_after_an_incomplete_http_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/backup.sql", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                assert_eq!(line, "PUT /backup.sql HTTP/1.1\r\n");
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = [0; 4];
                reader.read_exact(&mut body).await.unwrap();
                assert_eq!(&body, b"data");
                if attempt == 1 {
                    socket
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .await
                        .unwrap();
                }
                socket.shutdown().await.unwrap();
            }
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            put_bytes_with_client(&client, &url, &None, b"data".to_vec(), "application/sql")
                .await
                .unwrap();
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[test]
    fn build_remote_url_encodes_path_segments() {
        let url = build_remote_url(
            "https://dav.example.com/remote.php/dav/files/demo/",
            &[
                "cc switch-sync".to_string(),
                "v2".to_string(),
                "db-v6".to_string(),
                "default profile".to_string(),
                "manifest.json".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(
            url,
            "https://dav.example.com/remote.php/dav/files/demo/cc%20switch-sync/v2/db-v6/default%20profile/manifest.json"
        );
        assert!(!url.contains("//cc"), "should not have double-slash");
    }

    #[test]
    fn is_jianguoyun_detects_correctly() {
        assert!(is_jianguoyun("https://dav.jianguoyun.com/dav"));
        assert!(is_jianguoyun("https://dav.jianguoyun.com/dav/folder"));
        assert!(!is_jianguoyun("https://nextcloud.example.com/dav"));
    }

    #[test]
    fn path_segments_splits_correctly() {
        let segs: Vec<_> = path_segments("/a/b/c/").collect();
        assert_eq!(segs, vec!["a", "b", "c"]);

        let segs: Vec<_> = path_segments("single").collect();
        assert_eq!(segs, vec!["single"]);

        let segs: Vec<_> = path_segments("").collect();
        assert!(segs.is_empty());
    }

    #[test]
    fn auth_from_credentials_trims_and_rejects_blank() {
        assert!(auth_from_credentials("  ", "pass").is_none());
        let auth = auth_from_credentials(" user ", "pass");
        assert_eq!(auth, Some(("user".to_string(), Some("pass".to_string()))));
    }

    #[test]
    fn redact_url_hides_credentials_and_query_values() {
        // userinfo 与整个 query 一并剥离，host+path 保留用于诊断。
        let redacted = redact_url("https://alice:secret@example.com:8443/dav?token=abc&foo=1");
        assert_eq!(redacted, "https://example.com:8443/dav");
        assert!(!redacted.contains("secret"));
        assert!(!redacted.contains("abc"));
    }

    #[test]
    fn ensure_content_length_within_limit_accepts_missing_or_small_values() {
        let empty = HeaderMap::new();
        assert!(
            ensure_content_length_within_limit(&empty, 1024, "https://dav.example.com").is_ok()
        );

        let mut small = HeaderMap::new();
        small.insert(CONTENT_LENGTH, HeaderValue::from_static("1024"));
        assert!(
            ensure_content_length_within_limit(&small, 1024, "https://dav.example.com").is_ok()
        );
    }

    #[test]
    fn ensure_content_length_within_limit_rejects_oversized_values() {
        let mut large = HeaderMap::new();
        large.insert(CONTENT_LENGTH, HeaderValue::from_static("2048"));

        let err = ensure_content_length_within_limit(&large, 1024, "https://dav.example.com")
            .expect_err("oversized response should be rejected");
        assert!(
            err.to_string().contains("too large") || err.to_string().contains("超过"),
            "unexpected error: {err}"
        );
    }
}
