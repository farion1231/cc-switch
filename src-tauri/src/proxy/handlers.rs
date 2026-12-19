//! 请求处理器
//!
//! 处理各种API端点的HTTP请求
//!
//! 重构后的结构：
//! - 通用逻辑提取到 `handler_context` 和 `response_processor` 模块
//! - 各 handler 只保留独特的业务逻辑
//! - Claude 的格式转换逻辑保留在此文件（用于 OpenRouter 旧接口回退）

use super::{
    content_encoding::{
        decompress_body_with_limit, get_content_encoding, is_supported_content_encoding,
        DecompressError,
    },
    error_mapper::{get_error_message, map_proxy_error_to_status},
    forwarder::{ActiveConnectionGuard, CodexUpstreamFormat},
    handler_config::{
        claude_stream_usage_event_filter, codex_stream_usage_event_filter, CLAUDE_PARSER_CONFIG,
        CODEX_PARSER_CONFIG, GEMINI_PARSER_CONFIG, OPENAI_PARSER_CONFIG,
    },
    handler_context::RequestContext,
    providers::{
        codex_chat_common::extract_reasoning_field_text,
        codex_chat_history::record_responses_sse_stream,
        codex_responses_sse::stamp_sequence_numbers,
        get_adapter, get_claude_api_format,
        streaming::create_anthropic_sse_stream,
        streaming_codex_anthropic::{
            create_responses_sse_stream_from_anthropic_with_context,
            responses_sse_events_from_anthropic_message,
        },
        streaming_codex_chat::create_responses_sse_stream_from_chat_with_context,
        streaming_codex_gemini::{
            create_responses_sse_stream_from_gemini, responses_sse_events_from_gemini_response,
        },
        streaming_gemini::create_anthropic_sse_stream_from_gemini,
        streaming_responses::create_anthropic_sse_stream_from_responses_with_web_search_options,
        transform, transform_codex_anthropic, transform_codex_chat, transform_codex_gemini,
        transform_codex_responses_namespace, transform_codex_responses_xai_sanitize,
        transform_gemini, transform_responses,
    },
    response_processor::{
        create_logged_passthrough_stream_with_model_rewrite,
        create_logged_passthrough_stream_with_terminal_hook, create_usage_collector,
        is_sse_response, process_response, read_decoded_body,
        strip_entity_headers_for_rebuilt_body, strip_hop_by_hop_response_headers,
        terminal_value_response_succeeded, usage_logging_enabled, SseUsageCollector,
    },
    server::ProxyState,
    sse::{strip_sse_field, SseBlocks},
    types::*,
    usage::parser::TokenUsage,
    ProxyError,
};
use crate::app_config::AppType;
use crate::database::PRICING_SOURCE_REQUEST;
use crate::provider_kind::ProviderKind;
use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
use bytes::Bytes;
use futures::StreamExt;
#[cfg(test)]
use http_body_util::BodyExt;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;

/// 单次代理请求体上限（200 MiB），与路由层 `DefaultBodyLimit` 保持一致。
/// 主 handler 接收原始 `axum::extract::Request` 时 Axum 不会自动检查 `DefaultBodyLimit`，
/// 因此读体和解压都必须显式执行同一上限。
pub(crate) const MAX_REQUEST_BODY_BYTES: usize = 200 * 1024 * 1024;

async fn read_request_body_limited(
    body: axum::body::Body,
    limit: usize,
) -> Result<Bytes, ProxyError> {
    axum::body::to_bytes(body, limit).await.map_err(|e| {
        let mut source = std::error::Error::source(&e);
        while let Some(err) = source {
            if err.is::<http_body_util::LengthLimitError>() {
                return ProxyError::RequestBodyTooLarge(limit);
            }
            source = err.source();
        }
        ProxyError::Internal(format!("Failed to read request body: {e}"))
    })
}

// ============================================================================
// 健康检查和状态查询（简单端点）
// ============================================================================

/// 健康检查
pub async fn health_check(headers: axum::http::HeaderMap) -> axum::response::Response {
    let mut response = (
        StatusCode::OK,
        Json(json!({
            "status": "healthy",
            "timestamp": chrono::Utc::now().to_rfc3339(),
        })),
    )
        .into_response();
    // 环回自检带的随机值原样写回，证明请求回到了本地路由（见 loopback_probe）
    if let Some(nonce) = headers.get(super::loopback_probe::PROBE_HEADER) {
        response
            .headers_mut()
            .insert(super::loopback_probe::PROBE_HEADER, nonce.clone());
    }
    response
}

/// 获取服务状态
pub async fn get_status(State(state): State<ProxyState>) -> Result<Json<ProxyStatus>, ProxyError> {
    let status = state.status.read().await.clone();
    Ok(Json(status))
}

/// GET /v1/models — Codex model list (reachability check)
///
/// Codex CLI probes this endpoint at startup and deserializes the response as a
/// catalog with a top-level `models` field.  Return the cc-switch–managed model
/// catalog file directly so the format always matches what the current version
/// of Codex expects.
///
/// Only serves the catalog when the live config.toml still references the
/// cc-switch–owned `model_catalog_json`, using the same path ownership rules as
/// Codex live-setting import.
///
/// 没有 CC Switch 的目录、路由的是官方卡时，转给官方上游（见
/// [`super::codex_models_passthrough`]）：官方列表按账号返回，Codex 自带的列表缺账号
/// 专属的模型和 Daybreak 权限。
///
/// Claude Code 的模型发现（`CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY`）也打到这里：
/// 按 [`is_claude_model_discovery`] 认出来，返回 Anthropic 形状的 Stack 模型列表。
pub async fn handle_models(
    State(state): State<ProxyState>,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> Result<axum::response::Response, ProxyError> {
    if is_claude_model_discovery(&uri, &headers) {
        return Ok(Json(claude_model_discovery(&state)).into_response());
    }
    let config_dir = crate::codex_config::get_codex_config_dir();
    let active_catalog_path = match crate::codex_config::read_codex_config_text() {
        Ok(config_text) => {
            crate::codex_config::resolve_cc_switch_catalog_path(&config_text, &config_dir)
        }
        Err(_) => None,
    };

    let catalog = if let Some(catalog_path) =
        active_catalog_path.as_ref().filter(|path| path.exists())
    {
        match crate::codex_config::read_codex_model_catalog_text(catalog_path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| {
                log::warn!("[models] 目录文件不是合法 JSON，返回空目录: {error}");
                json!({"models": []})
            }),
            Err(error) => {
                log::warn!("[models] 拒绝读取越界或过大的目录文件: {error}");
                json!({"models": []})
            }
        }
    } else {
        if let Some(response) =
            super::codex_models_passthrough::forward_if_official_route(&state.db, &uri, &headers)
                .await
        {
            return Ok(response);
        }
        if let Some(catalog_path) = active_catalog_path.as_ref() {
            log::warn!(
                "[models] 目录文件不存在，返回空目录: {}",
                catalog_path.display()
            );
        } else {
            log::info!(
                "[models] stale guard: catalog not served (model_catalog_json not set to cc-switch catalog)"
            );
        }
        json!({"models": []})
    };
    Ok(Json(catalog).into_response())
}

// ============================================================================
// Stack 模型
// ============================================================================

/// Claude Code 的模型发现请求：`GET /v1/models?limit=1000`，经 Anthropic SDK 发出，带
/// `anthropic-version`。Codex 取目录时两者都没有（它带的是 `client_version`）。
fn is_claude_model_discovery(uri: &axum::http::Uri, headers: &axum::http::HeaderMap) -> bool {
    if headers.contains_key("anthropic-version") {
        return true;
    }
    let query = uri.query().unwrap_or_default();
    let has = |name: &str| {
        query
            .split('&')
            .any(|pair| pair.split('=').next() == Some(name))
    };
    has("limit") && !has("client_version")
}

/// Claude Code 的 Stack 模型列表（Anthropic 形状）。只读数据库和 `live-state.json`，不做网络
/// 请求：客户端只等 3 秒。不在代理模式、名单为空时返回空列表。
fn claude_model_discovery(state: &ProxyState) -> Value {
    let models = crate::mode::stack::claude_published_now(&state.db).unwrap_or_else(|error| {
        log::warn!("[Claude] 读取 Stack 模型失败，返回空列表: {error}");
        Vec::new()
    });
    let data: Vec<Value> = models
        .into_iter()
        .map(|model| {
            json!({
                "type": "model",
                "id": model.id,
                "display_name": model.display_name,
                "description": model.description,
            })
        })
        .collect();
    json!({
        "data": data,
        "has_more": false,
    })
}

/// Stack 模型（`mode::stack`）：请求带保留前缀的模型 id 时，查出 Stack 里的那一家，把请求体的
/// `model` 换成上游名。解不出来（成员已移除、供应商已删除、key 没登记）就按客户端的协议
/// 直接返回错误，不回落到默认路由。
///
/// 对 Claude Code、Codex、Claude Desktop 生效：同一个 handler 也服务 Grok Build，它的模型名
/// 不解码。普通模型名不读任何状态，路由请求的路径不变。
///
/// `Err` 是在进入路由之前就拒绝的请求，直接返回给客户端（装箱：`Response` 太大）。
fn resolve_stack_target(
    state: &ProxyState,
    app_type: &AppType,
    body: &mut Value,
) -> Result<Option<crate::mode::stack::StackTarget>, Box<axum::response::Response>> {
    use crate::mode::stack::{self, Decoded, Resolved};

    let Some(model) = body.get("model").and_then(Value::as_str) else {
        return Ok(None);
    };
    if matches!(stack::decode(app_type, model), Decoded::Plain) {
        return Ok(None);
    }
    let model = model.to_string();
    let resolved = stack::resolve(
        &state.db,
        &crate::live::engine::DeviceStore::for_device(),
        app_type,
        &model,
    )
    .map_err(|error| Box::new(ProxyError::DatabaseError(error.to_string()).into_response()))?;
    match resolved {
        Resolved::Plain => Ok(None),
        Resolved::Hit(target) => {
            body["model"] = Value::String(target.upstream_model.clone());
            Ok(Some(*target))
        }
        Resolved::Miss(miss) => {
            let message = miss.message(&model);
            log::warn!("[{}] {message}", app_type.as_str());
            let body = stack_miss_body(app_type, &message);
            Err(Box::new(
                (StatusCode::BAD_REQUEST, Json(body)).into_response(),
            ))
        }
    }
}

/// Stack 模型解不出来时的错误体：Claude Code、Claude Desktop 用 Anthropic 的错误信封，Codex 用
/// OpenAI 的。
fn stack_miss_body(app_type: &AppType, message: &str) -> Value {
    match app_type {
        AppType::Claude | AppType::ClaudeDesktop => json!({
            "type": "error",
            "error": { "type": "invalid_request_error", "message": message },
        }),
        _ => json!({
            "error": {
                "message": message,
                "type": "invalid_request_error",
                "param": "model",
                "code": "model_not_found",
            }
        }),
    }
}

// ============================================================================
// Claude API 处理器（包含格式转换逻辑）
// ============================================================================

/// 处理 /v1/messages 请求（Claude API）
///
/// Claude 处理器包含独特的格式转换逻辑：
/// - 过去用于 OpenRouter 的 OpenAI Chat Completions 兼容接口（Anthropic ↔ OpenAI 转换）
/// - 现在 OpenRouter 已推出 Claude Code 兼容接口，默认不再启用该转换（逻辑保留以备回退）
pub async fn handle_messages(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_messages_for_app(state, request, AppType::Claude, "Claude", "claude", None).await
}

pub async fn handle_claude_desktop_messages(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    validate_claude_desktop_gateway_auth(&state, request.headers())?;
    handle_messages_for_app(
        state,
        request,
        AppType::ClaudeDesktop,
        "Claude Desktop",
        "claude-desktop",
        Some("/claude-desktop"),
    )
    .await
}

pub async fn handle_claude_desktop_models(
    State(state): State<ProxyState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Value>, ProxyError> {
    validate_claude_desktop_gateway_auth(&state, &headers)?;
    let providers = state
        .provider_router
        .select_providers(&AppType::ClaudeDesktop)
        .await
        .map_err(|e| ProxyError::DatabaseError(e.to_string()))?;
    let provider = providers.first().ok_or(ProxyError::NoAvailableProvider)?;
    let mut response = crate::claude_desktop_config::model_list_response(provider)
        .map_err(|e| ProxyError::ConfigError(e.to_string()))?;
    // 聚合的模型 Desktop 只从 profile 里拿，这里补上是为了带上说明，两边也一致
    let stacked = crate::mode::stack::desktop_published_now(&state.db).unwrap_or_else(|error| {
        log::warn!("[Claude Desktop] 读取聚合模型失败，只返回路由那家的: {error}");
        Vec::new()
    });
    if let Some(data) = response.get_mut("data").and_then(Value::as_array_mut) {
        data.extend(stacked.into_iter().map(|model| {
            let mut item = json!({
                "type": "model",
                "id": model.id,
                "display_name": model.label,
                "created_at": crate::claude_desktop_config::DEFAULT_CREATED_AT,
            });
            if model.supports_1m {
                item["supports1m"] = json!(true);
            }
            item["description"] =
                json!(crate::claude_desktop_config::discovered_model_description(
                    &model.provider_name,
                    &model.upstream,
                    model.supports_1m,
                ));
            item
        }));
        let last_id = data.last().and_then(|item| item.get("id")).cloned();
        if let Some(last_id) = last_id {
            response["last_id"] = last_id;
        }
    }
    Ok(Json(response))
}

async fn handle_messages_for_app(
    state: ProxyState,
    request: axum::extract::Request,
    app_type: AppType,
    tag: &'static str,
    app_type_str: &'static str,
    strip_prefix: Option<&'static str>,
) -> Result<axum::response::Response, ProxyError> {
    let (parts, body) = request.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri;
    let headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(body, MAX_REQUEST_BODY_BYTES).await?;
    let mut body: Value = serde_json::from_slice(&body_bytes)
        .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?;
    let stack = match resolve_stack_target(&state, &app_type, &mut body) {
        Ok(stack) => stack,
        Err(rejected) => return Ok(*rejected),
    };

    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        app_type.clone(),
        tag,
        app_type_str,
        stack,
    )
    .await?;

    let raw_endpoint = uri
        .path_and_query()
        .map(|path_and_query| path_and_query.as_str())
        .unwrap_or(uri.path());
    let endpoint = strip_prefix
        .and_then(|prefix| raw_endpoint.strip_prefix(prefix))
        .unwrap_or(raw_endpoint);

    let is_stream = body
        .get("stream")
        .and_then(|s| s.as_bool())
        .unwrap_or(false);

    let response_context = ClaudeResponseContext::from_request(&body);

    // 转发请求
    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &app_type,
            method,
            endpoint,
            super::forwarder::ForwardBody::from_parsed(body, body_bytes),
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            ctx.outbound_model = err.outbound_model.take();
            log_forward_error(&state, &ctx, is_stream, &err.error).await;
            return Err(err.error);
        }
    };

    let connection_guard = result.connection_guard.take();
    ctx.outbound_model = result.outbound_model.take();
    ctx.provider = result.provider;
    let resolved_api_format = result.claude_api_format.is_some();
    let api_format = result
        .claude_api_format
        .as_deref()
        .unwrap_or_else(|| get_claude_api_format(&ctx.provider))
        .to_string();
    let response = result.response;

    // 检查是否需要格式转换（OpenRouter 等中转服务）
    let adapter = get_adapter(&app_type).ok_or_else(|| {
        ProxyError::ConfigError(format!(
            "{} does not support proxy routing",
            app_type.as_str()
        ))
    })?;
    let needs_transform = claude_response_needs_transform(
        resolved_api_format.then_some(api_format.as_str()),
        adapter.needs_transform(&ctx.provider),
    );

    // Claude 特有：格式转换处理
    if needs_transform {
        return handle_claude_transform(
            response,
            &ctx,
            &state,
            response_context,
            is_stream,
            &api_format,
            connection_guard,
        )
        .await;
    }

    // 通用响应处理（透传模式）
    process_response(
        response,
        &ctx,
        &state,
        &CLAUDE_PARSER_CONFIG,
        is_stream,
        connection_guard,
    )
    .await
}

/// Whether a Claude upstream response must be converted back to Anthropic Messages.
///
/// The forwarder resolves the wire format per request (GitHub Copilot picks native
/// Messages for Anthropic models that advertise it), so that decision wins over the
/// provider-level default, which always converts for Copilot.
fn claude_response_needs_transform(
    resolved_api_format: Option<&str>,
    provider_default: bool,
) -> bool {
    resolved_api_format.map_or(
        provider_default,
        super::providers::claude_api_format_needs_transform,
    )
}

fn validate_claude_desktop_gateway_auth(
    state: &ProxyState,
    headers: &axum::http::HeaderMap,
) -> Result<(), ProxyError> {
    validate_claude_desktop_gateway_auth_for_db(state.db.as_ref(), headers)
}

