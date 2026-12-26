//! End-to-end WebSocket forwarding for OpenAI Responses API (`/responses`, `/v1/responses`).
//!
//! Enables Codex CLI / Desktop / VS Code extension to keep incremental WebSocket state
//! (`wss://chatgpt.com/backend-api/codex/responses`) while still routing through CC Switch's
//! local proxy and Stack (aggregation) model router:
//!
//! - Plain Official / managed Codex OAuth / WS-capable native Responses models are forwarded
//!   over a persistent upstream WebSocket so follow-up turns only upload incremental deltas.
//! - Stack-encoded third-party models (`ccs-<key>/<model>`) that target HTTP-only, Chat
//!   Completions, or Anthropic upstreams are transparently bridged through CC Switch's
//!   existing HTTP `handle_responses` pipeline, emitting each SSE `data:` payload as a
//!   WebSocket Text frame.
//! - When no WS-capable Codex route is active (or browser `Origin` is present, already
//!   blocked by `browser_guard`), the handshake cleanly returns `426 Upgrade Required` so
//!   Codex immediately falls back to HTTP/SSE.

use super::{
    forwarder::ActiveConnectionGuard,
    handlers, http_client, hyper_client,
    providers::{
        is_codex_official_provider, should_convert_codex_responses_to_anthropic,
        should_convert_codex_responses_to_chat, AuthStrategy, CodexAdapter, ProviderAdapter,
    },
    server::ProxyState,
    session::extract_session_id,
    upstream_pool::PooledStream,
    usage::{logger::UsageLogger, parser::TokenUsage},
    ProxyError,
};
use crate::app_config::AppType;
use crate::commands::CodexOAuthState;
use crate::mode::stack::{self, Decoded, Resolved};
use crate::provider::Provider;
use axum::{
    extract::{
        ws::{CloseFrame as AxumCloseFrame, Message as AxumWsMessage, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use futures::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use rust_decimal::Decimal;
use serde_json::{json, Value};
use std::str::FromStr;
use std::time::Instant;
use tauri::Manager;
use tokio_tungstenite::{
    tungstenite::{
        client::IntoClientRequest,
        protocol::{frame::coding::CloseCode, CloseFrame as TungCloseFrame},
        Message as TungMessage,
    },
    WebSocketStream,
};

const PROXY_AUTH_PLACEHOLDER: &str = "PROXY_MANAGED";

type UpstreamWs = WebSocketStream<PooledStream>;

fn upgrade_required_response(message: &str) -> Response {
    (
        StatusCode::UPGRADE_REQUIRED,
        Json(json!({
            "error": {
                "type": "invalid_request_error",
                "code": "websocket_not_supported",
                "message": message,
            }
        })),
    )
        .into_response()
}

fn provider_toml_supports_websockets(provider: &Provider) -> bool {
    let Some(config_str) = provider
        .settings_config
        .get("config")
        .and_then(Value::as_str)
    else {
        return false;
    };
    let Ok(doc) = config_str.parse::<toml::Value>() else {
        return false;
    };
    if let Some(active) = doc
        .get("model_provider")
        .and_then(toml::Value::as_str)
        .and_then(|id| doc.get("model_providers")?.get(id))
        .and_then(|table| table.get("supports_websockets"))
        .and_then(toml::Value::as_bool)
    {
        return active;
    }
    doc.get("model_providers")
        .and_then(toml::Value::as_table)
        .and_then(|providers| {
            providers.values().find_map(|table| {
                table
                    .get("supports_websockets")
                    .and_then(toml::Value::as_bool)
            })
        })
        .unwrap_or(false)
}

/// Whether this provider can accept an upstream OpenAI Responses WebSocket connection.
pub(crate) fn provider_supports_upstream_websocket(provider: &Provider) -> bool {
    if is_codex_official_provider(provider) {
        return !crate::settings::codex_proxy_without_official_login();
    }
    if provider.is_codex_oauth() {
        return true;
    }
    if provider.is_github_copilot()
        || should_convert_codex_responses_to_chat(provider, "/responses")
        || should_convert_codex_responses_to_anthropic(provider, "/responses")
    {
        return false;
    }
    provider_toml_supports_websockets(provider)
}

/// Build the upstream `ws://` or `wss://` Responses URL from a provider's HTTP base URL
/// and the incoming request's optional query string.
pub(crate) fn build_upstream_ws_url(
    base_url: &str,
    query: Option<&str>,
) -> Result<String, ProxyError> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let ws_base = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
        trimmed.to_string()
    } else {
        return Err(ProxyError::ConfigError(format!(
            "Unsupported WebSocket upstream base_url: {base_url}"
        )));
    };

    let mut url = if ws_base.to_ascii_lowercase().ends_with("/responses") {
        ws_base
    } else {
        format!("{ws_base}/responses")
    };

    if let Some(q) = query.filter(|q| !q.is_empty()) {
        if url.contains('?') {
            url.push('&');
        } else {
            url.push('?');
        }
        url.push_str(q);
    }

    Ok(url)
}

fn is_chatgpt_identity_header(key_str: &str) -> bool {
    matches!(
        key_str,
        "chatgpt-account-id" | "openai-organization" | "openai-project" | "version"
    ) || key_str.starts_with("x-oai-")
        || key_str.starts_with("x-openai-")
        || key_str.starts_with("x-responsesapi-")
}

fn is_ws_hop_by_hop_header(key_str: &str) -> bool {
    matches!(
        key_str,
        "host"
            | "connection"
            | "upgrade"
            | "sec-websocket-key"
            | "sec-websocket-version"
            | "sec-websocket-extensions"
            | "sec-websocket-protocol"
            | "content-length"
            | "transfer-encoding"
            | "keep-alive"
            | "te"
            | "trailer"
            | "proxy-authorization"
            | "proxy-authenticate"
            | "proxy-connection"
    )
}

async fn resolve_codex_oauth_token(
    state: &ProxyState,
    provider: &Provider,
) -> Result<(String, Option<String>), ProxyError> {
    let Some(app_handle) = &state.app_handle else {
        return Err(ProxyError::AuthError(
            "Codex OAuth 认证不可用（无 AppHandle）".to_string(),
        ));
    };
    let codex_state = app_handle.state::<CodexOAuthState>();
    let codex_auth = &codex_state.0;
    let account_id = provider
        .meta
        .as_ref()
        .and_then(|m| m.managed_account_id_for("codex_oauth"));
    let resolved_account_id = match account_id {
        Some(id) => Some(id),
        None => codex_auth.default_account_id().await,
    };
    let Some(id) = resolved_account_id else {
        return Err(ProxyError::AuthError(
            "Codex OAuth 认证失败: 无可用的 ChatGPT 账号".to_string(),
        ));
    };
    let token = codex_auth
        .get_valid_token_for_account(&id)
        .await
        .map_err(|e| ProxyError::AuthError(format!("Codex OAuth 认证失败: {e}")))?;
    let chatgpt_account_id = codex_auth
        .chatgpt_account_id_for_account(&id)
        .await
        .map_err(|e| ProxyError::AuthError(format!("Codex OAuth 账号解析失败: {e}")))?;
    Ok((token, Some(chatgpt_account_id)))
}

async fn connect_upstream_ws(
    state: &ProxyState,
    provider: &Provider,
    client_uri: &Uri,
    client_headers: &HeaderMap,
) -> Result<UpstreamWs, ProxyError> {
    let adapter = CodexAdapter::new();
    let base_url = adapter.extract_base_url(provider)?;
    let ws_url = build_upstream_ws_url(&base_url, client_uri.query())?;

    let ws_uri: http::Uri = ws_url
        .parse()
        .map_err(|e| ProxyError::ForwardFailed(format!("Invalid WebSocket URL: {e}")))?;

    let mut request = ws_url
        .as_str()
        .into_client_request()
        .map_err(|e| ProxyError::ForwardFailed(format!("Failed to build WS request: {e}")))?;

    let official_passthrough = is_codex_official_provider(provider);
    let is_oauth = provider.is_codex_oauth();

    // Copy non-hop-by-hop headers from Codex client.
    let req_headers = request.headers_mut();
    for (name, value) in client_headers {
        let key_str = name.as_str();
        if is_ws_hop_by_hop_header(key_str) {
            continue;
        }
        if key_str == "authorization" && !official_passthrough {
            continue;
        }
        if !official_passthrough && !is_oauth && is_chatgpt_identity_header(key_str) {
            continue;
        }
        req_headers.insert(name.clone(), value.clone());
    }

    // Apply provider auth when not passing through the client's Official login.
    if is_oauth {
        let (token, account_id) = resolve_codex_oauth_token(state, provider).await?;
        let auth_val = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|e| ProxyError::AuthError(format!("Invalid OAuth header value: {e}")))?;
        req_headers.insert(header::AUTHORIZATION, auth_val);
        if let Some(acc) = account_id {
            if let Ok(val) = HeaderValue::from_str(&acc) {
                req_headers.insert(HeaderName::from_static("chatgpt-account-id"), val);
            }
        }
    } else if official_passthrough {
        let auth = client_headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if auth.trim().is_empty() || auth.contains(PROXY_AUTH_PLACEHOLDER) {
            return Err(ProxyError::AuthError(
                "Codex 官方 WebSocket 登录凭据不可用，请重启 Codex 或重新登录 ChatGPT".to_string(),
            ));
        }
    } else if let Some(auth) = adapter.extract_auth(provider) {
        if auth.strategy != AuthStrategy::CodexOAuth {
            for (hname, hval) in adapter.get_auth_headers(&auth)? {
                req_headers.insert(hname, hval);
            }
        }
    }

    // Respect CC Switch global upstream proxy settings (direct / HTTP CONNECT).
    let http_url_for_proxy = ws_url
        .replacen("wss://", "https://", 1)
        .replacen("ws://", "http://", 1);
    let (upstream_proxy_url, _) = http_client::upstream_for_url(&http_url_for_proxy);
    if upstream_proxy_url
        .as_deref()
        .is_some_and(|u| u.starts_with("socks5"))
    {
        return Err(ProxyError::ForwardFailed(
            "SOCKS5 upstream proxy is not supported for WebSocket tunneling; use HTTP proxy or TUN"
                .to_string(),
        ));
    }

    let target_for_log = crate::redact_url_origin_for_log(&http_url_for_proxy);
    log::info!(
        "[Codex/WS] >>> 建立上游 WebSocket 连接: {target_for_log} (provider={})",
        provider.name
    );

    let raw_stream = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        hyper_client::connect_raw_stream(&ws_uri, upstream_proxy_url.as_deref()),
    )
    .await
    .map_err(|_| {
        ProxyError::Timeout("Upstream WebSocket TCP/TLS connect timed out".to_string())
    })??;

    let (ws_stream, resp) = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        tokio_tungstenite::client_async(request, raw_stream),
    )
    .await
    .map_err(|_| ProxyError::Timeout("Upstream WebSocket handshake timed out".to_string()))?
    .map_err(|e| ProxyError::ForwardFailed(format!("Upstream WebSocket handshake failed: {e}")))?;

    log::info!(
        "[Codex/WS] <<< 上游 WebSocket 握手成功: status={} (provider={})",
        resp.status(),
        provider.name
    );

    // Reflect active target in UI status map.
    {
        let mut current = state.current_providers.write().await;
        current.insert(
            "codex".to_string(),
            (provider.id.clone(), provider.name.clone()),
        );
    }

    Ok(ws_stream)
}

