//! Provider-scoped local relay hosted by the existing CC Switch proxy listener.
use super::{
    browser_guard::ConnectionAddrs, server::ProxyState, system_prompt::append_system_prompt,
};
use crate::app_config::AppType;
use axum::{
    body::{to_bytes, Body},
    extract::{Path, Request, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, str::FromStr, time::Duration};
use subtle::ConstantTimeEq;

const PROTOCOLS: [&str; 3] = ["chat", "responses", "anthropic"];
const MAX_CATALOG_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LocalRelayConfig {
    pub enabled: bool,
    pub chat_base_url: String,
    pub responses_base_url: String,
    pub anthropic_base_url: String,
    pub api_key: String,
    pub chat_api_key: String,
    pub responses_api_key: String,
    pub anthropic_api_key: String,
    /// Independent local credential. Never forward this credential upstream.
    pub local_key: String,
    pub models: Vec<String>,
    pub catalog: BTreeMap<String, Vec<String>>,
    pub client_profile: String,
    pub system_prompt_append: String,
}

impl LocalRelayConfig {
    fn connection(&self, protocol: &str) -> Result<(&str, &str), String> {
        let (base, key) = match protocol {
            "chat" => (&self.chat_base_url, &self.chat_api_key),
            "responses" => (&self.responses_base_url, &self.responses_api_key),
            "anthropic" => (&self.anthropic_base_url, &self.anthropic_api_key),
            _ => return Err("不支持的 API 协议".into()),
        };
        if base.trim().is_empty() {
            return Err(format!("尚未配置 {protocol} 上游地址"));
        }
        let key = if key.trim().is_empty() {
            self.api_key.trim()
        } else {
            key.trim()
        };
        if key.is_empty() {
            return Err(format!("尚未配置 {protocol} API Key"));
        }
        Ok((base.trim(), key))
    }
}

pub fn protocol_for_url(url: &str) -> &'static str {
    let path = url::Url::parse(url)
        .map(|u| u.path().trim_end_matches('/').to_string())
        .unwrap_or_default();
    if path.ends_with("/messages") || path.ends_with("/messages/count_tokens") {
        "anthropic"
    } else if path.ends_with("/responses") {
        "responses"
    } else if path.ends_with("/chat/completions") {
        "chat"
    } else {
        ""
    }
}

/// Accept either a base URL or a complete API endpoint, preserving gateway prefixes.
pub fn endpoint_url(base: &str, endpoint: &str) -> Result<url::Url, String> {
    let mut url = url::Url::parse(base.trim()).map_err(|_| "上游地址不是有效 URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("上游地址必须是 HTTP(S) URL，且不含用户名、密码或片段".into());
    }
    let mut path = url.path().trim_end_matches('/').to_string();
    for suffix in [
        "/messages/count_tokens",
        "/chat/completions",
        "/responses",
        "/messages",
        "/models",
    ] {
        if path.ends_with(suffix) {
            path.truncate(path.len() - suffix.len());
            break;
        }
    }
    // An explicit API version is authoritative; only root/unversioned bases get /v1.
    let has_version = path.split('/').any(|part| {
        part.strip_prefix('v')
            .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
    });
    if !has_version {
        path.push_str("/v1");
    }
    url.set_path(&format!("{}/{endpoint}", path.trim_end_matches('/')));
    Ok(url)
}