fn validate_claude_desktop_gateway_auth_for_db(
    db: &crate::database::Database,
    headers: &axum::http::HeaderMap,
) -> Result<(), ProxyError> {
    let expected = crate::claude_desktop_config::get_or_create_gateway_token(db)
        .map_err(|e| ProxyError::AuthError(e.to_string()))?;

    validate_claude_desktop_gateway_token(headers, &expected)
}

fn validate_claude_desktop_gateway_token(
    headers: &axum::http::HeaderMap,
    expected: &str,
) -> Result<(), ProxyError> {
    let auth_error =
        || ProxyError::AuthError("Claude Desktop gateway authentication failed".to_string());
    let token = extract_gateway_token(headers).ok_or_else(auth_error)?;

    // The token length is not secret; `ct_eq` hides where the contents differ.
    if token.as_bytes().ct_eq(expected.as_bytes()).unwrap_u8() != 1 {
        return Err(auth_error());
    }

    Ok(())
}

/// Extract the Claude Desktop gateway token from request headers.
///
/// The Claude desktop app sends the token as `x-api-key` (per Anthropic's
/// published auth header convention). Other clients — and the desktop app's
/// own explicit setting — may send `Authorization: Bearer <token>`. This
/// helper accepts either and returns the raw token bytes, with no validity
/// check; the caller is responsible for comparing to the expected token.
fn extract_gateway_token(headers: &axum::http::HeaderMap) -> Option<String> {
    // Prefer `Authorization` if present (more specific).
    if let Some(value) = headers.get(axum::http::header::AUTHORIZATION) {
        if let Ok(s) = value.to_str() {
            // Accept either "Bearer " or "bearer " prefix; if neither is
            // present, treat the whole value as the token (lenient parsing).
            let token = s
                .strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
                .unwrap_or(s)
                .trim();
            return Some(token.to_string());
        }
    }
    if let Some(value) = headers.get("x-api-key") {
        if let Ok(s) = value.to_str() {
            return Some(s.trim().to_string());
        }
    }
    None
}

/// Claude 格式转换处理（独有逻辑）
///
/// 支持 OpenAI Chat Completions 和 Responses API 两种格式的转换
struct ClaudeUsageLog {
    rates: crate::provider::BillingRates,
    model: String,
    request_model: String,
    outbound_model: String,
    reasoning_effort: Option<String>,
    app_type: &'static str,
    provider_id: String,
    session_id: String,
    usage: TokenUsage,
    latency_ms: u64,
    status_code: u16,
    is_streaming: bool,
}

fn prepare_claude_usage_log(
    ctx: &RequestContext,
    response: &Value,
    status_code: u16,
    is_streaming: bool,
) -> Option<ClaudeUsageLog> {
    let usage =
        TokenUsage::from_claude_response(response).filter(TokenUsage::has_billable_tokens)?;

    let model = response
        .get("model")
        .and_then(Value::as_str)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
        .or_else(|| ctx.outbound_model.clone())
        .unwrap_or_else(|| ctx.request_model.clone());

    Some(ClaudeUsageLog {
        model,
        request_model: ctx.request_model.clone(),
        reasoning_effort: ctx.reasoning_effort.clone(),
        outbound_model: ctx
            .outbound_model
            .clone()
            .unwrap_or_else(|| ctx.request_model.clone()),
        app_type: ctx.app_type_str,
        provider_id: ctx.provider.id.clone(),
        rates: crate::provider::billing_rates(&ctx.provider),
        session_id: ctx.session_id.clone(),
        usage,
        latency_ms: ctx.latency_ms(),
        status_code,
        is_streaming,
    })
}

async fn write_claude_usage_log(state: &ProxyState, log: ClaudeUsageLog) {
    log_usage(
        state,
        &log.provider_id,
        log.rates,
        false,
        log.app_type,
        &log.model,
        &log.request_model,
        &log.outbound_model,
        log.reasoning_effort.as_deref(),
        log.usage,
        log.latency_ms,
        None,
        log.is_streaming,
        log.status_code,
        Some(log.session_id),
    )
    .await;
}

fn spawn_claude_usage_log(
    state: &ProxyState,
    ctx: &RequestContext,
    response: &Value,
    status_code: u16,
    is_streaming: bool,
) {
    if !usage_logging_enabled(state) {
        return;
    }
    let Some(log) = prepare_claude_usage_log(ctx, response, status_code, is_streaming) else {
        return;
    };
    let state = state.clone();
    tokio::spawn(async move {
        write_claude_usage_log(&state, log).await;
    });
}

/// Keep only the metadata needed to translate the response. In particular, resolve
/// hosted search selection while `tool_choice` is still available, without cloning
/// the conversation or complete tool schemas on the passthrough path.
struct ClaudeResponseContext {
    tool_schema_hints: Option<transform_gemini::AnthropicToolSchemaHints>,
    hosted_web_search_name: Option<String>,
    hosted_web_search_max_uses: Option<u64>,
}

impl ClaudeResponseContext {
    fn from_request(body: &Value) -> Self {
        let hints = transform_gemini::extract_anthropic_tool_schema_hints(body);
        Self {
            tool_schema_hints: (!hints.is_empty()).then_some(hints),
            hosted_web_search_name: transform_responses::anthropic_web_search_tool_name(body)
                .map(ToString::to_string),
            hosted_web_search_max_uses: transform_responses::anthropic_web_search_max_uses(body),
        }
    }
}

async fn handle_claude_transform(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    response_context: ClaudeResponseContext,
    is_stream: bool,
    api_format: &str,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Result<axum::response::Response, ProxyError> {
    let (response, mut terminal_hook) = response.take_success_terminal_hook();
    let status = response.status();
    let is_codex_oauth = ProviderKind::declared(&ctx.provider) == Some(ProviderKind::CodexOAuth);
    // Claude 的模型验证要求非流式 JSON，并直接读取 usage.input_tokens。
    // Chat/Responses 上游即使强制返回 SSE，也必须聚合后再交给非流客户端。
    // Codex OAuth 强制 SSE，但可能不标 Content-Type，保留这个额外识别条件。
    let aggregate_responses_sse =
        !is_stream && api_format == "openai_responses" && (is_codex_oauth || response.is_sse());
    let use_streaming =
        should_use_claude_transform_streaming(is_stream, response.is_sse(), api_format);
    let ClaudeResponseContext {
        tool_schema_hints,
        hosted_web_search_name,
        hosted_web_search_max_uses,
    } = response_context;

    if use_streaming {
        // 根据 api_format 选择流式转换器
        let stream = response.bytes_stream();
        let stream = if let Some(hook) = terminal_hook.take() {
            let succeeded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let flag = succeeded.clone();
            terminal_hook = Some(Box::new(move || {
                Box::pin(async move {
                    if succeeded.load(std::sync::atomic::Ordering::Relaxed) {
                        hook().await;
                    }
                })
            }));
            Box::pin(create_logged_passthrough_stream_with_terminal_hook(
                stream,
                ctx.tag,
                None,
                ctx.streaming_timeout_config(),
                None,
                Some(Box::new(move || {
                    Box::pin(async move {
                        flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    })
                })),
            ))
        } else {
            stream
        };
        let sse_stream: Box<
            dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + Unpin,
        > = if api_format == "openai_responses" {
            Box::new(Box::pin(
                create_anthropic_sse_stream_from_responses_with_web_search_options(
                    stream,
                    hosted_web_search_name.clone(),
                    hosted_web_search_max_uses,
                ),
            ))
        } else if api_format == "gemini_native" {
            Box::new(Box::pin(create_anthropic_sse_stream_from_gemini(
                stream,
                Some(state.gemini_shadow.clone()),
                Some(ctx.provider.id.clone()),
                Some(ctx.session_id.clone()),
                tool_schema_hints.clone(),
            )))
        } else {
            Box::new(Box::pin(create_anthropic_sse_stream(stream)))
        };

        // 创建使用量收集器；关闭 usage logging 时不要再解析转换后的 SSE。
        let usage_collector = if usage_logging_enabled(state) {
            let state = state.clone();
            let provider_id = ctx.provider.id.clone();
            let rates = crate::provider::billing_rates(&ctx.provider);
            let request_model = ctx.request_model.clone();
            let reasoning_effort = ctx.reasoning_effort.clone();
            // 上游/转换层未回显模型时，优先用映射后的出站模型兜底（路由接管真值），
            // 其次才是客户端请求别名。空字符串视为缺失（转换器对无回显上游会合成 ""）。
            let fallback_model = ctx
                .outbound_model
                .clone()
                .unwrap_or_else(|| ctx.request_model.clone());
            let status_code = status.as_u16();
            let start_time = ctx.start_time;
            let session_id = ctx.session_id.clone();
            // 用 ctx 的 app_type：Claude Desktop 网关也走此转换路径，硬编码
            // "claude" 会把 claude-desktop 的行错记到 claude 名下
            let app_type_str = ctx.app_type_str;
            // Gemini 转换出的 message_delta 是最终 usage 快照，按它记账（见 parser 注释）。
            let final_delta_authoritative = api_format == "gemini_native";

            Some(SseUsageCollector::new_for_converted_stream(
                start_time,
                Some(claude_stream_usage_event_filter),
                move |events, first_token_ms| {
                    let parsed = if final_delta_authoritative {
                        TokenUsage::from_converted_claude_stream_events(&events)
                    } else {
                        TokenUsage::from_claude_stream_events(&events)
                    };
                    if let Some(usage) = parsed {
                        let model = usage
                            .model
                            .clone()
                            .filter(|m| !m.is_empty())
                            .unwrap_or_else(|| fallback_model.clone());
                        let latency_ms = start_time.elapsed().as_millis() as u64;
                        let state = state.clone();
                        let provider_id = provider_id.clone();
                        let session_id = session_id.clone();
                        let request_model = request_model.clone();
                        let reasoning_effort = reasoning_effort.clone();
                        let outbound_model = fallback_model.clone();

                        tokio::spawn(async move {
                            log_usage(
                                &state,
                                &provider_id,
                                rates,
                                false,
                                app_type_str,
                                &model,
                                &request_model,
                                &outbound_model,
                                reasoning_effort.as_deref(),
                                usage,
                                latency_ms,
                                first_token_ms,
                                true,
                                status_code,
                                Some(session_id),
                            )
                            .await;
                        });
                    } else {
                        log::debug!("[Claude] OpenRouter 流式响应缺少 usage 统计，跳过消费记录");
                    }
                },
            ))
        } else {
            None
        };

        // 获取流式超时配置
        let timeout_config = ctx.streaming_timeout_config();
        let force_response_model = if status.is_success() {
            super::model_mapper::force_response_model_for_request(&ctx.app_type, &ctx.request_model)
                .map(str::to_string)
        } else {
            None
        };

        let logged_stream = create_logged_passthrough_stream_with_model_rewrite(
            sse_stream,
            "Claude/OpenRouter",
            usage_collector,
            timeout_config,
            connection_guard,
            terminal_hook,
            force_response_model,
        );

        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "Content-Type",
            axum::http::HeaderValue::from_static("text/event-stream"),
        );
        headers.insert(
            "Cache-Control",
            axum::http::HeaderValue::from_static("no-cache"),
        );

        let body = axum::body::Body::from_stream(logged_stream);
        return Ok((headers, body).into_response());
    }

    // 非流式响应转换 (OpenAI/Responses → Anthropic)
    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let enforce_codex_web_search_limit_while_aggregating =
        aggregate_responses_sse && hosted_web_search_max_uses.is_some();
    let (mut response_headers, direct_anthropic_response, upstream_response) =
        if enforce_codex_web_search_limit_while_aggregating {
            if let Some(encoding) = get_content_encoding(response.headers()) {
                // Transformed requests advertise `accept-encoding: identity`.
                // If an upstream ignores that contract, fail closed rather than
                // buffering a compressed stream and losing early cancellation.
                return Err(ProxyError::TransformError(format!(
                    "Cannot enforce Anthropic WebSearch max_uses on a compressed Codex SSE response ({encoding})"
                )));
            }
            let response_headers = response.headers().clone();
            let message = responses_sse_stream_to_anthropic_message(
                response.bytes_stream(),
                hosted_web_search_name.clone(),
                hosted_web_search_max_uses,
                body_timeout,
            )
            .await?;
            (response_headers, Some(message), None)
        } else {
            let (response_headers, _status, body_bytes) =
                read_decoded_body(response, ctx.tag, body_timeout).await?;
            let body_str = String::from_utf8_lossy(&body_bytes);
            let upstream_response = if aggregate_responses_sse {
                // A gateway may aggregate SSE into JSON without updating Content-Type.
                // Keep JSON on the normal conversion/validation path; real SSE still
                // requires a terminal event from the existing aggregator.
                match serde_json::from_slice(&body_bytes) {
                    Ok(value) => value,
                    Err(_) => responses_sse_to_response_value(&body_str)?,
                }
            } else {
                match serde_json::from_slice(&body_bytes) {
                    Ok(value) => value,
                    // 部分网关对 stream:false 强制返回 SSE，Content-Type 也可能错标。
                    // 按内容嗅探并聚合为 JSON，保持客户端请求的非流语义。
                    // gemini_native 暂无聚合器，落诊断错误。
                    Err(_) if body_looks_like_sse(&body_str) && api_format != "gemini_native" => {
                        log::warn!(
                            "[Claude] 上游对非流请求返回 SSE 体（api_format={api_format}），聚合为 JSON"
                        );
                        let aggregated = if api_format == "openai_responses" {
                            responses_sse_to_response_value(&body_str)
                        } else {
                            chat_sse_to_response_value(&body_str)
                        };
                        // 聚合也失败时：服务端日志只记录长度，并给客户端错误附带同款
                        // 现场诊断（content-type/body 分类），否则命中嗅探臂的用户只拿到
                        // 裸聚合错误、丢失非嗅探臂已有的诊断增强（C7）
                        aggregated.map_err(|e| {
                            log::error!(
                                "[Claude] SSE 聚合兜底失败: {e}, body_bytes={}",
                                body_bytes.len()
                            );
                            aggregate_fallback_error(e, &response_headers, &body_str)
                        })?
                    }
                    Err(e) => {
                        log::error!(
                            "[Claude] 解析上游响应失败: {e}, body_bytes={}",
                            body_bytes.len()
                        );
                        return Err(upstream_body_parse_error(
                            "Failed to parse upstream response",
                            &e,
                            &response_headers,
                            &body_str,
                        ));
                    }
                }
            };
            (response_headers, None, Some(upstream_response))
        };

    // Preserve usage so a post-upstream conversion failure still records tokens.
    // The direct Anthropic branch below is already fully transformed and cannot
    // enter the conversion-error path. Snapshot usage only for raw upstream
    // responses that still need conversion; cloning the direct message would
    // duplicate potentially large text and search-result content.
    let raw_usage_response = upstream_response.as_ref().map(|response| {
        let response = transform::chat_completion_body(response);
        json!({
            "id": response.get("id").cloned().unwrap_or(Value::Null),
            "model": response.get("model").cloned().unwrap_or(Value::Null),
            "usage": transform_responses::build_anthropic_usage_from_responses(
                response.get("usage")
            )
        })
    });

    // Keep the original protocol's success signal before conversion. The generic
    // Anthropic mapper intentionally treats unknown/incomplete upstream endings as
    // `end_turn` for ordinary proxy compatibility, so that field cannot authorize
    // clearing an Auto-compaction retry token by itself.
    let successful_terminal = terminal_hook.is_some()
        && upstream_response
            .as_ref()
            .or(direct_anthropic_response.as_ref())
            .is_some_and(terminal_value_response_succeeded);

    // 根据 api_format 选择非流式转换器
    let transform_result = match (direct_anthropic_response, upstream_response) {
        (Some(response), _) => Ok(response),
        (None, Some(response)) if api_format == "openai_responses" => {
            transform_responses::responses_to_anthropic_with_web_search_options(
                response,
                hosted_web_search_name.as_deref(),
                hosted_web_search_max_uses,
            )
        }
        (None, Some(response)) if api_format == "gemini_native" => {
            transform_gemini::gemini_to_anthropic_with_shadow_and_hints(
                response,
                Some(state.gemini_shadow.as_ref()),
                Some(&ctx.provider.id),
                Some(&ctx.session_id),
                tool_schema_hints.as_ref(),
            )
        }
        (None, Some(response)) => transform::openai_to_anthropic(response),
        (None, None) => Err(ProxyError::Internal(
            "Missing upstream response after Claude format conversion".to_string(),
        )),
    };
    let anthropic_response = match transform_result {
        Ok(response) => response,
        Err(error) => {
            log::error!("[Claude] 转换响应失败: {error}");
            if usage_logging_enabled(state) {
                if let Some(log) = raw_usage_response.as_ref().and_then(|response| {
                    prepare_claude_usage_log(ctx, response, status.as_u16(), false)
                }) {
                    // The upstream request already succeeded and consumed tokens. Persist
                    // usage before returning the terminal transform error to the client.
                    write_claude_usage_log(state, log).await;
                }
            }
            return Err(error);
        }
    };
    if anthropic_response
        .get("stop_reason")
        .and_then(Value::as_str)
        == Some("end_turn")
        && successful_terminal
    {
        if let Some(hook) = terminal_hook.take() {
            hook().await;
        }
    }

    // 记录使用量
    // 全 0 usage 不落账（对齐 Codex 流式收集器的 skip）：SSE 聚合兜底救回的流
    // 在上游缺 stream_options.include_usage 时没有 usage，写入只会产生无意义空行
    spawn_claude_usage_log(state, ctx, &anthropic_response, status.as_u16(), false);

    // 在 usage 记账之后把响应 model 回写为客户端请求模型，保持与透传路径一致
    let mut anthropic_response = anthropic_response;
    if status.is_success() {
        if let Some(client_model) =
            super::model_mapper::force_response_model_for_request(&ctx.app_type, &ctx.request_model)
        {
            super::model_mapper::rewrite_anthropic_response_model(
                &mut anthropic_response,
                client_model,
            );
        }
    }

    // 构建响应
    let mut builder = axum::response::Response::builder().status(status);
    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    strip_hop_by_hop_response_headers(&mut response_headers);
    // Builder::header 是 append 语义；不先 remove 会和上游 Content-Type 双发。
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }

    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );

    let response_body = serde_json::to_vec(&anthropic_response).map_err(|e| {
        log::error!("[Claude] 序列化响应失败: {e}");
        ProxyError::TransformError(format!("Failed to serialize response: {e}"))
    })?;

    let body = axum::body::Body::from(response_body);
    builder.body(body).map_err(|e| {
        log::error!("[Claude] 构建响应失败: {e}");
        ProxyError::Internal(format!("Failed to build response: {e}"))
    })
}