/// Axum handler for `GET /responses`, `/v1/responses`, `/v1/v1/responses`, `/codex/v1/responses`.
pub(crate) async fn handle_responses_websocket(
    State(state): State<ProxyState>,
    ws: Option<WebSocketUpgrade>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(ws) = ws else {
        return upgrade_required_response(
            "CC Switch local routing requires WebSocket upgrade headers or HTTP POST",
        );
    };

    let providers = match state
        .provider_router
        .select_providers(&AppType::Codex)
        .await
    {
        Ok(list) if !list.is_empty() => list,
        _ => {
            return upgrade_required_response(
                "No Codex provider configured for WebSocket forwarding; use HTTP",
            );
        }
    };

    let default_provider = providers.into_iter().next().expect("checked non-empty");
    if !provider_supports_upstream_websocket(&default_provider) {
        return upgrade_required_response(
            "Active Codex provider does not support Responses over WebSocket; use HTTP",
        );
    }

    if is_codex_official_provider(&default_provider) {
        let auth = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if auth.trim().is_empty() || auth.contains(PROXY_AUTH_PLACEHOLDER) {
            return upgrade_required_response(
                "Codex official WebSocket requires native ChatGPT login; falling back to HTTP",
            );
        }
    }

    ws.on_upgrade(move |socket| async move {
        run_ws_session(state, socket, uri, headers, default_provider).await;
    })
}