fn upstream_request(
    config: &LocalRelayConfig,
    protocol: &str,
    endpoint: &str,
    method: Method,
    incoming: Option<&HeaderMap>,
) -> Result<reqwest::RequestBuilder, String> {
    let (base, key) = config.connection(protocol)?;
    let url = endpoint_url(base, endpoint)?;
    let client =
        super::http_client::no_redirect_for_url(url.as_str()).map_err(|_| "无法创建上游连接")?;
    let mut request = client
        .request(method, url)
        .timeout(Duration::from_secs(600))
        .header("accept-encoding", "identity");
    if protocol == "anthropic" {
        request = request
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01");
    } else {
        request = request.bearer_auth(key);
    }
    // Forward only protocol headers; local credentials and hop-by-hop headers never pass through.
    if let Some(headers) = incoming {
        for name in ["anthropic-version", "anthropic-beta", "openai-beta"] {
            if let Some(value) = headers.get(name) {
                request = request.header(name, value);
            }
        }
    }
    request = match config.client_profile.as_str() {
        "" | "standard" => request.header("user-agent", "CCSwitch-LocalRelay/1.0"),
        "claude-code" => request
            .header("user-agent", "claude-cli/1.0.119 (external, cli)")
            .header("x-app", "cli"),
        "claude-desktop" => request
            .header("user-agent", "Claude-Desktop/compatibility")
            .header("x-app", "claude-desktop"),
        "chatgpt" => request
            .header("user-agent", "ChatGPT/compatibility")
            .header("originator", "chatgpt"),
        _ => return Err("未知客户端预设".into()),
    };
    Ok(request)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryResult {
    pub catalog: BTreeMap<String, Vec<String>>,
    pub errors: BTreeMap<String, String>,
}

async fn bounded_json(mut response: reqwest::Response) -> Result<Value, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "读取模型列表失败")? {
        if bytes.len() + chunk.len() > MAX_CATALOG_BYTES {
            return Err("模型列表超过 2 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "上游返回的模型列表不是 JSON".into())
}

pub async fn discover(config: &LocalRelayConfig) -> DiscoveryResult {
    let mut result = DiscoveryResult {
        catalog: BTreeMap::new(),
        errors: BTreeMap::new(),
    };
    for protocol in PROTOCOLS {
        let base = match protocol {
            "chat" => &config.chat_base_url,
            "responses" => &config.responses_base_url,
            _ => &config.anthropic_base_url,
        };
        if base.trim().is_empty() {
            continue;
        }
        let discovery = async {
            let response = upstream_request(config, protocol, "models", Method::GET, None)?
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .map_err(|_| "模型发现连接失败，请检查地址与网络".to_string())?;
            if !response.status().is_success() {
                return Err(format!("模型发现返回 HTTP {}", response.status().as_u16()));
            }
            let value = bounded_json(response).await?;
            let items = value
                .get("data")
                .and_then(Value::as_array)
                .or_else(|| value.get("models").and_then(Value::as_array))
                .or_else(|| value.as_array())
                .ok_or("未找到 data/models 模型数组")?;
            let models: Vec<String> = items
                .iter()
                .filter_map(|m| m.as_str().or_else(|| m.get("id").and_then(Value::as_str)))
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect();
            if models.is_empty() {
                return Err("上游返回空模型列表".into());
            }
            Ok(models)
        }
        .await;
        match discovery {
            Ok(models) => {
                for model in models {
                    let protocols = result.catalog.entry(model).or_default();
                    if !protocols.iter().any(|p| p == protocol) {
                        protocols.push(protocol.into());
                    }
                }
            }
            Err(error) => {
                result.errors.insert(protocol.into(), error);
            }
        }
    }
    result
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub ok: bool,
    pub status: u16,
    pub message: String,
}

pub async fn probe(
    config: &LocalRelayConfig,
    protocol: &str,
    model: &str,
) -> Result<ProbeResult, String> {
    if model.trim().is_empty() {
        return Err("请选择模型".into());
    }
    let (endpoint, mut body) = match protocol {
        "chat" => (
            "chat/completions",
            json!({"model":model,"messages":[{"role":"user","content":"Reply OK"}],"max_tokens":16}),
        ),
        "responses" => (
            "responses",
            json!({"model":model,"input":"Reply OK","max_output_tokens":32}),
        ),
        "anthropic" => (
            "messages",
            json!({"model":model,"messages":[{"role":"user","content":"Reply OK"}],"max_tokens":16}),
        ),
        _ => return Err("不支持的 API 协议".into()),
    };
    append_system_prompt(&mut body, protocol, &config.system_prompt_append)?;
    let response = upstream_request(config, protocol, endpoint, Method::POST, None)?
        .timeout(Duration::from_secs(45))
        .json(&body)
        .send()
        .await
        .map_err(|_| "测试连接失败，请检查上游地址与网络")?;
    let status = response.status();
    Ok(ProbeResult {
        ok: status.is_success(),
        status: status.as_u16(),
        message: if status.is_success() {
            "请求成功".into()
        } else {
            format!("上游返回 HTTP {}", status.as_u16())
        },
    })
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({"error":{"type":"local_relay_error","message":message.into()}})),
    )
        .into_response()
}

fn authenticate(config: &LocalRelayConfig, headers: &HeaderMap) -> bool {
    if config.local_key.len() < 16 {
        return false;
    }
    let key = request_key(headers);
    key.as_bytes().ct_eq(config.local_key.as_bytes()).into()
}

fn request_key(headers: &HeaderMap) -> &str {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()))
        .unwrap_or("")
}