fn endpoint_with_query(uri: &axum::http::Uri, endpoint: &str) -> String {
    match uri.query() {
        Some(query) => format!("{endpoint}?{query}"),
        None => endpoint.to_string(),
    }
}

/// Codex 客户端（尤其 Desktop 登录态）可能对请求体启用 zstd 压缩，使得后续
/// `serde_json::from_slice` 直接解析失败。这里在解析前解压，并剥掉已失真的实体头
/// （content-encoding / content-length / transfer-encoding）——转发层会基于解压后的
/// 明文 JSON 重新生成正确的头。
fn decode_codex_request_body(
    headers: &mut axum::http::HeaderMap,
    body_bytes: Bytes,
) -> Result<Bytes, ProxyError> {
    decode_codex_request_body_with_limit(headers, body_bytes, MAX_REQUEST_BODY_BYTES)
}

fn decode_codex_request_body_with_limit(
    headers: &mut axum::http::HeaderMap,
    body_bytes: Bytes,
    max_decompressed_bytes: usize,
) -> Result<Bytes, ProxyError> {
    let Some(encoding) = get_content_encoding(headers) else {
        return Ok(body_bytes);
    };

    if !is_supported_content_encoding(&encoding) {
        return Err(ProxyError::InvalidRequest(format!(
            "Unsupported request content-encoding: {encoding}"
        )));
    }

    log::debug!("[Codex] 解压请求体: content-encoding={encoding}");
    let decompressed =
        match decompress_body_with_limit(&encoding, &body_bytes, max_decompressed_bytes) {
            Ok(Some(decompressed)) => decompressed,
            // is_supported_content_encoding 已确保编码受支持，正常不会返回 None；
            // 防御性兜底：宁可报错，也不能把压缩字节当 JSON 透传下去。
            Ok(None) => {
                return Err(ProxyError::InvalidRequest(format!(
                    "Unsupported request content-encoding: {encoding}"
                )));
            }
            Err(DecompressError::TooLarge { limit }) => {
                log::warn!("[Codex] 请求体解压后超过大小上限 ({encoding}, limit={limit})");
                return Err(ProxyError::RequestBodyTooLarge(limit));
            }
            Err(e) => {
                log::warn!("[Codex] 请求体解压失败 ({encoding}): {e}");
                return Err(ProxyError::InvalidRequest(format!(
                    "Failed to decompress request body ({encoding}): {e}"
                )));
            }
        };

    headers.remove(axum::http::header::CONTENT_ENCODING);
    headers.remove(axum::http::header::CONTENT_LENGTH);
    headers.remove(axum::http::header::TRANSFER_ENCODING);

    Ok(Bytes::from(decompressed))
}

// ============================================================================
// Codex API 处理器
// ============================================================================

/// 处理 /v1/chat/completions 请求（OpenAI Chat Completions API - Codex CLI）
pub async fn handle_chat_completions(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    let (parts, req_body) = request.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri;
    let mut headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(req_body, MAX_REQUEST_BODY_BYTES).await?;
    let body_bytes = decode_codex_request_body(&mut headers, body_bytes)?;
    let mut body: Value = serde_json::from_slice(&body_bytes)
        .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?;
    let stack = match resolve_stack_target(&state, &AppType::Codex, &mut body) {
        Ok(stack) => stack,
        Err(rejected) => return Ok(*rejected),
    };

    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        AppType::Codex,
        "Codex",
        "codex",
        stack,
    )
    .await?;
    let endpoint = endpoint_with_query(&uri, "/chat/completions");

    let is_stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &AppType::Codex,
            method,
            &endpoint,
            super::forwarder::ForwardBody::from_parsed(body, body_bytes),
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            ctx.outbound_model = err.outbound_model.take();
            log_forward_error(&state, &ctx, is_stream, &err.error).await;
            return build_codex_proxy_error_response(&ctx, &endpoint, &err.error, is_stream);
        }
    };

    let connection_guard = result.connection_guard.take();
    ctx.outbound_model = result.outbound_model.take();
    ctx.provider = result.provider;
    let response = result.response;

    process_response(
        response,
        &ctx,
        &state,
        &OPENAI_PARSER_CONFIG,
        is_stream,
        connection_guard,
    )
    .await
}

/// Responses 的 WebSocket 握手（GET 升级请求）：本地代理只讲 HTTP/SSE，回 426。Codex 内置
/// 的 openai 默认先连 WebSocket，握手拿到 426 就在本会话里改走 HTTP，其它失败要把重试
/// 用完才回退。
pub async fn handle_responses_websocket() -> (StatusCode, Json<Value>) {
    (
        StatusCode::UPGRADE_REQUIRED,
        Json(json!({
            "error": {
                "type": "invalid_request_error",
                "code": "websocket_not_supported",
                "message": "CC Switch local routing does not support Responses over WebSocket; use HTTP",
            }
        })),
    )
}

/// 处理 /v1/responses 请求（OpenAI Responses API - Codex CLI 透传）
pub async fn handle_responses(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_responses_for_app(
        state,
        request,
        AppType::Codex,
        "Codex",
        "codex",
        ResponsesEndpoint::Responses,
    )
    .await
}

pub async fn handle_grokbuild_responses(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_responses_for_app(
        state,
        request,
        AppType::GrokBuild,
        "Grok Build",
        "grokbuild",
        ResponsesEndpoint::Responses,
    )
    .await
}

/// Responses 的两个入口：普通回合 `/responses`，和远程压缩接口 `/responses/compact`。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ResponsesEndpoint {
    Responses,
    Compact,
}

impl ResponsesEndpoint {
    fn path(self) -> &'static str {
        match self {
            Self::Responses => "/responses",
            Self::Compact => "/responses/compact",
        }
    }
}

async fn handle_responses_for_app(
    state: ProxyState,
    request: axum::extract::Request,
    app_type: AppType,
    tag: &'static str,
    app_type_str: &'static str,
    responses_endpoint: ResponsesEndpoint,
) -> Result<axum::response::Response, ProxyError> {
    let (parts, req_body) = request.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri;
    let mut headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(req_body, MAX_REQUEST_BODY_BYTES).await?;
    let body_bytes = decode_codex_request_body(&mut headers, body_bytes)?;
    let mut body: Value = serde_json::from_slice(&body_bytes)
        .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?;
    let stack = match resolve_stack_target(&state, &app_type, &mut body) {
        Ok(stack) => stack,
        Err(rejected) => return Ok(*rejected),
    };

    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        app_type.clone(),
        tag,
        app_type_str,
        stack,
    )
    .await?;
    let endpoint = endpoint_with_query(&uri, responses_endpoint.path());

    let is_stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let codex_tool_context = transform_codex_chat::build_codex_tool_context_from_request(&body);
    // V2 压缩回合走的是普通 `/responses`；`/responses/compact` 原样透传。
    let compaction_request = responses_endpoint == ResponsesEndpoint::Responses
        && codex_tool_context.is_compaction_request();
    // Captured before forwarding: the flat-name →
    // {namespace, name} map used to restore the native Responses upstream's
    // function-call names (see the namespace-restore dispatch below).
    let namespace_restore_map = transform_codex_responses_namespace::namespace_restore_map(&body);

    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &app_type,
            method,
            &endpoint,
            super::forwarder::ForwardBody::from_parsed(body, body_bytes),
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            ctx.outbound_model = err.outbound_model.take();
            log_forward_error(&state, &ctx, is_stream, &err.error).await;
            return build_codex_proxy_error_response(&ctx, &endpoint, &err.error, is_stream);
        }
    };

    let connection_guard = result.connection_guard.take();
    let codex_upstream_format = result.codex_upstream_format;
    ctx.outbound_model = result.outbound_model.take();
    ctx.provider = result.provider;
    let response = result.response;

    if codex_upstream_format == Some(CodexUpstreamFormat::GeminiNative) {
        return handle_codex_gemini_to_responses_transform(
            response,
            &ctx,
            &state,
            is_stream,
            connection_guard,
            codex_tool_context,
            responses_endpoint,
        )
        .await;
    }

    if codex_upstream_format == Some(CodexUpstreamFormat::Anthropic) {
        return handle_codex_anthropic_to_responses_transform(
            response,
            &ctx,
            &state,
            is_stream,
            connection_guard,
            codex_tool_context,
        )
        .await;
    }

    if codex_upstream_format == Some(CodexUpstreamFormat::ChatCompletions) {
        return handle_codex_chat_to_responses_transform(
            response,
            &ctx,
            &state,
            is_stream,
            connection_guard,
            codex_tool_context,
        )
        .await;
    }

    // 原生 Responses 第三方的压缩回合：上游只会回普通消息，补上 Codex 要的那个
    // compaction 条目（请求侧已在 forwarder 改成摘要回合，见 `codex_compaction`）。
    // 压缩回合不带工具，没有要还原的函数名，所以排在 xAI 改写之前。
    if compaction_request
        && matches!(app_type, AppType::Codex)
        && !super::providers::is_codex_official_provider(&ctx.provider)
    {
        return handle_codex_native_compaction_response(response, &ctx, &state, connection_guard)
            .await;
    }

    // Native Responses passthrough that needs namespace restoration (xAI or
    // OpenCode-Muse), xAI argument/schema compatibility, and/or Grok Build
    // fields Grok CLI deserializes as required (annotations, arguments,
    // sequence_number).
    let restore_namespaces = super::providers::provider_needs_responses_namespace_flatten(
        &ctx.provider,
        ctx.outbound_model.as_deref(),
    );
    let xai_sanitize = super::providers::provider_needs_xai_responses_sanitize(
        &ctx.provider,
        ctx.outbound_model.as_deref(),
    );
    let grokbuild_compat = matches!(app_type, AppType::GrokBuild);
    let rewrite_options = NativeResponsesRewriteOptions {
        restore_namespaces,
        xai_sanitize,
        grokbuild_compat,
    };
    if should_use_native_responses_compat(
        rewrite_options.restore_namespaces || rewrite_options.xai_sanitize,
        rewrite_options.grokbuild_compat,
    ) {
        return handle_codex_xai_native_responses_rewrite(
            response,
            &ctx,
            &state,
            is_stream,
            connection_guard,
            namespace_restore_map,
            rewrite_options,
        )
        .await;
    }

    if super::providers::provider_needs_responses_late_arguments_repair(&ctx.provider) {
        return handle_codex_late_arguments_repair(
            response,
            &ctx,
            &state,
            is_stream,
            connection_guard,
        )
        .await;
    }

    process_response(
        response,
        &ctx,
        &state,
        &CODEX_PARSER_CONFIG,
        is_stream,
        connection_guard,
    )
    .await
}

/// 在上游 SSE 里补发或改写事件的流式响应：响应体和上游的不一样长了，除了逐跳头还要去掉
/// Content-Length 等实体头，否则客户端读到上游声明的长度就停，补上的事件一个都收不到。
/// （SSE 路径请求上游时强制 `accept-encoding: identity`，去掉 Content-Encoding 也安全。）
fn rewritten_sse_response_builder(
    status: StatusCode,
    upstream_headers: &axum::http::HeaderMap,
) -> axum::http::response::Builder {
    let mut headers = upstream_headers.clone();
    strip_entity_headers_for_rebuilt_body(&mut headers);
    strip_hop_by_hop_response_headers(&mut headers);
    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in &headers {
        builder = builder.header(key, value);
    }
    builder
}

fn codex_native_responses_stream(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
) -> std::pin::Pin<Box<dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send>> {
    let stream = response.bytes_stream();
    if matches!(ctx.app_type, AppType::Codex)
        && ProviderKind::declared(&ctx.provider) == Some(ProviderKind::GitHubCopilot)
    {
        Box::pin(super::providers::copilot_responses::create_stable_item_id_stream(stream))
    } else {
        Box::pin(stream)
    }
}

async fn handle_codex_native_compaction_response(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Result<axum::response::Response, ProxyError> {
    let status = response.status();
    // 错误体和非流式响应照常透传：Codex 的压缩请求总是流式，错误交给它按原样重试。
    if !status.is_success() || !response.is_sse() {
        return process_response(
            response,
            ctx,
            state,
            &CODEX_PARSER_CONFIG,
            false,
            connection_guard,
        )
        .await;
    }

    let (response, terminal_hook) = response.take_success_terminal_hook();
    let builder = rewritten_sse_response_builder(status, response.headers());

    let compaction_stream = super::providers::codex_compaction::create_native_compaction_sse_stream(
        codex_native_responses_stream(response, ctx),
    );
    let usage_collector = create_usage_collector(ctx, state, status.as_u16(), &CODEX_PARSER_CONFIG);
    let logged_stream = create_logged_passthrough_stream_with_terminal_hook(
        compaction_stream,
        ctx.tag,
        usage_collector,
        ctx.streaming_timeout_config(),
        connection_guard,
        terminal_hook,
    );

    builder
        .body(axum::body::Body::from_stream(logged_stream))
        .map_err(|e| {
            log::error!("[{}] 构建压缩回合流式响应失败: {e}", ctx.tag);
            ProxyError::Internal(format!("Failed to build streaming response: {e}"))
        })
}

/// 处理 /v1/responses/compact 请求（OpenAI Responses Compact API - Codex CLI 透传）
pub async fn handle_responses_compact(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_responses_for_app(
        state,
        request,
        AppType::Codex,
        "Codex",
        "codex",
        ResponsesEndpoint::Compact,
    )
    .await
}

/// Handle Codex's standalone Alpha Search protocol as a semantic passthrough.
///
/// Recent Codex clients send web-search commands to a dedicated endpoint instead
/// of embedding them in a Responses request. Keep this path out of the
/// Responses-to-Chat/Anthropic bridges: those formats cannot represent the Alpha
/// Search protocol.
pub async fn handle_alpha_search(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_codex_standalone_passthrough(state, request, "/alpha/search").await
}

/// Handle Codex's legacy Images API endpoint for built-in ImageGen.
pub async fn handle_images_generations(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_codex_standalone_passthrough(state, request, "/images/generations").await
}

/// Handle Codex's legacy Images API edit endpoint for built-in ImageGen.
///
/// Codex switches from `/images/generations` to `/images/edits` whenever the
/// ImageGen tool references existing images (explicit file paths or the last N
/// generated images). The body is plain JSON with data-URL images, so it takes
/// the same standalone passthrough as generations; only the upstream path differs.
pub async fn handle_images_edits(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_codex_standalone_passthrough(state, request, "/images/edits").await
}

async fn handle_codex_standalone_passthrough(
    state: ProxyState,
    request: axum::extract::Request,
    canonical_endpoint: &'static str,
) -> Result<axum::response::Response, ProxyError> {
    let (parts, req_body) = request.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri;
    let mut headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(req_body, MAX_REQUEST_BODY_BYTES).await?;
    let body_bytes = decode_codex_request_body(&mut headers, body_bytes)?;
    let mut body: Value = serde_json::from_slice(&body_bytes)
        .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?;

    let stack = if canonical_endpoint == "/alpha/search" {
        match resolve_stack_target(&state, &AppType::Codex, &mut body) {
            Ok(stack) => stack,
            Err(rejected) => return Ok(*rejected),
        }
    } else {
        None
    };

    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        AppType::Codex,
        "Codex",
        "codex",
        stack,
    )
    .await?;
    let endpoint = endpoint_with_query(&uri, canonical_endpoint);

    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &AppType::Codex,
            method,
            &endpoint,
            super::forwarder::ForwardBody::from_parsed(body, body_bytes),
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            ctx.outbound_model = err.outbound_model.take();
            log_forward_error(&state, &ctx, false, &err.error).await;
            return build_codex_proxy_error_response(&ctx, &endpoint, &err.error, false);
        }
    };

    let connection_guard = result.connection_guard.take();
    ctx.outbound_model = result.outbound_model.take();
    ctx.provider = result.provider;

    process_response(
        result.response,
        &ctx,
        &state,
        &CODEX_PARSER_CONFIG,
        false,
        connection_guard,
    )
    .await
}