fn axum_to_tungstenite_close(close: Option<AxumCloseFrame<'_>>) -> Option<TungCloseFrame<'static>> {
    close.map(|c| TungCloseFrame {
        code: CloseCode::from(c.code),
        reason: c.reason.into_owned().into(),
    })
}

fn tungstenite_to_axum_close(close: Option<TungCloseFrame<'_>>) -> Option<AxumCloseFrame<'static>> {
    close.map(|c| AxumCloseFrame {
        code: u16::from(c.code),
        reason: c.reason.into_owned().into(),
    })
}

async fn send_ws_error(
    client_tx: &mut futures::stream::SplitSink<WebSocket, AxumWsMessage>,
    code: &str,
    message: &str,
) {
    let payload = json!({
        "type": "error",
        "error": {
            "type": "server_error",
            "code": code,
            "message": message,
        }
    });
    let _ = client_tx
        .send(AxumWsMessage::Text(payload.to_string()))
        .await;
}

struct TurnTracker {
    provider: Provider,
    request_model: String,
    outbound_model: String,
    started_at: Instant,
    first_token_ms: Option<u64>,
    session_id: Option<String>,
}

fn spawn_ws_usage_log(state: &ProxyState, tracker: &TurnTracker, completed_event: &Value) {
    let Some(usage) =
        TokenUsage::from_codex_stream_events_auto(std::slice::from_ref(completed_event))
    else {
        return;
    };
    if !usage.has_billable_tokens() {
        return;
    }

    let response_model = completed_event
        .get("response")
        .and_then(|r| r.get("model"))
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| tracker.outbound_model.clone());

    let multiplier = tracker
        .provider
        .meta
        .as_ref()
        .and_then(|m| m.cost_multiplier.as_deref())
        .and_then(|s| Decimal::from_str(s).ok())
        .unwrap_or(Decimal::ONE);

    let dedup_scope = super::usage::parser::dedup_scope_for_app("codex", &tracker.provider.id);
    let request_id = completed_event
        .get("response")
        .and_then(|r| r.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|id| format!("ws:codex:{}:{id}", tracker.provider.id))
        .unwrap_or_else(|| usage.dedup_request_id(dedup_scope));

    let db = state.db.clone();
    let provider_id = tracker.provider.id.clone();
    let request_model = tracker.request_model.clone();
    let outbound_model = tracker.outbound_model.clone();
    let latency_ms = tracker.started_at.elapsed().as_millis() as u64;
    let first_token_ms = tracker.first_token_ms;
    let session_id = tracker.session_id.clone();

    tokio::task::spawn_blocking(move || {
        let logger = UsageLogger::new(&db);
        let pricing_model_source = logger.resolve_pricing_model_source("codex");
        let pricing_model = if pricing_model_source == "request" {
            outbound_model
        } else {
            response_model.clone()
        };
        if let Err(e) = logger.log_with_calculation(
            request_id,
            provider_id,
            multiplier,
            "codex".to_string(),
            response_model,
            request_model,
            pricing_model,
            usage,
            latency_ms,
            first_token_ms,
            200,
            session_id,
            None,
            true,
        ) {
            log::warn!("[Codex/WS] 记录 WebSocket 使用量失败: {e}");
        }
    });
}

/// Extract complete SSE `data:` payloads from an incremental UTF-8 buffer.
pub(crate) fn drain_sse_data_events(buffer: &mut String) -> Vec<String> {
    let mut events = Vec::new();
    while let Some(pos) = buffer.find('\n') {
        let line = buffer[..pos].trim_end_matches('\r').to_string();
        buffer.drain(..=pos);
        if let Some(rest) = line.strip_prefix("data:") {
            let data = rest.trim();
            if !data.is_empty() && data != "[DONE]" {
                events.push(data.to_string());
            }
        }
    }
    events
}

/// Bridge a single `response.create` WebSocket frame to a non-WebSocket provider (e.g. a
/// Stacked third-party Chat/Anthropic/HTTP-only model) by reusing `handlers::handle_responses`
/// and streaming its SSE JSON payloads back over the client WebSocket.
async fn bridge_turn_via_http(
    state: &ProxyState,
    client_tx: &mut futures::stream::SplitSink<WebSocket, AxumWsMessage>,
    uri: &Uri,
    client_headers: &HeaderMap,
    mut payload: Value,
) -> Result<(), String> {
    if let Some(obj) = payload.as_object_mut() {
        obj.remove("type");
        obj.insert("stream".to_string(), Value::Bool(true));
    }

    let body_bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("Failed to serialize bridged turn: {e}"))?;

    let mut req_builder = http::Request::builder()
        .method(http::Method::POST)
        .uri(uri.clone());

    for (name, value) in client_headers {
        let key_str = name.as_str();
        if is_ws_hop_by_hop_header(key_str)
            || key_str == "content-encoding"
            || key_str == "content-type"
        {
            continue;
        }
        req_builder = req_builder.header(name, value);
    }
    req_builder = req_builder.header(header::CONTENT_TYPE, "application/json");

    let req = req_builder
        .body(axum::body::Body::from(body_bytes))
        .map_err(|e| format!("Failed to build bridged HTTP request: {e}"))?;

    let resp = handlers::handle_responses(State(state.clone()), req)
        .await
        .map_err(|e| format!("Bridged HTTP forward failed: {e}"))?;

    let status = resp.status();
    let is_sse = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("text/event-stream"));

    if !status.is_success() {
        let err_bytes = resp
            .into_body()
            .collect()
            .await
            .map(|c| c.to_bytes())
            .unwrap_or_default();
        let err_text = String::from_utf8_lossy(&err_bytes);
        return Err(format!("Upstream returned HTTP {status}: {err_text}"));
    }

    if !is_sse {
        let body = resp
            .into_body()
            .collect()
            .await
            .map(|c| c.to_bytes())
            .map_err(|e| format!("Failed to read bridged JSON body: {e}"))?;
        if let Ok(val) = serde_json::from_slice::<Value>(&body) {
            let completed = json!({
                "type": "response.completed",
                "response": val,
            });
            let _ = client_tx
                .send(AxumWsMessage::Text(completed.to_string()))
                .await;
        }
        return Ok(());
    }

    let mut body = resp.into_body();
    let mut sse_buf = String::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| format!("Bridged SSE read error: {e}"))?;
        if let Ok(data) = frame.into_data() {
            sse_buf.push_str(&String::from_utf8_lossy(&data));
            for event_json in drain_sse_data_events(&mut sse_buf) {
                if client_tx
                    .send(AxumWsMessage::Text(event_json))
                    .await
                    .is_err()
                {
                    return Ok(());
                }
            }
        }
    }
    if !sse_buf.trim().is_empty() {
        sse_buf.push('\n');
        for event_json in drain_sse_data_events(&mut sse_buf) {
            let _ = client_tx.send(AxumWsMessage::Text(event_json)).await;
        }
    }

    Ok(())
}

