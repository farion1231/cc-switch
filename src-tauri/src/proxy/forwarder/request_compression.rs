//! Responses 请求体的 zstd 压缩和上游 413 恢复。
//!
//! Codex 直连官方时自己会压缩请求体；经本地路由时入口要解压才能读写 JSON，出口再压回去，
//! 否则每轮都把整段历史按明文上传。压缩只改传输形态，解压后逐字节不变。
//!
//! 只有确认支持的上游首发压缩体。其余 Responses 端点先发原文，明确拒绝体积后才尝试压缩。

use super::*;
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

/// 小于这个大小不压：省下的流量抵不上多一次被拒重发的风险。
const MIN_BODY_BYTES: usize = 64 * 1024;
/// 超过这个大小放到阻塞线程池压，不占用异步线程。
const OFFLOAD_BODY_BYTES: usize = 1024 * 1024;
/// 和 Codex 客户端一致（`zstd::stream::encode_all`，级别 3）。
const ZSTD_LEVEL: i32 = 3;
/// 等拒绝响应的正文最多多久。
const REJECTION_BODY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const MAX_PLAIN_SESSIONS: usize = 1024;

/// 压缩请求被拒、原文却成功的会话。拒绝由历史里的某段内容引起，之后每轮都会重发它，
/// 所以这些会话直接发原文，不再每轮多传一次。
static PLAIN_SESSIONS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

impl RequestForwarder {
    /// 发送一个准备好的请求。上游是 ChatGPT 官方 Responses 端点时压缩请求体。
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_upstream(
        &self,
        url: &str,
        target_for_log: &str,
        method: &http::Method,
        headers: http::HeaderMap,
        extensions: &Extensions,
        body_bytes: Vec<u8>,
        request_is_streaming: bool,
        preserve_exact_header_case: bool,
        deadline: Option<tokio::time::Instant>,
        provider_proxy_url: Option<&str>,
    ) -> Result<ProxyResponse, ProxyError> {
        let compress = method == http::Method::POST && accepts_zstd_request(url);
        self.send_maybe_compressed(
            compress,
            url,
            target_for_log,
            method,
            headers,
            extensions,
            body_bytes,
            request_is_streaming,
            preserve_exact_header_case,
            deadline,
            provider_proxy_url,
        )
        .await
    }

    /// `compress` 为真时先发压缩体；上游因为压缩拒绝就用原文重发一次。
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_maybe_compressed(
        &self,
        compress: bool,
        url: &str,
        target_for_log: &str,
        method: &http::Method,
        headers: http::HeaderMap,
        extensions: &Extensions,
        body_bytes: Vec<u8>,
        request_is_streaming: bool,
        preserve_exact_header_case: bool,
        deadline: Option<tokio::time::Instant>,
        provider_proxy_url: Option<&str>,
    ) -> Result<ProxyResponse, ProxyError> {
        let send = |headers: http::HeaderMap, body: Bytes| {
            self.send_once(
                url,
                target_for_log,
                method,
                headers,
                extensions,
                body,
                request_is_streaming,
                preserve_exact_header_case,
                deadline,
                provider_proxy_url,
            )
        };
        let plain = Bytes::from(body_bytes);
        if plain.len() < MIN_BODY_BYTES || headers.contains_key(http::header::CONTENT_ENCODING) {
            return send(headers, plain).await;
        }

        // 第三方网关可能限制线上字节数。只对已明确拒绝的大请求尝试一次，
        // 不重放超时或已经开始的流，也不在官方端点的原文回退后再次压缩。
        let original = if !compress {
            if method != http::Method::POST
                || !url.parse::<http::Uri>().is_ok_and(|uri| {
                    crate::proxy::providers::is_codex_responses_endpoint(uri.path())
                })
            {
                return send(headers, plain).await;
            }
            let response = send(headers.clone(), plain.clone()).await?;
            if response.status() != http::StatusCode::PAYLOAD_TOO_LARGE
                || response.headers().contains_key(http::header::RETRY_AFTER)
            {
                return Ok(response);
            }
            Some(response)
        } else if self.sends_plain_body() {
            return send(headers, plain).await;
        } else {
            None
        };
        let Some(compressed) = zstd_body(&plain).await else {
            return match original {
                Some(response) => Ok(response),
                None => send(headers, plain).await,
            };
        };
        log::info!(
            "[Forwarder] 请求体已用 zstd 压缩: {} -> {} 字节",
            plain.len(),
            compressed.len()
        );
        let mut zstd_headers = headers.clone();
        zstd_headers.remove(http::header::CONTENT_LENGTH);
        zstd_headers.insert(
            http::header::CONTENT_ENCODING,
            http::HeaderValue::from_static("zstd"),
        );
        let response = send(zstd_headers, compressed.into()).await?;
        if let Some(original) = original {
            // 没有协商编码的新端点可能把压缩体当成非法 JSON；保留原始 413 及其恢复指引。
            return match response.status() {
                http::StatusCode::BAD_REQUEST
                | http::StatusCode::UNSUPPORTED_MEDIA_TYPE
                | http::StatusCode::UNPROCESSABLE_ENTITY => Ok(original),
                _ => Ok(response),
            };
        }
        let (response, rejected) = detect_compression_rejection(response).await;
        if !rejected {
            return Ok(response);
        }

        log::warn!(
            "[Forwarder] 上游拒绝了压缩的请求体（HTTP {}），改用原文重发一次",
            response.status().as_u16()
        );
        let retried = send(headers, plain).await?;
        // 原文也失败说明问题不在压缩，下一轮照常压。
        if retried.status().is_success() {
            self.remember_plain_body();
        }
        Ok(retried)
    }