pub async fn handle_grokbuild_responses_compact(
    State(state): State<ProxyState>,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    handle_responses_for_app(
        state,
        request,
        AppType::GrokBuild,
        "Grok Build",
        "grokbuild",
        ResponsesEndpoint::Compact,
    )
    .await
}

/// 原生 Responses 透传到官方以外的上游：流式响应补齐函数调用的身份与迟到的
/// 参数（`responses_late_arguments`）。错误体、非流式响应走通用透传，用量按同一套配置统计。
async fn handle_codex_late_arguments_repair(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Result<axum::response::Response, ProxyError> {
    let status = response.status();
    if !status.is_success() || !response.is_sse() {
        return process_response(
            response,
            ctx,
            state,
            &CODEX_PARSER_CONFIG,
            is_stream,
            connection_guard,
        )
        .await;
    }

    let (response, terminal_hook) = response.take_success_terminal_hook();
    let builder = rewritten_sse_response_builder(status, response.headers());
    let repair_stream =
        super::providers::responses_late_arguments::create_late_arguments_repair_stream(
            codex_native_responses_stream(response, ctx),
        );
    let usage_collector = create_usage_collector(ctx, state, status.as_u16(), &CODEX_PARSER_CONFIG);
    let logged_stream = create_logged_passthrough_stream_with_terminal_hook(
        repair_stream,
        ctx.tag,
        usage_collector,
        ctx.streaming_timeout_config(),
        connection_guard,
        terminal_hook,
    );
    builder
        .body(axum::body::Body::from_stream(logged_stream))
        .map_err(|e| {
            log::error!("[{}] 构建补参数流式响应失败: {e}", ctx.tag);
            ProxyError::Internal(format!("Failed to build streaming response: {e}"))
        })
}

/// Response handler for native Responses routes that need namespace restoration
/// (xAI or OpenCode-Muse), xAI request/response sanitization (direct, Copilot,
/// or related routes), and/or Grok Build required-field normalization. Error bodies
/// pass through unchanged. Usage is collected exactly as `process_response`
/// would (same `CODEX_PARSER_CONFIG`).
#[derive(Clone, Copy, Debug)]
struct NativeResponsesRewriteOptions {
    restore_namespaces: bool,
    xai_sanitize: bool,
    grokbuild_compat: bool,
}

async fn handle_codex_xai_native_responses_rewrite(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
    restore_map: std::collections::HashMap<
        String,
        transform_codex_responses_namespace::NamespacedName,
    >,
    options: NativeResponsesRewriteOptions,
) -> Result<axum::response::Response, ProxyError> {
    let NativeResponsesRewriteOptions {
        restore_namespaces,
        xai_sanitize,
        grokbuild_compat,
    } = options;
    let status = response.status();

    // Error bodies (and any non-SSE, non-success response) never contain
    // restorable function calls; hand them to the generic passthrough so error
    // shape and usage handling stay identical to the untransformed path.
    if !status.is_success() {
        return process_response(
            response,
            ctx,
            state,
            &CODEX_PARSER_CONFIG,
            is_stream,
            connection_guard,
        )
        .await;
    }

    let (response, mut terminal_hook) = response.take_success_terminal_hook();

    // A streaming request whose upstream omitted Content-Type is still SSE;
    // buffering it as JSON would stall the client and skip every rewrite.
    if is_sse_response(&response, is_stream) {
        let builder = rewritten_sse_response_builder(status, response.headers());

        // Copilot: stabilize item IDs, then repair late tool arguments, then restore
        // Grok names. Non-xAI third-party Grok Build cards entering this path for
        // annotations normalization must also preserve late-arguments repair.
        let stream = codex_native_responses_stream(response, ctx);
        let needs_late_arguments_repair = (matches!(ctx.app_type, AppType::Codex)
            && ctx.provider.is_github_copilot())
            || (!xai_sanitize
                && super::providers::provider_needs_responses_late_arguments_repair(&ctx.provider));
        let stream: std::pin::Pin<
            Box<dyn futures::Stream<Item = Result<Bytes, std::io::Error>> + Send>,
        > = if needs_late_arguments_repair {
            Box::pin(
                super::providers::responses_late_arguments::create_late_arguments_repair_stream(
                    stream,
                ),
            )
        } else {
            stream
        };
        let restore_stream =
            transform_codex_responses_xai_sanitize::create_xai_native_responses_sse_stream(
                stream,
                restore_map,
                restore_namespaces,
                xai_sanitize,
                grokbuild_compat,
            );
        let usage_collector =
            create_usage_collector(ctx, state, status.as_u16(), &CODEX_PARSER_CONFIG);
        let logged_stream = create_logged_passthrough_stream_with_terminal_hook(
            restore_stream,
            ctx.tag,
            usage_collector,
            ctx.streaming_timeout_config(),
            connection_guard,
            terminal_hook,
        );

        let body = axum::body::Body::from_stream(logged_stream);
        return builder.body(body).map_err(|e| {
            log::error!("[{}] 构建 Responses 兼容流式响应失败: {e}", ctx.tag);
            ProxyError::Internal(format!("Failed to build streaming response: {e}"))
        });
    }

    // Non-streaming: restore the flattened function-call names in the full body,
    // then account usage from the (restore-neutral) Responses payload.
    let _connection_guard = connection_guard;
    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let (mut response_headers, status, body_bytes) =
        read_decoded_body(response, ctx.tag, body_timeout).await?;
    if crate::proxy::response_processor::terminal_json_response_succeeded(&body_bytes) {
        if let Some(hook) = terminal_hook.take() {
            hook().await;
        }
    }
    strip_hop_by_hop_response_headers(&mut response_headers);

    // Apply protocol-preserving compatibility rewrites when the body parses as
    // JSON; otherwise pass the bytes through untouched (a native Responses
    // non-stream body is always JSON, so this only guards against a malformed
    // upstream).
    let compatible_bytes = match serde_json::from_slice::<Value>(&body_bytes) {
        Ok(mut value) => {
            if restore_namespaces {
                transform_codex_responses_namespace::restore_response_namespaces(
                    &mut value,
                    &restore_map,
                );
            }
            if xai_sanitize {
                transform_codex_responses_xai_sanitize::normalize_xai_function_call_integer_arguments(
                    &mut value,
                );
            }
            if grokbuild_compat {
                super::providers::transform_native_responses::ensure_required_response_fields(
                    &mut value,
                );
            }
            if let Some(usage) =
                TokenUsage::from_codex_response_auto(&value).filter(TokenUsage::has_billable_tokens)
            {
                let model = value
                    .get("model")
                    .and_then(|m| m.as_str())
                    .filter(|m| !m.is_empty())
                    .map(str::to_string)
                    .or_else(|| ctx.outbound_model.clone())
                    .unwrap_or_else(|| ctx.request_model.clone());
                let request_model = ctx.request_model.clone();
                let reasoning_effort = ctx.reasoning_effort.clone();
                let outbound_model = ctx
                    .outbound_model
                    .clone()
                    .unwrap_or_else(|| ctx.request_model.clone());
                let app_type_str = ctx.app_type_str;
                let fast = super::usage::codex_pricing::response_tier(&value)
                    .unwrap_or(ctx.requested_fast);
                tokio::spawn({
                    let state = state.clone();
                    let provider_id = ctx.provider.id.clone();
                    let rates = crate::provider::billing_rates(&ctx.provider);
                    let session_id = ctx.session_id.clone();
                    let latency_ms = ctx.latency_ms();
                    async move {
                        log_usage(
                            &state,
                            &provider_id,
                            rates,
                            fast,
                            app_type_str,
                            &model,
                            &request_model,
                            &outbound_model,
                            reasoning_effort.as_deref(),
                            usage,
                            latency_ms,
                            None,
                            false,
                            status.as_u16(),
                            Some(session_id),
                        )
                        .await;
                    }
                });
            }
            match serde_json::to_vec(&value) {
                Ok(bytes) => Bytes::from(bytes),
                Err(e) => {
                    log::error!("[{}] 序列化 Responses 兼容响应失败: {e}", ctx.tag);
                    body_bytes
                }
            }
        }
        Err(_) => body_bytes,
    };

    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }
    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    builder
        .body(axum::body::Body::from(compatible_bytes))
        .map_err(|e| {
            log::error!("[{}] 构建 Responses 兼容响应失败: {e}", ctx.tag);
            ProxyError::Internal(format!("Failed to build response: {e}"))
        })
}

fn should_use_native_responses_compat(native_compat: bool, grokbuild_compat: bool) -> bool {
    native_compat || grokbuild_compat
}

async fn handle_codex_chat_to_responses_transform(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
    tool_context: transform_codex_chat::CodexToolContext,
) -> Result<axum::response::Response, ProxyError> {
    let (response, mut terminal_hook) = response.take_success_terminal_hook();
    let status = response.status();

    if !status.is_success() {
        // 上游 Chat 错误体形状与 Responses 不一致（如 MiniMax 的 base_resp、自定义 detail 字段）；
        // 直接透传会让 Codex 客户端无法识别错误码。这里统一转换为 Responses 风格
        // `{"error": {message, type, code, param}}`。输入超限的流式请求返回
        // response.failed 以支持压缩恢复；其余错误保留原始 HTTP 状态码。
        return handle_codex_chat_error_response(response, ctx, status, is_stream).await;
    }

    if is_stream || response.is_sse() {
        let stream = response.bytes_stream();
        let sse_stream = create_responses_sse_stream_from_chat_with_context(stream, tool_context);
        let sse_stream = stamp_sequence_numbers(sse_stream);
        let sse_stream = record_responses_sse_stream(
            sse_stream,
            state.codex_chat_history.clone(),
            ctx.session_client_provided.then(|| ctx.session_id.clone()),
        );

        let usage_collector = if usage_logging_enabled(state) {
            let state = state.clone();
            let requested_fast = ctx.requested_fast;
            let provider_id = ctx.provider.id.clone();
            let rates = crate::provider::billing_rates(&ctx.provider);
            let request_model = ctx.request_model.clone();
            let reasoning_effort = ctx.reasoning_effort.clone();
            // 接管/模型覆写场景的归因兜底：出站真值优先于客户端请求别名
            let fallback_model = ctx
                .outbound_model
                .clone()
                .unwrap_or_else(|| ctx.request_model.clone());
            let app_type_str = ctx.app_type_str;
            let start_time = ctx.start_time;
            let session_id = ctx.session_id.clone();

            Some(SseUsageCollector::new_for_converted_stream(
                start_time,
                Some(codex_stream_usage_event_filter),
                move |events, first_token_ms| {
                    let fast = super::usage::codex_pricing::stream_fast(&events, requested_fast);
                    let usage =
                        TokenUsage::from_codex_stream_events_auto(&events).unwrap_or_default();
                    // 上游遵守 OpenAI 语义省略 usage 时，Chat→Responses 转换器会合成一个
                    // 全 0 的 response.completed，from_codex_response 对 input/output 字段
                    // 存在（哪怕=0）即返回 Some。缺 nonzero 闸门会让全 0 usage 也被写入：
                    // message_id=None → dedup_request_id 退化为随机 UUID，无法去重，每笔
                    // 请求插入一条无意义空行、虚增请求数。对齐 Claude transform handler 的 skip。
                    if !usage.has_billable_tokens() {
                        log::debug!("[Codex] 流式响应 usage 全 0 或缺失，跳过消费记录");
                        return;
                    }
                    let model = usage
                        .model
                        .clone()
                        .filter(|m| !m.is_empty())
                        .unwrap_or_else(|| fallback_model.clone());
                    let latency_ms = start_time.elapsed().as_millis() as u64;

                    let state = state.clone();
                    let provider_id = provider_id.clone();
                    let request_model = request_model.clone();
                    let reasoning_effort = reasoning_effort.clone();
                    let outbound_model = fallback_model.clone();
                    let session_id = session_id.clone();

                    tokio::spawn(async move {
                        log_usage(
                            &state,
                            &provider_id,
                            rates,
                            fast,
                            app_type_str,
                            &model,
                            &request_model,
                            &outbound_model,
                            reasoning_effort.as_deref(),
                            usage,
                            latency_ms,
                            first_token_ms,
                            true,
                            status.as_u16(),
                            Some(session_id),
                        )
                        .await;
                    });
                },
            ))
        } else {
            None
        };

        let logged_stream = create_logged_passthrough_stream_with_terminal_hook(
            sse_stream,
            ctx.tag,
            usage_collector,
            ctx.streaming_timeout_config(),
            connection_guard,
            terminal_hook,
        );

        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "Content-Type",
            axum::http::HeaderValue::from_static("text/event-stream"),
        );
        headers.insert(
            "Cache-Control",
            axum::http::HeaderValue::from_static("no-cache"),
        );

        let body = axum::body::Body::from_stream(logged_stream);
        return Ok((headers, body).into_response());
    }

    let _connection_guard = connection_guard;
    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let (mut response_headers, status, body_bytes) =
        read_decoded_body(response, ctx.tag, body_timeout).await?;
    let body_str = String::from_utf8_lossy(&body_bytes);
    let chat_response: Value = match serde_json::from_slice(&body_bytes) {
        Ok(value) => value,
        // 与 Claude 侧 handle_claude_transform 对称的兜底嗅探（#2234）：
        // 上游对 stream:false 返回未标记 Content-Type 的 SSE 体时按 SSE 聚合。
        Err(_) if body_looks_like_sse(&body_str) => {
            log::warn!("[Codex] 上游对非流请求返回未标记的 SSE 体，按 Chat SSE 聚合兜底");
            // 聚合也失败时：服务端日志只记录长度，并给客户端错误附带现场诊断（C7）
            chat_sse_to_response_value(&body_str).map_err(|e| {
                log::error!(
                    "[Codex] SSE 聚合兜底失败: {e}, body_bytes={}",
                    body_bytes.len()
                );
                aggregate_fallback_error(e, &response_headers, &body_str)
            })?
        }
        Err(e) => {
            log::error!(
                "[Codex] 解析 Chat 上游响应失败: {e}, body_bytes={}",
                body_bytes.len()
            );
            return Err(upstream_body_parse_error(
                "Failed to parse upstream chat response",
                &e,
                &response_headers,
                &body_str,
            ));
        }
    };
    let successful_terminal =
        terminal_hook.is_some() && terminal_value_response_succeeded(&chat_response);
    // The upstream has already billed this request even if output conversion fails.
    let chat_response = transform::unwrap_chat_completion_envelope(chat_response);
    let usage = chat_response.get("usage").and_then(|usage| {
        TokenUsage::from_codex_response(&json!({
            "id": chat_response["id"].as_str().filter(|id| !id.is_empty())
                .map(|id| transform_codex_chat::response_id_from_chat_id(Some(id))),
            "model": chat_response.get("model"),
            "usage": transform_codex_chat::chat_usage_to_responses_usage(Some(usage)),
        }))
    });
    let fast =
        super::usage::codex_pricing::response_tier(&chat_response).unwrap_or(ctx.requested_fast);
    let converted = transform_codex_chat::chat_completion_to_response_with_context(
        chat_response,
        &tool_context,
    );

    if let Some(usage) = usage.filter(TokenUsage::has_billable_tokens) {
        let model = usage
            .model
            .clone()
            .filter(|model| !model.is_empty())
            .or_else(|| ctx.outbound_model.clone())
            .unwrap_or_else(|| ctx.request_model.clone());
        let request_model = ctx.request_model.clone();
        let reasoning_effort = ctx.reasoning_effort.clone();
        let outbound_model = ctx
            .outbound_model
            .clone()
            .unwrap_or_else(|| ctx.request_model.clone());
        let app_type_str = ctx.app_type_str;
        let write = {
            let state = state.clone();
            let provider_id = ctx.provider.id.clone();
            let rates = crate::provider::billing_rates(&ctx.provider);
            let session_id = ctx.session_id.clone();
            let latency_ms = ctx.latency_ms();
            async move {
                log_usage(
                    &state,
                    &provider_id,
                    rates,
                    fast,
                    app_type_str,
                    &model,
                    &request_model,
                    &outbound_model,
                    reasoning_effort.as_deref(),
                    usage,
                    latency_ms,
                    None,
                    false,
                    status.as_u16(),
                    Some(session_id),
                )
                .await;
            }
        };
        if converted.is_err() {
            write.await;
        } else {
            tokio::spawn(write);
        }
    }
    let responses_response = converted.inspect_err(|error| {
        log::error!("[Codex] Chat → Responses 响应转换失败: {error}");
    })?;
    if successful_terminal {
        if let Some(hook) = terminal_hook.take() {
            hook().await;
        }
    }
    state
        .codex_chat_history
        .record_response(
            &responses_response,
            ctx.session_client_provided
                .then_some(ctx.session_id.as_str()),
        )
        .await;

    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    strip_hop_by_hop_response_headers(&mut response_headers);
    // Builder::header 是 append 语义；不先 remove 会和上游 Content-Type 双发。
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }
    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );

    let response_body = serde_json::to_vec(&responses_response).map_err(|e| {
        log::error!("[Codex] 序列化 Responses 响应失败: {e}");
        ProxyError::TransformError(format!("Failed to serialize responses response: {e}"))
    })?;

    builder
        .body(axum::body::Body::from(response_body))
        .map_err(|e| {
            log::error!("[Codex] 构建 Responses 响应失败: {e}");
            ProxyError::Internal(format!("Failed to build response: {e}"))
        })
}