async fn run_ws_session(
    state: ProxyState,
    client_socket: WebSocket,
    uri: Uri,
    client_headers: HeaderMap,
    default_provider: Provider,
) {
    let _conn_guard = ActiveConnectionGuard::acquire(state.status.clone()).await;
    let session_id_extracted = extract_session_id(&client_headers, &Value::Null, "codex");
    let session_id =
        (!session_id_extracted.session_id.is_empty()).then_some(session_id_extracted.session_id);

    let (mut client_tx, mut client_rx) = client_socket.split();

    let mut upstream_tx: Option<futures::stream::SplitSink<UpstreamWs, TungMessage>> = None;
    let mut upstream_rx: Option<futures::stream::SplitStream<UpstreamWs>> = None;
    let mut upstream_provider_id: Option<String> = None;
    let mut current_turn: Option<TurnTracker> = None;

    loop {
        if let Some(up_rx) = upstream_rx.as_mut() {
            tokio::select! {
                client_msg = client_rx.next() => {
                    match client_msg {
                        Some(Ok(msg)) => {
                            let keep_going = handle_client_ws_message(
                                &state,
                                msg,
                                &uri,
                                &client_headers,
                                &default_provider,
                                &session_id,
                                &mut client_tx,
                                &mut upstream_tx,
                                &mut upstream_rx,
                                &mut upstream_provider_id,
                                &mut current_turn,
                            ).await;
                            if !keep_going {
                                break;
                            }
                        }
                        Some(Err(e)) => {
                            log::debug!("[Codex/WS] Client WebSocket read error: {e}");
                            break;
                        }
                        None => break,
                    }
                }
                up_msg = up_rx.next() => {
                    match up_msg {
                        Some(Ok(TungMessage::Text(text))) => {
                            if let Some(tracker) = current_turn.as_mut() {
                                if tracker.first_token_ms.is_none() {
                                    tracker.first_token_ms =
                                        Some(tracker.started_at.elapsed().as_millis() as u64);
                                }
                                if text.contains("\"response.completed\"") {
                                    if let Ok(val) = serde_json::from_str::<Value>(&text) {
                                        if val.get("type").and_then(Value::as_str) == Some("response.completed") {
                                            spawn_ws_usage_log(&state, tracker, &val);
                                        }
                                    }
                                }
                            }
                            if client_tx.send(AxumWsMessage::Text(text)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(TungMessage::Binary(bin))) => {
                            if client_tx.send(AxumWsMessage::Binary(bin)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(TungMessage::Ping(p))) => {
                            if client_tx.send(AxumWsMessage::Ping(p)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(TungMessage::Pong(p))) => {
                            if client_tx.send(AxumWsMessage::Pong(p)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(TungMessage::Close(c))) => {
                            let _ = client_tx
                                .send(AxumWsMessage::Close(tungstenite_to_axum_close(c)))
                                .await;
                            break;
                        }
                        Some(Ok(TungMessage::Frame(_))) => {}
                        Some(Err(e)) => {
                            log::debug!("[Codex/WS] Upstream WebSocket read error: {e}");
                            let _ = client_tx.send(AxumWsMessage::Close(None)).await;
                            break;
                        }
                        None => {
                            let _ = client_tx.send(AxumWsMessage::Close(None)).await;
                            break;
                        }
                    }
                }
            }
        } else {
            // Waiting for the first client message so Stack routing can inspect `model`
            // before choosing between an upstream WebSocket or the HTTP/SSE bridge.
            match client_rx.next().await {
                Some(Ok(msg)) => {
                    let keep_going = handle_client_ws_message(
                        &state,
                        msg,
                        &uri,
                        &client_headers,
                        &default_provider,
                        &session_id,
                        &mut client_tx,
                        &mut upstream_tx,
                        &mut upstream_rx,
                        &mut upstream_provider_id,
                        &mut current_turn,
                    )
                    .await;
                    if !keep_going {
                        break;
                    }
                }
                Some(Err(e)) => {
                    log::debug!("[Codex/WS] Client WebSocket read error before upstream: {e}");
                    break;
                }
                None => break,
            }
        }
    }

    if let Some(mut tx) = upstream_tx {
        let _ = tx.close().await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_client_ws_message(
    state: &ProxyState,
    msg: AxumWsMessage,
    uri: &Uri,
    client_headers: &HeaderMap,
    default_provider: &Provider,
    session_id: &Option<String>,
    client_tx: &mut futures::stream::SplitSink<WebSocket, AxumWsMessage>,
    upstream_tx: &mut Option<futures::stream::SplitSink<UpstreamWs, TungMessage>>,
    upstream_rx: &mut Option<futures::stream::SplitStream<UpstreamWs>>,
    upstream_provider_id: &mut Option<String>,
    current_turn: &mut Option<TurnTracker>,
) -> bool {
    match msg {
        AxumWsMessage::Text(text) => {
            let parsed = serde_json::from_str::<Value>(&text).ok();
            let is_response_create = parsed
                .as_ref()
                .and_then(|v| v.get("type").and_then(Value::as_str))
                == Some("response.create");

            if is_response_create {
                let mut val = parsed.expect("checked Some");
                let request_model = val
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();

                // Check Codex Stack (aggregation) routing on `model`.
                let (target_provider, outbound_model, wire_text, is_bridged_stack) = if !matches!(
                    stack::decode(&AppType::Codex, &request_model),
                    Decoded::Plain
                ) {
                    match stack::resolve(
                        &state.db,
                        &crate::live::engine::DeviceStore::for_device(),
                        &AppType::Codex,
                        &request_model,
                    ) {
                        Ok(Resolved::Hit(target)) => {
                            if provider_supports_upstream_websocket(&target.provider) {
                                val["model"] = Value::String(target.upstream_model.clone());
                                let rewritten =
                                    serde_json::to_string(&val).unwrap_or_else(|_| text.clone());
                                (target.provider, target.upstream_model, rewritten, false)
                            } else {
                                // Keep the original stacked model ID so `handle_responses`
                                // resolves the exact same StackTarget, format transforms,
                                // and usage attribution.
                                (target.provider, target.upstream_model, text, true)
                            }
                        }
                        Ok(Resolved::Plain) => {
                            (default_provider.clone(), request_model.clone(), text, false)
                        }
                        Ok(Resolved::Miss(miss)) => {
                            let message = miss.message(&request_model);
                            log::warn!("[Codex/WS] Stack model miss: {message}");
                            send_ws_error(client_tx, "model_not_found", &message).await;
                            return true;
                        }
                        Err(e) => {
                            log::error!("[Codex/WS] Stack resolve error: {e}");
                            send_ws_error(client_tx, "server_error", &e.to_string()).await;
                            return false;
                        }
                    }
                } else {
                    (default_provider.clone(), request_model.clone(), text, false)
                };

                if is_bridged_stack {
                    // Close any existing upstream WS and bridge this turn through the HTTP
                    // pipeline (supports Chat Completions / Anthropic / third-party relays).
                    if let Some(mut tx) = upstream_tx.take() {
                        let _ = tx.close().await;
                    }
                    *upstream_rx = None;
                    *upstream_provider_id = None;
                    *current_turn = None;

                    if let Err(err) =
                        bridge_turn_via_http(state, client_tx, uri, client_headers, val).await
                    {
                        log::warn!("[Codex/WS] Bridged Stack turn failed: {err}");
                        send_ws_error(client_tx, "upstream_error", &err).await;
                    }
                    // End the WS cleanly after a stateless HTTP-bridged turn so Codex does not
                    // send incremental `previous_response_id` diffs to a stateless backend.
                    let _ = client_tx.send(AxumWsMessage::Close(None)).await;
                    return false;
                }

                // Native upstream WebSocket path (Official / Codex OAuth / WS-capable provider).
                let need_connect = upstream_tx.is_none()
                    || upstream_provider_id.as_deref() != Some(target_provider.id.as_str());
                if need_connect {
                    if let Some(mut old_tx) = upstream_tx.take() {
                        let _ = old_tx.close().await;
                    }
                    *upstream_rx = None;
                    *upstream_provider_id = None;

                    match connect_upstream_ws(state, &target_provider, uri, client_headers).await {
                        Ok(ws_stream) => {
                            let (tx, rx) = ws_stream.split();
                            *upstream_tx = Some(tx);
                            *upstream_rx = Some(rx);
                            *upstream_provider_id = Some(target_provider.id.clone());
                        }
                        Err(e) => {
                            log::warn!("[Codex/WS] 上游 WebSocket 连接失败: {e}");
                            send_ws_error(client_tx, "upstream_connect_failed", &e.to_string())
                                .await;
                            let _ = client_tx.send(AxumWsMessage::Close(None)).await;
                            return false;
                        }
                    }
                }

                *current_turn = Some(TurnTracker {
                    provider: target_provider,
                    request_model,
                    outbound_model,
                    started_at: Instant::now(),
                    first_token_ms: None,
                    session_id: session_id.clone(),
                });

                if let Some(tx) = upstream_tx.as_mut() {
                    if let Err(e) = tx.send(TungMessage::Text(wire_text)).await {
                        log::debug!("[Codex/WS] Failed to forward response.create upstream: {e}");
                        return false;
                    }
                }
                return true;
            }

            // Non-`response.create` text frames (e.g. `response.cancel`): forward if connected.
            if upstream_tx.is_none() {
                match connect_upstream_ws(state, default_provider, uri, client_headers).await {
                    Ok(ws_stream) => {
                        let (tx, rx) = ws_stream.split();
                        *upstream_tx = Some(tx);
                        *upstream_rx = Some(rx);
                        *upstream_provider_id = Some(default_provider.id.clone());
                    }
                    Err(e) => {
                        log::warn!("[Codex/WS] 上游 WebSocket 连接失败: {e}");
                        send_ws_error(client_tx, "upstream_connect_failed", &e.to_string()).await;
                        return false;
                    }
                }
            }
            if let Some(tx) = upstream_tx.as_mut() {
                if tx.send(TungMessage::Text(text)).await.is_err() {
                    return false;
                }
            }
            true
        }
        AxumWsMessage::Binary(bin) => {
            if let Some(tx) = upstream_tx.as_mut() {
                if tx.send(TungMessage::Binary(bin)).await.is_err() {
                    return false;
                }
            }
            true
        }
        AxumWsMessage::Ping(p) => {
            if let Some(tx) = upstream_tx.as_mut() {
                let _ = tx.send(TungMessage::Ping(p)).await;
            } else {
                let _ = client_tx.send(AxumWsMessage::Pong(p)).await;
            }
            true
        }
        AxumWsMessage::Pong(p) => {
            if let Some(tx) = upstream_tx.as_mut() {
                let _ = tx.send(TungMessage::Pong(p)).await;
            }
            true
        }
        AxumWsMessage::Close(c) => {
            if let Some(tx) = upstream_tx.as_mut() {
                let _ = tx
                    .send(TungMessage::Close(axum_to_tungstenite_close(c)))
                    .await;
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_upstream_ws_url_handles_chatgpt_and_custom_urls() {
        assert_eq!(
            build_upstream_ws_url("https://chatgpt.com/backend-api/codex", None).unwrap(),
            "wss://chatgpt.com/backend-api/codex/responses"
        );
        assert_eq!(
            build_upstream_ws_url("https://chatgpt.com/backend-api/codex/", Some("foo=1")).unwrap(),
            "wss://chatgpt.com/backend-api/codex/responses?foo=1"
        );
        assert_eq!(
            build_upstream_ws_url("http://127.0.0.1:8080/v1", None).unwrap(),
            "ws://127.0.0.1:8080/v1/responses"
        );
        assert_eq!(
            build_upstream_ws_url("https://gw.example.com/v1/responses", Some("a=b")).unwrap(),
            "wss://gw.example.com/v1/responses?a=b"
        );
    }

    #[test]
    fn drain_sse_data_events_extracts_complete_json_frames() {
        let mut buf = String::from(
            "event: response.created\ndata: {\"type\":\"response.created\"}\n\n\
             data: [DONE]\n\
             data: {\"type\":\"response.delta\"",
        );
        let first = drain_sse_data_events(&mut buf);
        assert_eq!(first, vec!["{\"type\":\"response.created\"}"]);
        buf.push_str(",\"delta\":\"ok\"}\n");
        let second = drain_sse_data_events(&mut buf);
        assert_eq!(
            second,
            vec!["{\"type\":\"response.delta\",\"delta\":\"ok\"}"]
        );
    }
}