    fn sends_plain_body(&self) -> bool {
        self.session_client_provided
            && PLAIN_SESSIONS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains(&self.session_id)
    }

    /// 会话 ID 是本地生成的就不记：下一轮对不上。
    fn remember_plain_body(&self) {
        if !self.session_client_provided {
            return;
        }
        let mut sessions = PLAIN_SESSIONS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if sessions.len() >= MAX_PLAIN_SESSIONS {
            sessions.clear();
        }
        sessions.insert(self.session_id.clone());
    }
}

/// 确认收 zstd 请求体的端点。只有对话本身：Codex 对 `/responses/compact`、图片、搜索
/// 这些端点也发明文。
pub(super) fn accepts_zstd_request(url: &str) -> bool {
    let Ok(uri) = url.parse::<http::Uri>() else {
        return false;
    };
    uri.scheme_str() == Some("https")
        && uri
            .host()
            .is_some_and(|host| host.eq_ignore_ascii_case("chatgpt.com"))
        && uri.path() == "/backend-api/codex/responses"
}

/// 压缩请求体。压缩失败或没变小时返回 `None`，调用方发原文。
async fn zstd_body(plain: &Bytes) -> Option<Vec<u8>> {
    let source = plain.clone();
    let encode = move || zstd::stream::encode_all(std::io::Cursor::new(source), ZSTD_LEVEL);
    let encoded = if plain.len() > OFFLOAD_BODY_BYTES {
        match tokio::task::spawn_blocking(encode).await {
            Ok(encoded) => encoded,
            Err(error) => Err(std::io::Error::other(error)),
        }
    } else {
        encode()
    };
    match encoded {
        Ok(compressed) => (compressed.len() < plain.len()).then_some(compressed),
        Err(error) => {
            log::warn!("[Forwarder] 请求体压缩失败，改发原文: {error}");
            None
        }
    }
}

/// 判断响应是不是在拒绝压缩体。要看正文时会读完它，所以连同可继续使用的响应一起返回。
async fn detect_compression_rejection(response: ProxyResponse) -> (ProxyResponse, bool) {
    match response.status() {
        http::StatusCode::UNSUPPORTED_MEDIA_TYPE => return (response, true),
        http::StatusCode::BAD_REQUEST => {}
        _ => return (response, false),
    }
    let status = response.status();
    let headers = response.headers().clone();
    let body = match tokio::time::timeout(
        REJECTION_BODY_TIMEOUT,
        response.bytes_with_limit(MAX_RESPONSE_BODY_BYTES),
    )
    .await
    {
        Ok(Ok(body)) => body,
        // 正文读不到就按普通 400 交给后面处理
        _ => Bytes::new(),
    };
    let decoded = get_content_encoding(&headers).and_then(|encoding| {
        decompress_body_with_limit(&encoding, &body, MAX_RESPONSE_BODY_BYTES)
            .ok()
            .flatten()
    });
    let rejected = is_compression_rejection(decoded.as_deref().unwrap_or(&body));
    (ProxyResponse::buffered(status, headers, body), rejected)
}

/// 400 的正文是不是说压缩体有问题。
///
/// ChatGPT 后端对部分合法的 zstd 体只回 `{"detail":"Bad Request"}`，同样的内容发原文就成功
/// （openai/codex#60594、#61489，像是局部膨胀比过高），正常的参数错误都带具体说明。
pub(super) fn is_compression_rejection(body: &[u8]) -> bool {
    let Ok(body) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    if body.get("detail").and_then(Value::as_str) == Some("Bad Request") {
        return true;
    }
    let error = body.get("error").unwrap_or(&body);
    ["code", "message", "detail"]
        .iter()
        .filter_map(|field| error.get(field).and_then(Value::as_str))
        .map(str::to_ascii_lowercase)
        .any(|text| {
            ["content-encoding", "body_encoding", "zstd", "decompress"]
                .iter()
                .any(|marker| text.contains(marker))
        })
}