/// Response-transform handler for the Codex (Responses) ↔ Anthropic Messages gateway.
///
/// Parallel to `handle_codex_chat_to_responses_transform`: the upstream speaks
/// Anthropic Messages, and this converts the response back into the Responses form
/// Codex expects (both streaming and non-streaming). Error bodies reuse
/// `handle_codex_chat_error_response` (whose extraction logic also works for
/// Anthropic's `{"error":{type,message}}`). It does not involve codex_chat_history
/// (tool ids round-trip natively through Anthropic).
async fn handle_codex_anthropic_to_responses_transform(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
    codex_tool_context: transform_codex_chat::CodexToolContext,
) -> Result<axum::response::Response, ProxyError> {
    let (response, mut terminal_hook) = response.take_success_terminal_hook();
    let status = response.status();

    if !status.is_success() {
        return handle_codex_chat_error_response(response, ctx, status, is_stream).await;
    }

    // Preserve live streaming when the gateway marks SSE correctly or omits an
    // explicit JSON media type. Explicit JSON is buffered below so 2xx error
    // envelopes and gateways that ignore stream:true can be converted faithfully.
    if response.is_sse() || (is_stream && !response.is_json()) {
        let stream = response.bytes_stream();
        let sse_stream =
            create_responses_sse_stream_from_anthropic_with_context(stream, codex_tool_context);
        return build_codex_converted_sse_response(
            sse_stream,
            ctx,
            state,
            status,
            connection_guard,
            terminal_hook,
            CodexStreamTiming::Anthropic,
        );
    }

    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let (mut response_headers, status, body_bytes) =
        read_decoded_body(response, ctx.tag, body_timeout).await?;
    let body_str = String::from_utf8_lossy(&body_bytes);
    let anthropic_response: Value = match serde_json::from_slice(&body_bytes) {
        Ok(value) => value,
        // Fallback sniffing symmetric to the chat / claude side (#2234): when the
        // upstream returns an Anthropic SSE body with an unmarked Content-Type,
        // aggregate it back into a message before continuing the conversion.
        Err(_) if body_looks_like_sse(&body_str) => {
            log::warn!("[Codex] Upstream returned an unmarked Anthropic SSE body, falling back to aggregation");
            transform_codex_anthropic::anthropic_sse_to_message_value(&body_str).map_err(|e| {
                log::error!("[Codex] Failed to aggregate Anthropic SSE body: {e}");
                e
            })?
        }
        Err(e) => {
            log::error!(
                "[Codex] Failed to parse Anthropic upstream response: {e}, body_bytes={}",
                body_bytes.len()
            );
            return Err(upstream_body_parse_error(
                "Failed to parse upstream anthropic response",
                &e,
                &response_headers,
                &body_str,
            ));
        }
    };

    if is_stream {
        let events =
            responses_sse_events_from_anthropic_message(&anthropic_response, codex_tool_context);
        let sse_stream = futures::stream::iter(events.into_iter().map(Ok::<Bytes, std::io::Error>));
        return build_codex_converted_sse_response(
            sse_stream,
            ctx,
            state,
            status,
            connection_guard,
            terminal_hook,
            CodexStreamTiming::Anthropic,
        );
    }

    let _connection_guard = connection_guard;
    let successful_terminal =
        terminal_hook.is_some() && terminal_value_response_succeeded(&anthropic_response);
    let responses_response =
        transform_codex_anthropic::anthropic_response_to_responses_with_context(
            anthropic_response,
            &codex_tool_context,
        )
        .map_err(|e| {
            log::error!("[Codex] Failed to convert Anthropic response to Responses: {e}");
            e
        })?;

    if successful_terminal {
        if let Some(hook) = terminal_hook.take() {
            hook().await;
        }
    }

    if let Some(usage) = TokenUsage::from_codex_response_auto(&responses_response)
        .filter(TokenUsage::has_billable_tokens)
    {
        let model = responses_response
            .get("model")
            .and_then(|m| m.as_str())
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .or_else(|| ctx.outbound_model.clone())
            .unwrap_or_else(|| ctx.request_model.clone());
        let request_model = ctx.request_model.clone();
        let reasoning_effort = ctx.reasoning_effort.clone();
        let outbound_model = ctx
            .outbound_model
            .clone()
            .unwrap_or_else(|| ctx.request_model.clone());
        let app_type_str = ctx.app_type_str;
        tokio::spawn({
            let state = state.clone();
            let provider_id = ctx.provider.id.clone();
            let rates = crate::provider::billing_rates(&ctx.provider);
            let session_id = ctx.session_id.clone();
            let latency_ms = ctx.latency_ms();
            async move {
                log_usage(
                    &state,
                    &provider_id,
                    rates,
                    false,
                    app_type_str,
                    &model,
                    &request_model,
                    &outbound_model,
                    reasoning_effort.as_deref(),
                    usage,
                    latency_ms,
                    None,
                    false,
                    status.as_u16(),
                    Some(session_id),
                )
                .await;
            }
        });
    }

    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    strip_hop_by_hop_response_headers(&mut response_headers);
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }
    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );

    let response_body = serde_json::to_vec(&responses_response).map_err(|e| {
        log::error!("[Codex] Failed to serialize Responses response: {e}");
        ProxyError::TransformError(format!("Failed to serialize responses response: {e}"))
    })?;

    builder
        .body(axum::body::Body::from(response_body))
        .map_err(|e| {
            log::error!("[Codex] Failed to build Responses response: {e}");
            ProxyError::Internal(format!("Failed to build response: {e}"))
        })
}

/// Response-transform handler for the Codex (Responses) ↔ Gemini Native gateway.
async fn handle_codex_gemini_to_responses_transform(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
    mut codex_tool_context: transform_codex_chat::CodexToolContext,
    responses_endpoint: ResponsesEndpoint,
) -> Result<axum::response::Response, ProxyError> {
    let standalone_compaction = responses_endpoint == ResponsesEndpoint::Compact;
    let is_stream = is_stream && !standalone_compaction;
    if standalone_compaction {
        codex_tool_context.mark_compaction_request();
    }
    let (response, mut terminal_hook) = response.take_success_terminal_hook();
    let status = response.status();

    if !status.is_success() {
        return handle_codex_chat_error_response(response, ctx, status, is_stream).await;
    }

    let fallback_model = ctx
        .outbound_model
        .clone()
        .or_else(|| (!ctx.request_model.is_empty()).then(|| ctx.request_model.clone()));
    let shadow_session_id = ctx.session_client_provided.then(|| ctx.session_id.clone());

    let upstream_is_sse = response.is_sse();
    if is_stream && (upstream_is_sse || !response.is_json()) {
        let stream = response.bytes_stream();
        let sse_stream = create_responses_sse_stream_from_gemini(
            stream,
            codex_tool_context,
            Some(state.gemini_shadow.clone()),
            Some(ctx.provider.id.clone()),
            shadow_session_id,
            fallback_model,
        );
        return build_codex_converted_sse_response(
            sse_stream,
            ctx,
            state,
            status,
            connection_guard,
            terminal_hook,
            CodexStreamTiming::Gemini,
        );
    }

    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let (mut response_headers, status, body_bytes) =
        read_decoded_body(response, ctx.tag, body_timeout).await?;
    let body_str = String::from_utf8_lossy(&body_bytes);
    let gemini_response: Value = match serde_json::from_slice(&body_bytes) {
        Ok(value) => value,
        Err(_) if upstream_is_sse || body_looks_like_sse(&body_str) => {
            if !upstream_is_sse {
                log::warn!(
                    "[Codex] Upstream returned an unmarked Gemini SSE body, falling back to aggregation"
                );
            }
            transform_codex_gemini::gemini_sse_to_response_value(&body_str).map_err(|e| {
                log::error!("[Codex] Failed to aggregate Gemini SSE body: {e}");
                e
            })?
        }
        Err(e) => {
            log::error!(
                "[Codex] Failed to parse Gemini upstream response: {e}, body_bytes={}",
                body_bytes.len()
            );
            return Err(upstream_body_parse_error(
                "Failed to parse upstream gemini response",
                &e,
                &response_headers,
                &body_str,
            ));
        }
    };

    if is_stream {
        let events = responses_sse_events_from_gemini_response(
            gemini_response,
            &codex_tool_context,
            Some(state.gemini_shadow.as_ref()),
            Some(&ctx.provider.id),
            shadow_session_id.as_deref(),
            fallback_model.as_deref(),
        )?;
        let sse_stream = futures::stream::iter(events.into_iter().map(Ok::<Bytes, std::io::Error>));
        return build_codex_converted_sse_response(
            sse_stream,
            ctx,
            state,
            status,
            connection_guard,
            terminal_hook,
            CodexStreamTiming::BufferedGemini,
        );
    }

    let _connection_guard = connection_guard;
    let mut responses_response = transform_codex_gemini::gemini_response_to_responses_with_shadow(
        gemini_response,
        &codex_tool_context,
        Some(state.gemini_shadow.as_ref()),
        Some(&ctx.provider.id),
        shadow_session_id.as_deref(),
        fallback_model.as_deref(),
    )
    .map_err(|e| {
        log::error!("[Codex] Failed to convert Gemini response to Responses: {e}");
        e
    })?;

    let failed_compaction =
        standalone_compaction && !terminal_value_response_succeeded(&responses_response);
    if let Some(usage) = TokenUsage::from_codex_response_auto(&responses_response)
        .filter(TokenUsage::has_billable_tokens)
    {
        let model = responses_response
            .get("model")
            .and_then(|m| m.as_str())
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .or_else(|| ctx.outbound_model.clone())
            .unwrap_or_else(|| ctx.request_model.clone());
        let request_model = ctx.request_model.clone();
        let reasoning_effort = ctx.reasoning_effort.clone();
        let outbound_model = ctx
            .outbound_model
            .clone()
            .unwrap_or_else(|| ctx.request_model.clone());
        let app_type_str = ctx.app_type_str;
        let write_usage = {
            let state = state.clone();
            let provider_id = ctx.provider.id.clone();
            let rates = crate::provider::billing_rates(&ctx.provider);
            let session_id = ctx.session_id.clone();
            let latency_ms = ctx.latency_ms();
            async move {
                log_usage(
                    &state,
                    &provider_id,
                    rates,
                    false,
                    app_type_str,
                    &model,
                    &request_model,
                    &outbound_model,
                    reasoning_effort.as_deref(),
                    usage,
                    latency_ms,
                    None,
                    false,
                    status.as_u16(),
                    Some(session_id),
                )
                .await;
            }
        };
        if failed_compaction {
            write_usage.await;
        } else {
            tokio::spawn(write_usage);
        }
    }

    if failed_compaction {
        return Err(ProxyError::TransformError(
            "Gemini did not complete the compaction summary".to_string(),
        ));
    }
    if standalone_compaction {
        responses_response["object"] = json!("response.compaction");
        responses_response["created_at"] = json!(chrono::Utc::now().timestamp());
    }
    if terminal_hook.is_some() && terminal_value_response_succeeded(&responses_response) {
        if let Some(hook) = terminal_hook.take() {
            hook().await;
        }
    }

    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    strip_hop_by_hop_response_headers(&mut response_headers);
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }
    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );

    let response_body = serde_json::to_vec(&responses_response).map_err(|e| {
        log::error!("[Codex] Failed to serialize Responses response: {e}");
        ProxyError::TransformError(format!("Failed to serialize responses response: {e}"))
    })?;

    builder
        .body(axum::body::Body::from(response_body))
        .map_err(|e| {
            log::error!("[Codex] Failed to build Responses response: {e}");
            ProxyError::Internal(format!("Failed to build response: {e}"))
        })
}

#[derive(Clone, Copy)]
enum CodexStreamTiming {
    Anthropic,
    Gemini,
    BufferedGemini,
}

impl CodexStreamTiming {
    fn first_token_ms(self, events: &[Value], measured_ms: Option<u64>) -> Option<u64> {
        match self {
            Self::Anthropic => measured_ms,
            Self::BufferedGemini => None,
            // The converted stream measures visible output. Hidden thinking is
            // charged, and tool items are emitted together at stream end.
            // Keep billing for both, but only time plain text generation.
            Self::Gemini => measured_ms.filter(|_| {
                events.iter().any(|event| {
                    let Some(response) = event.get("response") else {
                        return false;
                    };
                    response.get("status").and_then(Value::as_str) == Some("completed")
                        && response
                            .pointer("/usage/output_tokens_details/reasoning_tokens")
                            .and_then(Value::as_u64)
                            == Some(0)
                        && response
                            .get("output")
                            .and_then(Value::as_array)
                            .is_some_and(|items| {
                                !items.is_empty()
                                    && items.iter().all(|item| {
                                        item.get("type").and_then(Value::as_str) == Some("message")
                                    })
                            })
                })
            }),
        }
    }
}

fn build_codex_converted_sse_response(
    sse_stream: impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    ctx: &RequestContext,
    state: &ProxyState,
    status: StatusCode,
    connection_guard: Option<ActiveConnectionGuard>,
    terminal_hook: Option<super::hyper_client::SuccessTerminalHook>,
    timing: CodexStreamTiming,
) -> Result<axum::response::Response, ProxyError> {
    let usage_collector = if usage_logging_enabled(state) {
        let state = state.clone();
        let provider_id = ctx.provider.id.clone();
        let rates = crate::provider::billing_rates(&ctx.provider);
        let request_model = ctx.request_model.clone();
        let reasoning_effort = ctx.reasoning_effort.clone();
        let fallback_model = ctx
            .outbound_model
            .clone()
            .unwrap_or_else(|| ctx.request_model.clone());
        let app_type_str = ctx.app_type_str;
        let start_time = ctx.start_time;
        let session_id = ctx.session_id.clone();

        Some(SseUsageCollector::new_for_converted_stream(
            start_time,
            Some(codex_stream_usage_event_filter),
            move |events, first_token_ms| {
                let first_token_ms = timing.first_token_ms(&events, first_token_ms);
                let usage = TokenUsage::from_codex_stream_events_auto(&events).unwrap_or_default();
                if !usage.has_billable_tokens() {
                    log::debug!("[Codex] Converted streaming response usage is all-zero or missing, skipping usage recording");
                    return;
                }
                let model = usage
                    .model
                    .clone()
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| fallback_model.clone());
                let latency_ms = start_time.elapsed().as_millis() as u64;

                let state = state.clone();
                let provider_id = provider_id.clone();
                let request_model = request_model.clone();
                let reasoning_effort = reasoning_effort.clone();
                let outbound_model = fallback_model.clone();
                let session_id = session_id.clone();

                tokio::spawn(async move {
                    log_usage(
                        &state,
                        &provider_id,
                        rates,
                        false,
                        app_type_str,
                        &model,
                        &request_model,
                        &outbound_model,
                        reasoning_effort.as_deref(),
                        usage,
                        latency_ms,
                        first_token_ms,
                        true,
                        status.as_u16(),
                        Some(session_id),
                    )
                    .await;
                });
            },
        ))
    } else {
        None
    };

    let logged_stream = create_logged_passthrough_stream_with_terminal_hook(
        stamp_sequence_numbers(sse_stream),
        ctx.tag,
        usage_collector,
        ctx.streaming_timeout_config(),
        connection_guard,
        terminal_hook,
    );

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        "Content-Type",
        axum::http::HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(
        "Cache-Control",
        axum::http::HeaderValue::from_static("no-cache"),
    );

    let body = axum::body::Body::from_stream(logged_stream);
    Ok((headers, body).into_response())
}