/// Standard API clients use /v1; the independent local key selects the provider.
/// Unrelated credentials continue through the existing CC Switch proxy handlers.
pub async fn dispatch_standard(
    State(state): State<ProxyState>,
    request: Request,
    next: axum::middleware::Next,
) -> Response {
    let path = request.uri().path();
    let endpoint = if let Some(endpoint) = path.strip_prefix("/v1/") {
        // Some SDKs append /v1 even when their configured Base URL includes it.
        endpoint.strip_prefix("v1/").unwrap_or(endpoint)
    } else {
        match path {
            "/models"
            | "/chat/completions"
            | "/responses"
            | "/messages"
            | "/messages/count_tokens" => &path[1..],
            _ => return next.run(request).await,
        }
    }
    .to_owned();
    let key = request_key(request.headers());
    if key.is_empty() {
        return next.run(request).await;
    }
    let configs = match state.db.get_local_relay_configs() {
        Ok(configs) => configs,
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "读取本地路由配置失败"),
    };
    let mut selected = None;
    let mut disabled_match = false;
    for config in configs {
        if !authenticate(&config, request.headers()) {
            continue;
        }
        if !config.enabled {
            disabled_match = true;
            continue;
        }
        if selected.is_some() {
            return error(
                StatusCode::CONFLICT,
                "多个路由使用了相同本地 API Key，请为每个供应商设置不同的本地密钥",
            );
        }
        selected = Some(config);
    }
    match selected {
        Some(config) => serve(&config, &endpoint, request).await,
        None if disabled_match => error(StatusCode::NOT_FOUND, "此供应商未启用本地中转"),
        // Generated relay keys must never fall through to a normal upstream.
        None if key.starts_with("ccs-") => error(StatusCode::UNAUTHORIZED, "本地 API Key 无效"),
        None => next.run(request).await,
    }
}

/// Namespaced routes select their provider explicitly, never the active provider.
pub async fn handle(
    State(state): State<ProxyState>,
    Path((app, id, endpoint)): Path<(String, String, String)>,
    request: Request,
) -> Response {
    let is_loopback = request
        .extensions()
        .get::<ConnectionAddrs>()
        .is_some_and(|a| a.remote.ip().is_loopback());
    if !is_loopback {
        return error(StatusCode::FORBIDDEN, "本地中转只接受本机连接");
    }
    let app = match AppType::from_str(&app) {
        Ok(app) => app,
        Err(_) => return error(StatusCode::NOT_FOUND, "未知应用"),
    };
    let provider = match state.db.get_provider_by_id(&id, &app) {
        Ok(Some(provider)) => provider,
        Ok(None) => return error(StatusCode::NOT_FOUND, "找不到供应商"),
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "读取供应商失败"),
    };
    let config = match provider
        .meta
        .as_ref()
        .and_then(|m| m.local_relay.as_ref())
        .filter(|c| c.enabled)
    {
        Some(config) => config,
        None => return error(StatusCode::NOT_FOUND, "此供应商未启用本地中转"),
    };
    serve(config, &endpoint, request).await
}

async fn serve(config: &LocalRelayConfig, endpoint: &str, request: Request) -> Response {
    if !request
        .extensions()
        .get::<ConnectionAddrs>()
        .is_some_and(|a| a.remote.ip().is_loopback())
    {
        return error(StatusCode::FORBIDDEN, "本地中转只接受本机连接");
    }
    if !authenticate(config, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "本地 API Key 无效");
    }
    if endpoint == "models" && request.method() == Method::GET {
        return Json(json!({"object":"list","data":config.models.iter().map(|id|json!({"id":id,"object":"model","owned_by":"local-relay"})).collect::<Vec<_>>()})).into_response();
    }
    let protocol = match endpoint {
        "chat/completions" => "chat",
        "responses" => "responses",
        "messages" | "messages/count_tokens" => "anthropic",
        _ => return error(StatusCode::NOT_FOUND, "不支持的中转端点"),
    };
    if request.method() != Method::POST {
        return error(StatusCode::METHOD_NOT_ALLOWED, "此端点需要 POST");
    }
    let (parts, body) = request.into_parts();
    let bytes = match to_bytes(body, super::handlers::MAX_REQUEST_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return error(StatusCode::PAYLOAD_TOO_LARGE, "请求体超出限制"),
    };
    let body: Value = match serde_json::from_slice(&bytes) {
        Ok(body) => body,
        Err(_) => return error(StatusCode::BAD_REQUEST, "请求体不是 JSON"),
    };
    forward(config, protocol, endpoint, &parts.headers, body).await
}

