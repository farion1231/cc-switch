//! 发往上游的 JSON 请求体压缩。
//!
//! Codex 直连官方时自己会压缩请求体；经本地路由时入口要解压才能读写 JSON，出口再压回去，
//! 否则每轮都把整段历史按明文上传。压缩只改传输形态，解压后逐字节不变。
//!
//! 第三方端点默认关闭，由供应商显式选择 gzip 或 zstd。官方 ChatGPT Responses 端点保留
//! 内置 zstd 策略。请求压缩没有协商机制，因此绝不根据客户端应用类型推断上游支持情况。

use super::*;
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RequestCompression {
    Off,
    Gzip,
    Zstd,
}

impl RequestCompression {
    fn content_encoding(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Gzip => Some("gzip"),
            Self::Zstd => Some("zstd"),
        }
    }
}

pub(super) fn request_compression_for(
    provider: &Provider,
    method: &http::Method,
    url: &str,
) -> RequestCompression {
    if *method != http::Method::POST {
        return RequestCompression::Off;
    }
    if let Some(value) = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.request_compression.as_deref())
    {
        return match value.to_ascii_lowercase().as_str() {
            "gzip" => RequestCompression::Gzip,
            "zstd" => RequestCompression::Zstd,
            _ => RequestCompression::Off,
        };
    }
    if accepts_zstd_request(url) {
        RequestCompression::Zstd
    } else {
        RequestCompression::Off
    }
}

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
    /// 发送一个准备好的请求，沿用内置官方端点策略。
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
    ) -> Result<ProxyResponse, ProxyError> {
        self.send_upstream_with_compression(
            if *method == http::Method::POST && accepts_zstd_request(url) {
                RequestCompression::Zstd
            } else {
                RequestCompression::Off
            },
            url,
            target_for_log,
            method,
            headers,
            extensions,
            body_bytes,
            request_is_streaming,
            preserve_exact_header_case,
            deadline,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_upstream_with_compression(
        &self,
        compression: RequestCompression,
        url: &str,
        target_for_log: &str,
        method: &http::Method,
        headers: http::HeaderMap,
        extensions: &Extensions,
        body_bytes: Vec<u8>,
        request_is_streaming: bool,
        preserve_exact_header_case: bool,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<ProxyResponse, ProxyError> {
        let compression = if method == http::Method::POST {
            compression
        } else {
            RequestCompression::Off
        };
        self.send_maybe_compressed_with_encoding(
            compression,
            url,
            target_for_log,
            method,
            headers,
            extensions,
            body_bytes,
            request_is_streaming,
            preserve_exact_header_case,
            deadline,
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
    ) -> Result<ProxyResponse, ProxyError> {
        self.send_maybe_compressed_with_encoding(
            if compress {
                RequestCompression::Zstd
            } else {
                RequestCompression::Off
            },
            url,
            target_for_log,
            method,
            headers,
            extensions,
            body_bytes,
            request_is_streaming,
            preserve_exact_header_case,
            deadline,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_maybe_compressed_with_encoding(
        &self,
        compression: RequestCompression,
        url: &str,
        target_for_log: &str,
        method: &http::Method,
        headers: http::HeaderMap,
        extensions: &Extensions,
        body_bytes: Vec<u8>,
        request_is_streaming: bool,
        preserve_exact_header_case: bool,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<ProxyResponse, ProxyError> {
        let send = |headers: http::HeaderMap, body: Vec<u8>| {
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
            )
        };
        let Some(encoding) = compression.content_encoding() else {
            return send(headers, body_bytes).await;
        };
        if body_bytes.len() < MIN_BODY_BYTES
            || !is_json_content_type(&headers)
            || headers.contains_key(http::header::CONTENT_ENCODING)
            || self.sends_plain_body(url, encoding)
        {
            return send(headers, body_bytes).await;
        }

        let plain = Bytes::from(body_bytes);
        let Some(compressed) = compress_body(encoding, &plain).await else {
            return send(headers, plain.into()).await;
        };
        log::info!(
            "[Forwarder] 请求体已用 {encoding} 压缩: {} -> {} 字节",
            plain.len(),
            compressed.len()
        );
        let mut compressed_headers = headers.clone();
        compressed_headers.insert(
            http::header::CONTENT_ENCODING,
            http::HeaderValue::from_static(encoding),
        );
        let response = send(compressed_headers, compressed).await?;
        let (response, rejected) = detect_compression_rejection(response).await;
        if !rejected {
            return Ok(response);
        }

        log::warn!(
            "[Forwarder] 上游拒绝了 {encoding} 压缩的请求体（HTTP {}），改用原文重发一次",
            response.status().as_u16()
        );
        let retried = send(headers, plain.into()).await?;
        // 原文也失败说明问题不在压缩，下一轮照常压。
        if retried.status().is_success() {
            self.remember_plain_body(url, encoding);
        }
        Ok(retried)
    }

    fn compression_session_key(&self, url: &str, encoding: &str) -> String {
        // Keep the fallback scoped to the upstream endpoint and encoding. A
        // rejected provider must not disable compression after failover to a
        // different provider in the same client session.
        let endpoint = url.split('?').next().unwrap_or(url);
        format!("{}\n{}\n{}", self.session_id, encoding, endpoint)
    }

    fn sends_plain_body(&self, url: &str, encoding: &str) -> bool {
        self.session_client_provided
            && PLAIN_SESSIONS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains(&self.compression_session_key(url, encoding))
    }

    /// 会话 ID 是本地生成的就不记：下一轮对不上。
    fn remember_plain_body(&self, url: &str, encoding: &str) {
        if !self.session_client_provided {
            return;
        }
        let mut sessions = PLAIN_SESSIONS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if sessions.len() >= MAX_PLAIN_SESSIONS {
            sessions.clear();
        }
        sessions.insert(self.compression_session_key(url, encoding));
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
async fn compress_body(encoding: &str, plain: &Bytes) -> Option<Vec<u8>> {
    let source = plain.clone();
    let encoding = encoding.to_string();
    let encode = move || match encoding.as_str() {
        "zstd" => zstd::stream::encode_all(std::io::Cursor::new(source), ZSTD_LEVEL),
        "gzip" => {
            use std::io::Write;
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&source)?;
            encoder.finish()
        }
        _ => Err(std::io::Error::other("unsupported request compression")),
    };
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

fn is_json_content_type(headers: &http::HeaderMap) -> bool {
    let Some(value) = headers.get(http::header::CONTENT_TYPE) else {
        return false;
    };
    let Ok(value) = value.to_str() else {
        return false;
    };
    let media_type = value.split(';').next().unwrap_or_default().trim();
    media_type.eq_ignore_ascii_case("application/json")
        || media_type
            .rsplit_once('/')
            .is_some_and(|(_, subtype)| subtype.ends_with("+json"))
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