/// 把上游 Chat Completions 的错误响应转换为 Responses API 错误形状。
///
/// 与正常响应分支配套：正常响应已经被改写成 Responses 形式，错误响应若仍保留
/// Chat 错误体（如 MiniMax 的 `{"base_resp": {"status_code": 2013}}`），Codex
/// 客户端的错误处理就无法对齐字段。这里读取上游 body、规整成
/// `{"error": {message, type, code, param}}`。输入超限的流式请求返回
/// `response.failed` 以支持压缩恢复；其余错误保留原始 HTTP 状态码。
async fn handle_codex_chat_error_response(
    response: super::hyper_client::ProxyResponse,
    ctx: &RequestContext,
    status: axum::http::StatusCode,
    is_stream: bool,
) -> Result<axum::response::Response, ProxyError> {
    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            std::time::Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            std::time::Duration::ZERO
        };
    let (mut response_headers, _status, body_bytes) =
        read_decoded_body(response, ctx.tag, body_timeout).await?;

    // 非 JSON 上游错误体（Cloudflare HTML、纯文本 "Unauthorized" 等）若丢成 None，
    // 客户端就看不到原始诊断信息；包成 Value::String 走转换函数的字符串分支。
    let parsed_value: Value = match serde_json::from_slice::<Value>(&body_bytes) {
        Ok(value) => value,
        Err(_) => {
            const MAX_RAW_ERROR_BYTES: usize = 1024;
            let lossy = String::from_utf8_lossy(&body_bytes);
            let truncated = if lossy.len() > MAX_RAW_ERROR_BYTES {
                let mut end = MAX_RAW_ERROR_BYTES;
                while end > 0 && !lossy.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}…(truncated)", &lossy[..end])
            } else {
                lossy.into_owned()
            };
            log::warn!(
                "[Codex] Chat 错误响应不是合法 JSON，按文本透传: body_bytes={} (content omitted)",
                body_bytes.len()
            );
            Value::String(truncated)
        }
    };

    let responses_error = transform_codex_chat::chat_error_to_response_error(Some(&parsed_value));
    if let Some(response) =
        codex_context_window_sse_response(&ctx.request_model, &responses_error, status, is_stream)
    {
        return Ok(response);
    }

    strip_entity_headers_for_rebuilt_body(&mut response_headers);
    strip_hop_by_hop_response_headers(&mut response_headers);
    // Builder::header 是 append 语义；不先 remove 会和上游 Content-Type 双发。
    response_headers.remove(axum::http::header::CONTENT_TYPE);

    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }
    builder = builder.header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );

    let body = serde_json::to_vec(&responses_error).map_err(|e| {
        log::error!("[Codex] 序列化 Responses 错误体失败: {e}");
        ProxyError::TransformError(format!("Failed to serialize responses error: {e}"))
    })?;

    builder.body(axum::body::Body::from(body)).map_err(|e| {
        log::error!("[Codex] 构建 Responses 错误响应失败: {e}");
        ProxyError::Internal(format!("Failed to build response: {e}"))
    })
}

/// 把转发层（非上游响应）的失败构造成富化的 Codex 错误响应。
///
/// 与 `handle_codex_chat_error_response`（处理上游真实错误响应、复制上游头）不同，
/// 这里没有上游响应可参照，只产出一个 `application/json` 错误体。状态码走
/// `map_proxy_error_to_status`，该函数已与 `ProxyError::into_response` 对齐。
/// 输入超限的 Responses 流式请求通过 `response.failed` 交给 Codex 的压缩恢复逻辑。
///
/// 注意：`endpoint` 经 `endpoint_with_query` 可能携带 query（如 `?beta=true`）并被
/// 原样写入错误体。当前 Codex 端点不在 query 里放凭证，故安全；若将来复用到
/// query 携带密钥的端点（如 Gemini 的 `?key=`），需先脱敏再回显。
fn build_codex_proxy_error_response(
    ctx: &RequestContext,
    endpoint: &str,
    error: &ProxyError,
    is_stream: bool,
) -> Result<axum::response::Response, ProxyError> {
    let status = axum::http::StatusCode::from_u16(map_proxy_error_to_status(error))
        .unwrap_or(axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    let body = codex_proxy_error_json(&ctx.provider.name, &ctx.request_model, endpoint, error);
    let responses_endpoint = matches!(
        endpoint.split('?').next(),
        Some("/responses" | "/v1/responses")
    );
    if let Some(response) = codex_context_window_sse_response(
        &ctx.request_model,
        &body,
        status,
        is_stream && responses_endpoint,
    ) {
        return Ok(response);
    }
    let body = serde_json::to_vec(&body).map_err(|e| {
        log::error!("[Codex] 序列化代理错误体失败: {e}");
        ProxyError::Internal(format!("Failed to serialize proxy error: {e}"))
    })?;

    axum::response::Response::builder()
        .status(status)
        .header(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        )
        .body(axum::body::Body::from(body))
        .map_err(|e| {
            log::error!("[Codex] 构建代理错误响应失败: {e}");
            ProxyError::Internal(format!("Failed to build proxy error response: {e}"))
        })
}

/// Codex recognizes context-budget failures in `response.failed` SSE events.
/// A bare HTTP 400 is an invalid request to the client, even when its JSON has
/// the right code. Return a failed stream so local compaction can trim history
/// and retry. Other HTTP errors and non-streaming callers keep their status.
fn codex_context_window_sse_response(
    model: &str,
    body: &Value,
    status: StatusCode,
    is_stream: bool,
) -> Option<axum::response::Response> {
    if !is_stream
        || status != StatusCode::BAD_REQUEST
        || body.pointer("/error/code").and_then(Value::as_str) != Some("context_length_exceeded")
    {
        return None;
    }
    let response = json!({
        "id": format!("resp_{}", uuid::Uuid::new_v4().simple()),
        "object": "response",
        "created_at": chrono::Utc::now().timestamp(),
        "status": "failed",
        "model": model,
        "output": [],
        "error": body["error"],
    });
    Some(
        (
            StatusCode::OK,
            [
                (axum::http::header::CONTENT_TYPE, "text/event-stream"),
                (axum::http::header::CACHE_CONTROL, "no-cache"),
            ],
            super::providers::codex_responses_sse::response_failed(&response),
        )
            .into_response(),
    )
}

fn codex_proxy_error_json(
    provider_name: &str,
    request_model: &str,
    endpoint: &str,
    error: &ProxyError,
) -> Value {
    let (mut body, upstream_status) = match error {
        ProxyError::UpstreamError { status, body } => {
            let parsed_body = body
                .as_deref()
                .map(|body| serde_json::from_str::<Value>(body).unwrap_or_else(|_| json!(body)));
            (
                transform_codex_chat::chat_error_to_response_error(parsed_body.as_ref()),
                Some(*status),
            )
        }
        _ => (
            json!({
                "error": {
                    "message": get_error_message(error),
                    "type": "proxy_error",
                    "code": codex_proxy_error_code(error),
                    "param": Value::Null,
                }
            }),
            None,
        ),
    };

    let Some(error_obj) = body
        .get_mut("error")
        .and_then(|value| value.as_object_mut())
    else {
        return body;
    };

    let message = if upstream_status == Some(413) {
        // 413 来自上游渠道商的网关（典型是 nginx 的 client_max_body_size），不是 CC
        // Switch 本地代理的限制（本地 DefaultBodyLimit 已放到 200MB）。上游响应体往往是
        // 一整段 nginx HTML，对用户毫无价值，这里替换成明确指向上游 + 可操作的指引，
        // 避免「以为是 CC Switch 封装了 nginx / 是本地代理的锅」这种反复出现的误解。
        format!(
            concat!(
                "Upstream provider rejected the request with HTTP 413 (Payload Too Large). ",
                "The request body exceeds the upstream gateway's size limit; this is the ",
                "provider's server-side limit, not a CC Switch limit. ",
                "Provider: {provider}; model: {model}; endpoint: {endpoint}. ",
                "To recover, shrink the request: run /compact, remove large pasted logs or ",
                "inline images, or ask the provider to raise its request body limit ",
                "(e.g. nginx client_max_body_size)."
            ),
            provider = provider_name,
            model = request_model,
            endpoint = endpoint,
        )
    } else {
        let cause = error_obj
            .get("message")
            .and_then(|value| value.as_str())
            .map(ToString::to_string)
            .filter(|message| !message.trim().is_empty())
            .unwrap_or_else(|| get_error_message(error));
        let status_fragment = upstream_status
            .map(|status| format!("; upstream_status: HTTP {status}"))
            .unwrap_or_default();
        format!(
            "CC Switch local proxy failed while handling Codex endpoint {endpoint}. Provider: {provider_name}; model: {request_model}{status_fragment}; cause: {cause}"
        )
    };

    error_obj.insert(
        "message".to_string(),
        Value::String(compact_error_message(&message, 1800)),
    );

    if error_obj
        .get("type")
        .and_then(|value| value.as_str())
        .map(|value| value.trim().is_empty())
        .unwrap_or(true)
    {
        error_obj.insert("type".to_string(), Value::String("proxy_error".to_string()));
    }

    if error_obj.get("code").map(Value::is_null).unwrap_or(true) {
        error_obj.insert(
            "code".to_string(),
            Value::String(codex_proxy_error_code(error).to_string()),
        );
    }

    if !error_obj.contains_key("param") {
        error_obj.insert("param".to_string(), Value::Null);
    }

    error_obj.insert(
        "provider".to_string(),
        Value::String(provider_name.to_string()),
    );
    error_obj.insert(
        "model".to_string(),
        Value::String(request_model.to_string()),
    );
    // 仅用于 Codex 本地路由；不要复用到 query 可能携带凭证的端点。
    error_obj.insert("endpoint".to_string(), Value::String(endpoint.to_string()));
    if let Some(status) = upstream_status {
        error_obj.insert(
            "upstream_status".to_string(),
            Value::Number(serde_json::Number::from(status)),
        );
    }

    body
}

fn codex_proxy_error_code(error: &ProxyError) -> &'static str {
    match error {
        ProxyError::CodexQuotaProtection(_) => "cc_switch_codex_quota_protection",
        ProxyError::CodexOfficialLoginPaused => "cc_switch_codex_official_login_paused",
        ProxyError::ForwardFailed(_) => "cc_switch_forward_failed",
        ProxyError::Timeout(_) => "cc_switch_timeout",
        ProxyError::NoAvailableProvider => "cc_switch_no_available_provider",
        ProxyError::AllProvidersCircuitOpen => "cc_switch_all_providers_circuit_open",
        ProxyError::NoProvidersConfigured => "cc_switch_no_providers_configured",
        ProxyError::MaxRetriesExceeded => "cc_switch_max_retries_exceeded",
        ProxyError::ConfigError(_) => "cc_switch_config_error",
        ProxyError::TransformError(_) => "cc_switch_transform_error",
        ProxyError::InvalidRequest(_) => "cc_switch_invalid_request",
        ProxyError::AuthError(_) => "cc_switch_auth_error",
        ProxyError::UpstreamError { .. } => "cc_switch_upstream_error",
        ProxyError::DatabaseError(_) => "cc_switch_database_error",
        ProxyError::Internal(_) => "cc_switch_internal_error",
        ProxyError::AlreadyRunning
        | ProxyError::NotRunning
        | ProxyError::BindFailed(_)
        | ProxyError::StopTimeout
        | ProxyError::StopFailed(_)
        | ProxyError::RequestBodyTooLarge(_)
        | ProxyError::ResponseBodyTooLarge(_) => "cc_switch_proxy_error",
    }
}

fn compact_error_message(message: &str, max_chars: usize) -> String {
    let normalized = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }

    let truncated = normalized
        .chars()
        .take(max_chars)
        .collect::<String>()
        .trim_end()
        .to_string();
    format!("{truncated}…(truncated)")
}

// ============================================================================
// Gemini API 处理器
// ============================================================================

/// 处理 Gemini API 请求（透传，包括查询参数）
pub async fn handle_gemini(
    State(state): State<ProxyState>,
    uri: axum::http::Uri,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    let (parts, req_body) = request.into_parts();
    let method = parts.method.clone();
    let headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(req_body, MAX_REQUEST_BODY_BYTES).await?;
    // GET 类只读端点（/v1beta/models、/v1beta/models/<model> 等）没有请求体，
    // 不能强制 parse 为 JSON —— 否则空 body 会被拒绝。
    let body: Value = if body_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body_bytes)
            .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?
    };

    // Gemini 的模型名称在 URI 中
    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        AppType::Gemini,
        "Gemini",
        "gemini",
        None,
    )
    .await?
    .with_model_from_uri(&uri);

    // 提取完整的路径和查询参数
    let endpoint = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or(uri.path());

    let is_stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &AppType::Gemini,
            method,
            endpoint,
            super::forwarder::ForwardBody::from_parsed(body, body_bytes),
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            ctx.outbound_model = err.outbound_model.take();
            log_forward_error(&state, &ctx, is_stream, &err.error).await;
            return Err(err.error);
        }
    };

    let connection_guard = result.connection_guard.take();
    ctx.outbound_model = result.outbound_model.take();
    ctx.provider = result.provider;
    let response = result.response;

    process_response(
        response,
        &ctx,
        &state,
        &GEMINI_PARSER_CONFIG,
        is_stream,
        connection_guard,
    )
    .await
}

/// Antigravity 路由模式的入口（`/agy/v1beta/*`、`/agy/v1/*`）：去掉 `/agy` 前缀后原样转给
/// 路由那家，genai 和 openai 两种协议都不转格式。
///
/// 路由那家限定了模型时，genai 的 `GET /v1beta/models` 由代理按那家的模型表现场回答：
/// 契约里不写 `models`（写了 agy 不再问上游，换一家就得改客户端文件），换路由时 agy
/// 下次刷新模型就看到新的一份。openai 协议的模型表写在契约里，不走这里。
pub async fn handle_agy(
    State(state): State<ProxyState>,
    uri: axum::http::Uri,
    request: axum::extract::Request,
) -> Result<axum::response::Response, ProxyError> {
    use crate::live::project::agy as agy_project;

    let (parts, req_body) = request.into_parts();
    let method = parts.method.clone();
    let headers = parts.headers;
    let extensions = parts.extensions;
    let body_bytes = read_request_body_limited(req_body, MAX_REQUEST_BODY_BYTES).await?;
    let body: Value = if body_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body_bytes)
            .map_err(|e| ProxyError::InvalidRequest(format!("Failed to parse request body: {e}")))?
    };

    let mut body = body;
    let mut body_bytes = body_bytes;
    let mut path = uri
        .path()
        .strip_prefix(agy_project::PROXY_PREFIX)
        .unwrap_or(uri.path())
        .to_string();
    // 聚合模型：先换成成员的上游模型名（可能还带着变体的 `@effort-<档位>`），下面再处理变体。
    let stack = match resolve_agy_stack_target(&state, &mut path, &mut body) {
        Ok(stack) => stack,
        Err(rejected) => return Ok(*rejected),
    };
    let mut body_changed = stack.is_some() && !path.starts_with("/v1beta/");
    // 客户端选的模型（变体还带着 `@effort-<档位>`），用量的 `request_model` 记它，看得出选了哪档
    // （和会话导入一致）。genai 在路径里，openai 在请求体里。
    let client_model = if path.starts_with("/v1beta/") {
        crate::proxy::handler_context::extract_gemini_model_from_path(&path)
    } else {
        body.get("model")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    // 推理强度变体：去掉 `@effort-<档位>`、覆盖强度。只有改过才重写 body 字节（重试按字节重放）。
    if let Some((rewritten, level)) =
        crate::proxy::providers::agy::rewrite_effort_variant(&path, &mut body)
    {
        log::debug!("[agy] effort variant {level}: {path} -> {rewritten}");
        path = rewritten;
        body_changed = true;
    }
    if body_changed && !body.is_null() {
        body_bytes = serde_json::to_vec(&body)
            .map_err(|e| ProxyError::Internal(format!("Failed to encode request body: {e}")))?
            .into();
    }
    let path = path.as_str();
    let genai = path.starts_with("/v1beta/");
    let endpoint = endpoint_with_query(&uri, path);

    let mut ctx = RequestContext::new(
        &state,
        &body,
        &headers,
        AppType::Agy,
        "Antigravity",
        "agy",
        stack,
    )
    .await?;
    // genai 发往上游的模型（改写后的路径里，变体已去掉标记）。请求体里没有 `model`，转发器
    // 取不到出站模型，用量按它记；`request_model` 是客户端选的（聚合请求留着 `ccs-` id）。
    let genai_upstream_model =
        genai.then(|| crate::proxy::handler_context::extract_gemini_model_from_path(path));
    if !ctx.is_stack {
        if let Some(model) = client_model {
            ctx.request_model = model;
        } else if genai {
            ctx.request_model = genai_upstream_model
                .clone()
                .flatten()
                .unwrap_or_else(|| "unknown".to_string());
        }
    }
    if genai {
        // 用量记成会话日志里的那一步，会话导入见到同 ID 就跳过（openai 请求没有会话标识，
        // 成功的不记，见 `log_usage_internal`）
        ctx.usage_request_id = crate::proxy::providers::agy::session_usage_id(path, &body);
    }

    if genai && method == http::Method::GET && path == "/v1beta/models" {
        // 聚合模式下其余成员的模型接在后面。路由那家没限定模型时，先照常取上游的列表再接。
        let stack_models = agy_stack_model_list(&state);
        if let Some(mut list) = agy_project::genai_model_list(&ctx.provider.settings_config) {
            append_genai_models(&mut list, stack_models);
            return Ok(Json(list).into_response());
        }
        if !stack_models.is_empty() {
            return agy_upstream_model_list_with(
                &state,
                ctx,
                &endpoint,
                headers,
                extensions,
                stack_models,
            )
            .await;
        }
    }

    let is_stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let forwarder = ctx.create_forwarder(&state);
    let mut result = match forwarder
        .forward_with_retry(
            &AppType::Agy,
            method,
            &endpoint,
            super::forwarder::ForwardBody::from_parsed(body, body_bytes),
            headers,
            extensions,
            ctx.get_providers(),
        )
        .await
    {
        Ok(result) => result,
        Err(mut err) => {
            if let Some(provider) = err.provider.take() {
                ctx.provider = provider;
            }
            // genai 请求体没有 `model`，失败行也要记上游名，不然会落回带 `@effort-<档位>` 的
            // `request_model`，按模型统计多出一行
            ctx.outbound_model = err
                .outbound_model
                .take()
                .or_else(|| genai_upstream_model.clone().flatten());
            log_forward_error(&state, &ctx, is_stream, &err.error).await;
            return Err(err.error);
        }
    };

    let connection_guard = result.connection_guard.take();
    ctx.outbound_model = result
        .outbound_model
        .take()
        .or_else(|| genai_upstream_model.flatten());
    ctx.provider = result.provider;
    let response = result.response;

    let parser = if genai {
        &GEMINI_PARSER_CONFIG
    } else {
        &OPENAI_PARSER_CONFIG
    };
    process_response(response, &ctx, &state, parser, is_stream, connection_guard).await
}