async fn forward(
    config: &LocalRelayConfig,
    protocol: &str,
    endpoint: &str,
    headers: &HeaderMap,
    mut body: Value,
) -> Response {
    let model = match body.get("model").and_then(Value::as_str) {
        Some(m) => m,
        None => return error(StatusCode::BAD_REQUEST, "缺少 model 字段"),
    };
    if !config.models.iter().any(|m| m == model) {
        return error(StatusCode::FORBIDDEN, "此模型未加入供应商的中转模型列表");
    }
    if let Some(protocols) = config.catalog.get(model) {
        if !protocols.iter().any(|p| p == protocol) {
            return error(
                StatusCode::BAD_REQUEST,
                "模型未在此协议的模型列表中发现，请重新发现或手动添加",
            );
        }
    }
    if let Err(message) = append_system_prompt(&mut body, protocol, &config.system_prompt_append) {
        return error(StatusCode::BAD_REQUEST, message);
    }
    let request = match upstream_request(config, protocol, endpoint, Method::POST, Some(headers)) {
        Ok(request) => request,
        Err(message) => return error(StatusCode::BAD_REQUEST, message),
    };
    let started = std::time::Instant::now();
    let response = match request.json(&body).send().await {
        Ok(response) => response,
        Err(_) => {
            return error(
                StatusCode::BAD_GATEWAY,
                "连接上游失败，请检查上游地址与网络",
            )
        }
    };
    // Do not buffer JSON/SSE: dropping this response cancels the upstream stream.
    let status = response.status();
    let mut output_headers = HeaderMap::new();
    for name in [
        "content-type",
        "content-encoding",
        "cache-control",
        "x-request-id",
        "request-id",
        "retry-after",
        "x-ratelimit-remaining-requests",
        "x-ratelimit-reset-requests",
    ] {
        if let Some(value) = response.headers().get(name) {
            output_headers.insert(name, value.clone());
        }
    }
    output_headers.insert(
        "x-accel-buffering",
        axum::http::HeaderValue::from_static("no"),
    );
    log::debug!(
        "[LocalRelay] {protocol} status={} headers_ms={}",
        status.as_u16(),
        started.elapsed().as_millis()
    );
    (
        status,
        output_headers,
        Body::from_stream(
            response
                .bytes_stream()
                .map(|chunk| chunk.map_err(std::io::Error::other)),
        ),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ProviderMeta;
    #[test]
    fn local_relay_url_normalization_and_validation() {
        for base in [
            "https://example.com",
            "https://example.com/v1/",
            "https://example.com/v1/chat/completions",
        ] {
            assert_eq!(
                endpoint_url(base, "models").unwrap().as_str(),
                "https://example.com/v1/models"
            );
        }
        assert_eq!(
            endpoint_url("https://example.com/gateway/v2/messages?region=a", "models")
                .unwrap()
                .as_str(),
            "https://example.com/gateway/v2/models?region=a"
        );
        assert!(endpoint_url("file:///secret", "models").is_err());
        assert!(endpoint_url("https://user:key@example.com", "models").is_err());
        assert_eq!(
            protocol_for_url("https://example.com/v1/responses?x=1"),
            "responses"
        );
    }
    #[test]
    fn local_relay_metadata_roundtrip_and_legacy() {
        let mut meta = ProviderMeta::default();
        assert!(serde_json::from_value::<ProviderMeta>(json!({}))
            .unwrap()
            .local_relay
            .is_none());
        meta.local_relay = Some(LocalRelayConfig {
            enabled: true,
            local_key: "local-key-123456789".into(),
            models: vec!["one".into()],
            system_prompt_append: "append".into(),
            ..Default::default()
        });
        let value = serde_json::to_value(meta).unwrap();
        assert_eq!(value["localRelay"]["systemPromptAppend"], "append");
        let decoded: ProviderMeta = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.local_relay.unwrap().models, vec!["one"]);
    }
    #[test]
    fn local_relay_local_auth_is_independent() {
        let config = LocalRelayConfig {
            local_key: "local-1234567890123".into(),
            api_key: "upstream-secret".into(),
            ..Default::default()
        };
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer upstream-secret".parse().unwrap());
        assert!(!authenticate(&config, &headers));
        headers.insert(
            "authorization",
            "Bearer local-1234567890123".parse().unwrap(),
        );
        assert!(authenticate(&config, &headers));
        assert!(!authenticate(&LocalRelayConfig::default(), &headers));
    }
    async fn fixture() -> (String, tokio::task::JoinHandle<()>) {
        use axum::{
            routing::{get, post},
            Router,
        };
        async fn receive(headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
            Json(
                json!({"body":body,"auth":headers.get("authorization").and_then(|v|v.to_str().ok()),
                "key":headers.get("x-api-key").and_then(|v|v.to_str().ok()),"ua":headers.get("user-agent").and_then(|v|v.to_str().ok())}),
            )
        }
        let router = Router::new()
            .route(
                "/v1/models",
                get(|| async { Json(json!({"data":[{"id":"fixture-model"}]})) }),
            )
            .route("/v1/chat/completions", post(receive))
            .route("/v1/responses", post(receive))
            .route("/v1/messages", post(receive))
            .route("/v1/messages/count_tokens", post(receive))
            .route(
                "/v1/sse",
                post(|| async {
                    (
                        [("content-type", "text/event-stream")],
                        "data: {\"ok\":true}\n\ndata: [DONE]\n\n",
                    )
                }),
            )
            .route(
                "/v1/redirect",
                post(|| async { axum::response::Redirect::temporary("/v1/messages") }),
            )
            .route(
                "/v1/fail",
                post(|| async {
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        [("retry-after", "3")],
                        "upstream error",
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (format!("http://{address}"), task)
    }
    fn fixture_config(base: &str) -> LocalRelayConfig {
        LocalRelayConfig {
            enabled: true,
            chat_base_url: base.into(),
            responses_base_url: base.into(),
            anthropic_base_url: base.into(),
            api_key: "upstream-secret".into(),
            local_key: "local-secret-123456".into(),
            models: vec!["fixture-model".into()],
            client_profile: "claude-code".into(),
            system_prompt_append: "extra".into(),
            ..Default::default()
        }
    }
    #[tokio::test]
    async fn local_relay_discovery_merges_protocols_and_probes() {
        let (base, task) = fixture().await;
        let config = fixture_config(&base);
        let result = discover(&config).await;
        assert!(result.errors.is_empty());
        assert_eq!(result.catalog["fixture-model"], PROTOCOLS);
        for protocol in PROTOCOLS {
            assert!(probe(&config, protocol, "fixture-model").await.unwrap().ok);
        }
        task.abort();
    }
    #[tokio::test]
    async fn local_relay_forwards_three_protocols_and_count_tokens() {
        let (base, task) = fixture().await;
        let mut config = fixture_config(&base);
        config.anthropic_api_key = "anthropic-only".into();
        let mut incoming = HeaderMap::new();
        incoming.insert(
            "authorization",
            "Bearer local-secret-123456".parse().unwrap(),
        );
        for (protocol, endpoint) in [
            ("chat", "chat/completions"),
            ("responses", "responses"),
            ("anthropic", "messages"),
            ("anthropic", "messages/count_tokens"),
        ] {
            let input = json!({"model":"fixture-model","messages":[{"role":"user","content":"hi"}],"input":"hi","tools":[{"name":"keep"}]});
            let response = forward(&config, protocol, endpoint, &incoming, input).await;
            assert_eq!(response.status(), StatusCode::OK);
            let value: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 100000).await.unwrap())
                    .unwrap();
            assert_eq!(value["body"]["tools"], json!([{"name":"keep"}]));
            assert_eq!(value["ua"], "claude-cli/1.0.119 (external, cli)");
            if protocol == "anthropic" {
                assert_eq!(value["key"], "anthropic-only");
                assert!(value["auth"].is_null());
                assert_eq!(value["body"]["system"], "extra");
            } else {
                assert_eq!(value["auth"], "Bearer upstream-secret");
            }
            if protocol == "responses" {
                assert_eq!(value["body"]["instructions"], "extra");
            }
            if protocol == "chat" {
                assert_eq!(value["body"]["messages"][0]["content"], "extra");
            }
        }
        let response = forward(
            &config,
            "chat",
            "chat/completions",
            &incoming,
            json!({"model":"not-allowed"}),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        task.abort();
    }
    #[tokio::test]
    async fn local_relay_preserves_sse_errors_and_does_not_follow_redirects() {
        let (base, task) = fixture().await;
        let config = fixture_config(&base);
        let input = json!({"model":"fixture-model","messages":[]});
        let response = forward(&config, "chat", "sse", &HeaderMap::new(), input.clone()).await;
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        assert_eq!(
            to_bytes(response.into_body(), 10000).await.unwrap(),
            "data: {\"ok\":true}\n\ndata: [DONE]\n\n"
        );
        let response = forward(&config, "chat", "fail", &HeaderMap::new(), input.clone()).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers()["retry-after"], "3");
        let response = forward(&config, "chat", "redirect", &HeaderMap::new(), input).await;
        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        task.abort();
    }
}

#[cfg(test)]
#[path = "local_relay_route_tests.rs"]
mod local_relay_route_tests;