/// Antigravity 的聚合模型（`mode::stack`）：请求带 `ccs-<key>--<模型>` 时查出成员，把路径
/// （genai）或请求体的 `model`（openai）换成上游名。解不出来按客户端的协议直接返回错误，
/// 不回落到默认路由。普通模型名不读任何状态。
fn resolve_agy_stack_target(
    state: &ProxyState,
    path: &mut String,
    body: &mut Value,
) -> Result<Option<crate::mode::stack::StackTarget>, Box<axum::response::Response>> {
    use crate::mode::stack::{self, Decoded, Resolved};
    use crate::proxy::providers::agy;

    let Some(model) = agy::request_model_id(path, body) else {
        return Ok(None);
    };
    if matches!(stack::decode(&AppType::Agy, &model), Decoded::Plain) {
        return Ok(None);
    }
    let resolved = stack::resolve(
        &state.db,
        &crate::live::engine::DeviceStore::for_device(),
        &AppType::Agy,
        &model,
    )
    .map_err(|error| Box::new(ProxyError::DatabaseError(error.to_string()).into_response()))?;
    match resolved {
        Resolved::Plain => Ok(None),
        Resolved::Hit(target) => {
            *path = agy::replace_request_model(path, body, &target.upstream_model);
            Ok(Some(*target))
        }
        Resolved::Miss(miss) => {
            let message = miss.message(&model);
            log::warn!("[agy] {message}");
            // genai 用 Google API 的错误信封，openai 用 OpenAI 的
            let body = if path.starts_with("/v1beta/") {
                json!({"error": {"code": 400, "message": message, "status": "INVALID_ARGUMENT"}})
            } else {
                stack_miss_body(&AppType::Agy, &message)
            };
            Err(Box::new(
                (StatusCode::BAD_REQUEST, Json(body)).into_response(),
            ))
        }
    }
}

/// 聚合模式下其余成员的模型，已换成 genai `models.list` 的形状。不在聚合模式时为空。
fn agy_stack_model_list(state: &ProxyState) -> Vec<Value> {
    let entries = crate::mode::stack::agy_published_now(&state.db).unwrap_or_else(|error| {
        log::warn!("[agy] 读取聚合模型失败，只返回默认供应商的: {error}");
        Vec::new()
    });
    crate::live::project::agy::genai_models_of(entries.iter())
}

fn append_genai_models(list: &mut Value, models: Vec<Value>) {
    if models.is_empty() {
        return;
    }
    if let Some(list) = list.get_mut("models").and_then(Value::as_array_mut) {
        list.extend(models);
    }
}

/// 聚合模式下向默认那家取模型列表的总时限。agy 1.5.25 总共只等 15 秒，留出余量把成员的模型
/// 返回给它。
const AGY_MODEL_LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// 路由那家没限定模型、聚合模式又有成员时：向上游取模型列表，把成员的模型接在后面。
///
/// 取法和 agy 直连时一样：先问 `/v1beta/models`，失败、为空或读不懂再问 `/v1/models`，两种
/// 返回形状都认。都取不到时只返回成员的模型：成员和这家的上游无关，不该跟着一起消失（agy
/// 拿不到列表会退回自带的 Gemini 3，#10238）。
async fn agy_upstream_model_list_with(
    state: &ProxyState,
    ctx: RequestContext,
    endpoint: &str,
    headers: axum::http::HeaderMap,
    extensions: http::Extensions,
    stack_models: Vec<Value>,
) -> Result<axum::response::Response, ProxyError> {
    let fetch = async {
        for endpoint in [endpoint, "/v1/models"] {
            let result = ctx
                .create_forwarder(state)
                .forward_with_retry(
                    &AppType::Agy,
                    http::Method::GET,
                    endpoint,
                    super::forwarder::ForwardBody::from_parsed(Value::Null, Bytes::new()),
                    headers.clone(),
                    extensions.clone(),
                    ctx.get_providers(),
                )
                .await;
            let decoded = match result {
                Ok(result) => {
                    read_decoded_body(result.response, ctx.tag, std::time::Duration::ZERO).await
                }
                Err(err) => {
                    log_forward_error(state, &ctx, false, &err.error).await;
                    Err(err.error)
                }
            };
            match decoded {
                Ok((_, _, bytes)) => {
                    if let Some(list) = genai_list_from_upstream(&bytes) {
                        return Some(list);
                    }
                    log::warn!("[agy] {endpoint} 返回的不是模型列表");
                }
                Err(error) => log::warn!("[agy] 取默认供应商的模型列表失败: {error}"),
            }
        }
        None
    };
    let mut list = tokio::time::timeout(AGY_MODEL_LIST_TIMEOUT, fetch)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| {
            log::warn!("[agy] 默认供应商的模型列表取不到，只返回聚合成员的模型");
            json!({ "models": [] })
        });
    append_genai_models(&mut list, stack_models);
    Ok(Json(list).into_response())
}

/// 上游的模型列表：Gemini 的 `models` 原样用，OpenAI 的 `data[].id` 换成 Gemini 的形状。
/// 空列表和别的形状返回 `None`。
fn genai_list_from_upstream(bytes: &[u8]) -> Option<Value> {
    let list: Value = serde_json::from_slice(bytes).ok()?;
    let non_empty = |key| list.get(key)?.as_array().filter(|items| !items.is_empty());
    if non_empty("models").is_some() {
        return Some(list);
    }
    let models: Vec<Value> = non_empty("data")?
        .iter()
        .filter_map(|entry| Some(json!({"name": format!("models/{}", entry.get("id")?.as_str()?)})))
        .collect();
    (!models.is_empty()).then(|| json!({ "models": models }))
}

fn should_use_claude_transform_streaming(
    requested_streaming: bool,
    upstream_is_sse: bool,
    api_format: &str,
) -> bool {
    requested_streaming
        || (upstream_is_sse && !matches!(api_format, "openai_chat" | "openai_responses"))
}

async fn responses_sse_stream_to_anthropic_message(
    stream: impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    hosted_web_search_name: Option<String>,
    max_web_search_uses: Option<u64>,
    body_timeout: std::time::Duration,
) -> Result<Value, ProxyError> {
    let collect = async move {
        let converted = create_anthropic_sse_stream_from_responses_with_web_search_options(
            stream,
            hosted_web_search_name,
            max_web_search_uses,
        );
        tokio::pin!(converted);

        let mut body = Vec::new();
        while let Some(chunk) = converted.next().await {
            let chunk = chunk.map_err(|error| {
                ProxyError::ForwardFailed(format!(
                    "Failed to transform upstream Responses SSE: {error}"
                ))
            })?;
            body.extend_from_slice(&chunk);
        }
        String::from_utf8(body).map_err(|error| {
            ProxyError::TransformError(format!(
                "Transformed Anthropic SSE was not valid UTF-8: {error}"
            ))
        })
    };

    let body = if body_timeout.is_zero() {
        collect.await?
    } else {
        tokio::time::timeout(body_timeout, collect)
            .await
            .map_err(|_| {
                ProxyError::Timeout(format!(
                    "响应体读取超时: {}s（上游发完响应头后 body 未到达）",
                    body_timeout.as_secs()
                ))
            })??
    };

    transform_codex_anthropic::anthropic_sse_to_message_value(&body)
}

/// 把 OpenAI Responses SSE 流聚合成一个完整的 Responses JSON 对象，供下游转成 Anthropic
/// 非流响应。用于上游把 `stream:false` 强制升级为 SSE 的场景。
///
/// 复用 `proxy::sse` 的 `SseBlocks`/`strip_sse_field`：`SseBlocks` 支持
/// `\n\n`、`\r\n\r\n`、`\n\r\n` 和 `\r\n\n` 四种分隔符；
/// `strip_sse_field` 兼容带/不带空格的字段写法。
pub(crate) fn responses_sse_to_response_value(body: &str) -> Result<Value, ProxyError> {
    let mut sse_blocks = SseBlocks::new(body.trim_start_matches('\u{feff}'));
    let mut completed_response: Option<Value> = None;
    let mut output_items = Vec::new();

    // strict=false 用于残余尾块：截断的半截 JSON 忽略而非报错，避免破坏
    // 已聚合好的完整响应（codex_oauth 聚合路径也复用本函数）
    let mut process_block = |block: &str, strict: bool| -> Result<(), ProxyError> {
        // 残余尾块（strict=false）在已拿到 completed 后整体跳过——codex_oauth 聚合
        // 路径也复用本函数，已完成后再执行残余里的完整 response.failed/杂事件会把
        // 成功响应翻成 422（C8）。
        if !strict && completed_response.is_some() {
            return Ok(());
        }
        let mut event_name = "";
        let mut data_lines: Vec<&str> = Vec::new();

        for line in block.lines() {
            let line = line.trim_start();
            if let Some(evt) = strip_sse_field(line, "event") {
                event_name = evt.trim();
            } else if let Some(d) = strip_sse_field(line, "data") {
                data_lines.push(d);
            }
        }

        if data_lines.is_empty() {
            return Ok(());
        }

        let data_str = data_lines.join("\n");
        if data_str.trim() == "[DONE]" {
            return Ok(());
        }

        let data: Value = match serde_json::from_str(&data_str) {
            Ok(v) => v,
            Err(_) if !strict => return Ok(()),
            Err(e) => {
                return Err(ProxyError::TransformError(format!(
                    "Failed to parse upstream SSE event: {e}"
                )))
            }
        };

        // Compatible gateways may identify events only through the JSON payload.
        let event_name = if event_name.is_empty() {
            data.get("type").and_then(Value::as_str).unwrap_or("")
        } else {
            event_name
        };

        match event_name {
            "response.output_item.done" => {
                if let Some(item) = data.get("item") {
                    output_items.push(item.clone());
                }
            }
            "response.completed" | "response.incomplete" => {
                completed_response = Some(data.get("response").cloned().unwrap_or(data));
            }
            "response.failed" => {
                let message = data
                    .pointer("/response/error/message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("response.failed event received");
                return Err(ProxyError::TransformError(message.to_string()));
            }
            _ => {}
        }
        Ok(())
    };

    for block in sse_blocks.by_ref() {
        process_block(block, true)?;
    }
    // 最后一个事件后可能没有空行分隔（错标 SSE 兜底/非规范上游常见）：
    // 残余 buffer 当最后一块处理，否则尾部的 response.completed 会被丢掉。
    // 已完成时的跳过判定在闭包内（C8）。
    process_block(sse_blocks.remainder(), false)?;

    let mut response = completed_response.ok_or_else(|| {
        ProxyError::TransformError(
            "No response.completed or response.incomplete event in upstream SSE".to_string(),
        )
    })?;

    if !output_items.is_empty() {
        if let Some(obj) = response.as_object_mut() {
            obj.insert("output".to_string(), Value::Array(output_items));
        } else {
            return Err(ProxyError::TransformError(
                "Terminal Responses SSE payload is not an object".to_string(),
            ));
        }
    }

    Ok(response)
}

/// 判断响应体是否"看起来像" SSE 文本（#2234 兜底嗅探）。
///
/// 仅在 JSON 解析已失败后调用：合法 JSON 不可能以这些前缀开头，误判面为零。
/// 覆盖 SSE 规范的全部四种字段行；包含 ":" 是因为 OpenRouter 等会在流前发
/// `: PROCESSING` 注释行。
pub(crate) fn body_looks_like_sse(body: &str) -> bool {
    let trimmed = body.trim_start_matches('\u{feff}').trim_start();
    ["data:", "event:", "id:", "retry:", ":"]
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
}

/// 构造带现场诊断的上游解析错误：只附结构化分类与元数据，
/// 避免响应正文经错误链间接进入持久化日志。
fn upstream_body_parse_error(
    prefix: &str,
    err: &serde_json::Error,
    headers: &axum::http::HeaderMap,
    body: &str,
) -> ProxyError {
    ProxyError::TransformError(format!(
        "{prefix}: {err} {}",
        body_diagnostics_suffix(headers, body)
    ))
}

/// SSE 聚合兜底失败时，给聚合器内部错误附加同款现场诊断，
/// 使命中 #2234 嗅探臂的客户端也拿到根因线索，
/// 而非仅 "No chat completion choices in upstream SSE" 这类无 header/body 的裸消息。
fn aggregate_fallback_error(
    err: ProxyError,
    headers: &axum::http::HeaderMap,
    body: &str,
) -> ProxyError {
    let base = match &err {
        ProxyError::TransformError(m) => m.clone(),
        other => other.to_string(),
    };
    ProxyError::TransformError(format!("{base} {}", body_diagnostics_suffix(headers, body)))
}

/// 将正文归入有限类别，保留 HTML/SSE/乱码等关键线索而不记录正文。
fn classify_body_for_diagnostics(body: &str) -> &'static str {
    let trimmed = body.trim_start_matches('\u{feff}').trim_start();
    if trimmed.is_empty() {
        return "empty";
    }
    if body_looks_like_sse(trimmed) {
        return "sse";
    }

    // 分类只检查前 4 KiB，避免为了诊断再次线性扫描异常返回的超大正文。
    let sample = trimmed.chars().take(4096).collect::<String>();
    let prefix = sample
        .chars()
        .take(256)
        .collect::<String>()
        .to_ascii_lowercase();
    if ["<!doctype html", "<html", "<head", "<body"]
        .iter()
        .any(|marker| prefix.starts_with(marker))
    {
        return "html";
    }
    if sample.contains('\u{fffd}')
        || sample
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return "binary-or-encoded";
    }
    if prefix.starts_with('{') || prefix.starts_with('[') {
        return "json-like";
    }
    "text"
}

/// 现场诊断后缀：content-type、content-encoding、body 长度与安全分类，不含正文。
fn body_diagnostics_suffix(headers: &axum::http::HeaderMap, body: &str) -> String {
    let header_str = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("<none>")
    };
    format!(
        "(content-type: {}; content-encoding: {}; body-bytes: {}; body-kind: {}; content omitted)",
        header_str("content-type"),
        header_str("content-encoding"),
        body.len(),
        classify_body_for_diagnostics(body),
    )
}

/// 从 SSE chunk 的 error 字段提取可报告的错误消息。占位形状（空对象、空消息、
/// false、空字符串等，常见于 OpenAI 兼容网关每 chunk 附带的 error 字段）返回
/// None——不应据此判定整条流失败（否则会把成功流误杀成 422，C12/C2234 目标人群）。
fn error_event_message(error: &Value) -> Option<String> {
    if let Some(msg) = error.get("message").and_then(|m| m.as_str()) {
        return (!msg.is_empty()).then(|| msg.to_string());
    }
    if let Some(s) = error.as_str() {
        return (!s.is_empty()).then(|| s.to_string());
    }
    None
}

/// 解析单个 SSE 块的 event 名与 data 负载（多行 data 按规范以 \n 连接）。
/// 行首允许前导空白后再匹配字段名——与 body_looks_like_sse 的 trim 宽容度对齐，
/// 否则缩进的 `  data:` 行被嗅探接受却在此静默丢失（C4）。返回 None 表示无 data 行。
fn sse_block_parts(block: &str) -> Option<(String, String)> {
    let mut event_name = String::new();
    let mut data_lines: Vec<&str> = Vec::new();
    for line in block.lines() {
        let line = line.trim_start();
        if let Some(evt) = strip_sse_field(line, "event") {
            event_name = evt.trim().to_string();
        } else if let Some(d) = strip_sse_field(line, "data") {
            data_lines.push(d);
        }
    }
    (!data_lines.is_empty()).then(|| (event_name, data_lines.join("\n")))
}

/// 把 Chat Completions 流式 SSE 聚合为单个 chat.completion JSON（#2234 兜底）。
///
/// 专供非流式分支使用：上游对 stream:false 返回了 SSE 体但 Content-Type 没标
/// text/event-stream，header 检查（is_sse）失效。聚合后喂给既有非流转换器
/// （Claude 侧 openai_to_anthropic、Codex 侧 chat_completion_to_response_with_context），
/// 客户端拿到的仍是合法 JSON，非流语义不变。
/// 增量合并语义与 providers/streaming.rs 对齐：tool_calls 按 delta.index 定位，
/// id/name 出现即覆盖、arguments 字符串拼接；reasoning 各形态（reasoning_content /
/// reasoning / reasoning_details）经 codex_chat_common 公共提取器并入同一累加器；
/// finish_reason 首个非 null 即锁定（kimi-k2.6 会在 tool_use 后再发带
/// finish_reason 的尾块，见 streaming.rs）。
pub(crate) fn chat_sse_to_response_value(body: &str) -> Result<Value, ProxyError> {
    // 剥 BOM：嗅探器接受 BOM 开头，但 strip_sse_field 按行首精确匹配，
    // 不剥会让首个 data 行静默丢失
    let mut sse_blocks = SseBlocks::new(body.trim_start_matches('\u{feff}'));

    let mut id = Value::Null;
    let mut created = Value::Null;
    let mut model = Value::Null;
    let mut content = String::new();
    let mut reasoning_content = String::new();
    // tool_calls 以 BTreeMap 按 index 聚合：上游可控的 index（u64）不会 densify
    // 数组——旧的 `while len() <= index { push }` 写法遇到 index=4e9 会 OOM 整个
    // 进程（C1）。BTreeMap 既免去无界分配，又天然保持 index 有序输出。
    let mut tool_calls: std::collections::BTreeMap<usize, Value> =
        std::collections::BTreeMap::new();
    let mut finish_reason = Value::Null;
    let mut usage = Value::Null;
    let mut saw_choice = false;
    let mut saw_done = false;

    // strict=false 用于残余尾块：截断的半截 JSON 忽略而非报错，与
    // responses_sse_to_response_value 的残余处理对称（C2），否则一个被掐断的
    // 尾块会把已聚合完整的响应误杀成 422。
    let mut process_event =
        |event_name: &str, data_str: &str, strict: bool| -> Result<(), ProxyError> {
            let trimmed = data_str.trim();
            if trimmed == "[DONE]" {
                saw_done = true;
                return Ok(());
            }
            if trimmed.is_empty() {
                return Ok(());
            }
            let chunk: Value = match serde_json::from_str(data_str) {
                Ok(v) => v,
                Err(_) if !strict => return Ok(()),
                Err(e) => {
                    return Err(ProxyError::TransformError(format!(
                        "Failed to parse upstream SSE chunk: {e}"
                    )))
                }
            };

            // `event: error` 事件：错误由事件名标记，data 体未必有 error 键（直接是
            // 错误对象）。即便此前已聚合完整 choice 也要据此判失败，否则会把网关的
            // 配额/限流错误伪装成成功（C18）。
            if event_name.eq_ignore_ascii_case("error") {
                let message = chunk
                    .get("error")
                    .and_then(error_event_message)
                    .or_else(|| error_event_message(&chunk))
                    .unwrap_or_else(|| "upstream error event in SSE stream".to_string());
                return Err(ProxyError::TransformError(message));
            }
            // 网关把错误作为普通 data chunk 下发（{"error":{...}}）：仅在 error 含
            // 可报告消息时判失败。空对象 / 空消息 / null / false 等占位形状（部分
            // OpenAI 兼容网关每 chunk 都带）不能据此误杀成功流（C12）。
            if let Some(message) = chunk
                .get("error")
                .filter(|e| !e.is_null())
                .and_then(error_event_message)
            {
                return Err(ProxyError::TransformError(message));
            }

            // 首个"有意义"的值锁定 envelope。Azure 的 content-filter 前置块带
            // ""/0 占位（streaming.rs 有同款空串守卫），不能让占位值冻结字段
            for (slot, key) in [
                (&mut id, "id"),
                (&mut created, "created"),
                (&mut model, "model"),
            ] {
                if slot.is_null() {
                    if let Some(v) = chunk.get(key).filter(|v| envelope_value_meaningful(v)) {
                        *slot = v.clone();
                    }
                }
            }
            // OpenAI 语义：usage 只在最终 chunk 非 null
            if let Some(u) = chunk.get("usage").filter(|u| !u.is_null()) {
                usage = u.clone();
            }

            // 代理上下文只存在单选择（n=1），仅聚合 index==0 的 choice
            let Some(choice) = chunk
                .get("choices")
                .and_then(|c| c.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .find(|ch| ch.get("index").and_then(|i| i.as_u64()).unwrap_or(0) == 0)
                })
            else {
                return Ok(());
            };

            // "见过响应"的证据必须是 choice payload：metadata/usage-only chunk +
            // [DONE] 的流（全程无 choice）若也算数，会绕过下方两道守卫、
            // 包装出空内容假成功
            saw_choice = true;

            // finish_reason 首个非 null 即锁定（对齐 streaming.rs 的 first-wins：
            // 多 finish_reason 上游的尾块 "stop" 不能覆盖先到的 "tool_calls"）
            if finish_reason.is_null() {
                if let Some(fr) = choice.get("finish_reason").filter(|v| !v.is_null()) {
                    finish_reason = fr.clone();
                }
            }
            // payload 选择：正常增量走 delta；但假流式中转会把完整 chat.completion
            // 包成单事件（message 而非 delta），有的还附带空 delta:{}。delta 为空对象
            // 且存在 message 时改用 message 快照（覆盖此前累计的增量，防混合形态双计），
            // 否则内容被静默丢弃、完成性守卫又被其 finish_reason 击穿 → 空内容假成功（C3）。
            let delta_nonempty = choice
                .get("delta")
                .and_then(|d| d.as_object())
                .is_some_and(|o| !o.is_empty());
            let (payload, is_full_message) = if delta_nonempty {
                (choice.get("delta").unwrap(), false)
            } else if let Some(message) = choice.get("message") {
                (message, true)
            } else if let Some(delta) = choice.get("delta") {
                // 空 delta 且无 message：正常的纯 finish_reason 收尾块
                (delta, false)
            } else {
                return Ok(());
            };
            if is_full_message {
                content.clear();
                reasoning_content.clear();
                tool_calls.clear();
            }
            match payload.get("content") {
                Some(Value::String(text)) => content.push_str(text),
                Some(Value::Array(parts)) => {
                    for part in parts {
                        if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                            content.push_str(text);
                        } else if let Some(refusal) = part.get("refusal").and_then(|r| r.as_str()) {
                            content.push_str(refusal);
                        }
                    }
                }
                _ => {}
            }
            // refusal：OpenAI 官方拒绝形态（delta.refusal / message.refusal 字符串）。
            // 两个下游转换器都把 refusal 当可见内容，漏读会让拒绝响应变空消息假成功（C15）。
            if let Some(refusal) = payload.get("refusal").and_then(|r| r.as_str()) {
                content.push_str(refusal);
            }
            // reasoning 字段穷举提取直接复用 codex_chat_common（reasoning_content >
            // reasoning 字符串/对象 > reasoning_text > reasoning_details），避免第三份手写实现漏档：
            // MiMo/OpenRouter 等只发 reasoning_details 的 provider 否则会丢思考内容
            if let Some(text) = extract_reasoning_field_text(payload) {
                reasoning_content.push_str(&text);
            }
            if let Some(deltas) = payload.get("tool_calls").and_then(|t| t.as_array()) {
                for (pos, tc) in deltas.iter().enumerate() {
                    merge_tool_call_delta(&mut tool_calls, tc, pos);
                }
            } else if let Some(fc) = payload.get("function_call").filter(|v| !v.is_null()) {
                // legacy function_call（2023 弃用但仍有中转回传）→ 当单个 tool_call。
                // 两个下游转换器都支持 function_call，漏读会让 finish_reason
                // "function_call"→stop_reason "tool_use" 却零工具块、卡死 agent 循环（C17）。
                let synthetic = json!({
                    "index": 0,
                    "id": fc.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                    "type": "function",
                    "function": fc,
                });
                merge_tool_call_delta(&mut tool_calls, &synthetic, 0);
            }
            Ok(())
        };

    for block in sse_blocks.by_ref() {
        if let Some((event, data)) = sse_block_parts(block) {
            process_event(&event, &data, true)?;
        }
    }
    // 最后一个事件后可能没有空行分隔（半截流/非规范上游）：残余 buffer 当最后一块
    // 处理，strict=false 容忍被掐断的尾块（C2）。
    if let Some((event, data)) = sse_block_parts(sse_blocks.remainder()) {
        process_event(&event, &data, false)?;
    }

    if !saw_choice {
        return Err(ProxyError::TransformError(
            "No chat completion choices in upstream SSE".to_string(),
        ));
    }
    // 完成性守卫：close-delimited 响应的中途截断在字节层不可检测，缺少
    // finish_reason 与 [DONE] 两个完成证据时按截断处理，避免把半截内容
    // 包装成"看起来成功"的响应静默返回（比 422 更难诊断的失败形态）。
    if finish_reason.is_null() && !saw_done {
        return Err(ProxyError::TransformError(
            "Upstream SSE stream appears truncated (no finish_reason or [DONE] marker)".to_string(),
        ));
    }

    // tool_calls 终结化：全空壳（index 空洞或未收到任何字段）直接丢弃（避免幽灵
    // tool_use）；缺 id/name 的按原始 index 回填合成值（对齐 streaming.rs 的
    // tool_call_{idx}/unknown_tool）——空 id 会破坏 Claude 的 tool_use_id ↔
    // tool_result 回程
    let tool_calls: Vec<Value> = tool_calls
        .into_iter()
        .filter(|(_, tc)| {
            tc["id"].as_str().is_some_and(|s| !s.is_empty())
                || tc["function"]["name"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
                || tc["function"]["arguments"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
        })
        .map(|(index, mut tc)| {
            if tc["id"].as_str().is_none_or(str::is_empty) {
                tc["id"] = json!(format!("tool_call_{index}"));
            }
            if tc["function"]["name"].as_str().is_none_or(str::is_empty) {
                tc["function"]["name"] = json!("unknown_tool");
            }
            tc
        })
        .collect();

    let mut message = serde_json::Map::new();
    message.insert("role".to_string(), json!("assistant"));
    message.insert("content".to_string(), json!(content));
    if !reasoning_content.is_empty() {
        message.insert("reasoning_content".to_string(), json!(reasoning_content));
    }
    if !tool_calls.is_empty() {
        message.insert("tool_calls".to_string(), Value::Array(tool_calls));
    }

    // 上游未回传有效 id 时合成 UUID：留 null/"" 会让下游 dedup_request_id 退化为
    // 常量 "session:" 全局碰撞，INSERT OR REPLACE 静默覆盖前序 usage 行、少计成本（C9）。
    let id = if envelope_value_meaningful(&id) {
        id
    } else {
        json!(uuid::Uuid::new_v4().to_string())
    };

    let mut response = json!({
        "id": id,
        "object": "chat.completion",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": finish_reason,
        }],
    });
    if !usage.is_null() {
        response["usage"] = usage;
    }
    Ok(response)
}

/// envelope 字段是否"有意义"：过滤 null、空串与数值 0（含浮点 0.0——Azure
/// content-filter 前置块的占位值），避免占位值抢先冻结 id/model/created。
fn envelope_value_meaningful(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    }
}

/// 合并单条 tool_calls 增量到按 index 聚合的 BTreeMap：OpenAI 流式把 id/name 放
/// 首个增量、arguments 分片下发，按 delta.index 定位目标；缺 index 时退到所在数组
/// 中的位置（message 形态的完整 tool_calls 常不带 index，按 0 会互相覆盖）。
fn merge_tool_call_delta(
    tool_calls: &mut std::collections::BTreeMap<usize, Value>,
    delta: &Value,
    fallback_index: usize,
) {
    let index = delta
        .get("index")
        .and_then(|i| i.as_u64())
        .map(|i| i as usize)
        .unwrap_or(fallback_index);
    let target = tool_calls.entry(index).or_insert_with(|| {
        json!({
            "id": "",
            "type": "function",
            "function": {"name": "", "arguments": ""}
        })
    });
    if let Some(v) = delta
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        target["id"] = json!(v);
    }
    if let Some(func) = delta.get("function") {
        if let Some(name) = func
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            target["function"]["name"] = json!(name);
        }
        // arguments：string 直接拼接；object/array 序列化后拼接——非流 message
        // 快照常把 arguments 作对象回传（OpenAI 兼容偏差），只认 string 会丢参数
        // 致工具空输入执行（C16）
        match func.get("arguments") {
            Some(Value::String(args)) => {
                if let Some(existing) = target["function"]["arguments"].as_str() {
                    target["function"]["arguments"] = json!(format!("{existing}{args}"));
                }
            }
            Some(v @ (Value::Object(_) | Value::Array(_))) => {
                let serialized = serde_json::to_string(v).unwrap_or_default();
                if let Some(existing) = target["function"]["arguments"].as_str() {
                    target["function"]["arguments"] = json!(format!("{existing}{serialized}"));
                }
            }
            _ => {}
        }
    }
}

// ============================================================================
// 使用量记录（保留用于 Claude 转换逻辑）
// ============================================================================

async fn log_forward_error(
    state: &ProxyState,
    ctx: &RequestContext,
    is_streaming: bool,
    error: &ProxyError,
) {
    use super::usage::logger::UsageLogger;

    let status_code = map_proxy_error_to_status(error);
    let error_message = get_error_message(error);
    let request_id = uuid::Uuid::new_v4().to_string();

    // #7818：错误行的写入同样要拿 Database 的阻塞锁并做磁盘 IO，
    // 移到阻塞线程池执行，避免卡住 tokio worker。
    let db = state.db.clone();
    let provider_id = ctx.provider.id.clone();
    let app_type = ctx.app_type_str.to_string();
    let request_model = ctx.request_model.clone();
    let reasoning_effort = ctx.reasoning_effort.clone();
    // 记实际发往上游的模型名（与成功行同口径），映射前就失败的回落到请求名。
    let model = ctx
        .outbound_model
        .clone()
        .unwrap_or_else(|| request_model.clone());
    let session_id = ctx.session_id.clone();
    let latency_ms = ctx.latency_ms();
    let write = tokio::task::spawn_blocking(move || {
        UsageLogger::new(&db)
            .with_reasoning_effort(reasoning_effort.as_deref())
            .log_error_with_context(
                request_id,
                provider_id,
                app_type,
                model,
                request_model,
                status_code,
                error_message,
                latency_ms,
                is_streaming,
                Some(session_id),
                None,
            )
    });
    if let Err(e) = write.await.unwrap_or_else(|e| {
        Err(crate::error::AppError::Database(format!(
            "usage 记录任务失败: {e}"
        )))
    }) {
        log::warn!("记录失败请求日志失败: {e}");
    }
}

/// 记录请求使用量
///
/// `outbound_model` 是「按请求计价」模式的锚点：实际发往上游的模型
/// （路由接管映射后的真值，无映射时等于 request_model）。
#[allow(clippy::too_many_arguments)]
async fn log_usage(
    state: &ProxyState,
    provider_id: &str,
    rates: crate::provider::BillingRates,
    fast: bool,
    app_type: &str,
    model: &str,
    request_model: &str,
    outbound_model: &str,
    reasoning_effort: Option<&str>,
    usage: TokenUsage,
    latency_ms: u64,
    first_token_ms: Option<u64>,
    is_streaming: bool,
    status_code: u16,
    session_id: Option<String>,
) {
    use super::usage::logger::UsageLogger;

    if !usage_logging_enabled(state) {
        return;
    }

    let dedup_scope = super::usage::parser::dedup_scope_for_app(app_type, provider_id);
    let request_id = usage.dedup_request_id(dedup_scope);

    // #7818：使用量写入要拿 Database 的单把 std::sync::Mutex<Connection> 并做
    // 磁盘 IO，同步执行会卡住 tokio worker，移到阻塞线程池执行。计费模式
    // 读取走同一把锁，一并移入。
    let db = state.db.clone();
    let provider_id = provider_id.to_string();
    let app_type = app_type.to_string();
    let model = model.to_string();
    let request_model = request_model.to_string();
    let outbound_model = outbound_model.to_string();
    let reasoning_effort = reasoning_effort.map(str::to_owned);
    let write = tokio::task::spawn_blocking(move || {
        let logger = UsageLogger::new(&db)
            .with_reasoning_effort(reasoning_effort.as_deref())
            .with_fast(fast);
        let pricing_model_source = logger.resolve_pricing_model_source(&app_type);
        let pricing_model = if pricing_model_source == PRICING_SOURCE_REQUEST {
            outbound_model
        } else {
            model.clone()
        };
        logger.log_with_calculation(
            request_id,
            provider_id,
            rates,
            app_type,
            model,
            request_model,
            pricing_model,
            usage,
            latency_ms,
            first_token_ms,
            status_code,
            session_id,
            None, // provider_type
            is_streaming,
        )
    });
    if let Err(e) = write.await.unwrap_or_else(|e| {
        Err(crate::error::AppError::Database(format!(
            "usage 记录任务失败: {e}"
        )))
    }) {
        log::warn!("[USG-001] 记录使用量失败: {e}");
    }
}

#[cfg(test)]
#[path = "handlers/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "handlers/copilot_native_responses_tests.rs"]
mod copilot_native_responses_tests;

#[cfg(test)]
#[path = "handlers/copilot_grok_responses_tests.rs"]
mod copilot_grok_responses_tests;

#[cfg(test)]
#[path = "handlers/agy_model_list_tests.rs"]
mod agy_model_list_tests;

#[cfg(test)]
#[path = "handlers/stack_tests.rs"]
mod stack_tests;
