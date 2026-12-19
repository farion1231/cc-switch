//! 供应商级「上游流式模式」（#10139、#8884）。
//!
//! 有的上游只接受流式（#8884），有的流式坏掉、只有非流式能用（#10139）。用户在卡片上
//! 选定后，转发层只改发给上游的那一项（`stream` 字段，Gemini 原生是端点），拿到成功
//! 响应后再还原成客户端原本要的形态：
//!
//! - 客户端要流式、上游给了完整 JSON：按上游协议把 JSON 拆成一串标准 SSE 事件；
//! - 客户端要非流式、上游给了 SSE：聚合成上游协议的完整 JSON。
//!
//! 还原发生在转发层、在协议转换之前，所以下游各条转换链看到的仍是「上游照客户端的
//! 意思返回」，一处都不用改。只在用户显式选了模式时生效；缺省（跟随客户端）不碰请求
//! 也不碰响应。还原以上游实际返回的形态为准，不以所选模式为准：上游无视 `stream`
//! 时照样能接上。

use std::collections::BTreeMap;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Map, Value};

use super::content_encoding::{decompress_body_with_limit, get_content_encoding};
use super::error::ProxyError;
use super::hyper_client::{ProxyResponse, MAX_RESPONSE_BODY_BYTES};
use super::sse::{strip_sse_field, SseBlocks};
use crate::app_config::AppType;
use crate::provider::Provider;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpstreamStreamMode {
    /// 一律流式（只接受流式的上游，#8884）。
    Stream,
    /// 一律非流式（流式坏掉的上游，#10139）。
    NonStream,
}

impl UpstreamStreamMode {
    /// 这张卡选的模式；没选或选了不认识的值返回 `None`（跟随客户端）。
    ///
    /// 官方登录类上游（ChatGPT、xAI、GitHub Copilot）的流式由我们自己的适配层管，
    /// 那里的约束是固定的，用户的选择不生效。
    pub(crate) fn for_provider(provider: &Provider) -> Option<Self> {
        if provider.is_codex_oauth()
            || provider.is_xai_oauth()
            || provider.is_github_copilot()
            || super::providers::is_codex_official_provider(provider)
        {
            return None;
        }
        match provider.meta.as_ref()?.upstream_stream_mode.as_deref()? {
            "stream" => Some(Self::Stream),
            "nonStream" => Some(Self::NonStream),
            _ => None,
        }
    }

    pub(crate) fn upstream_streaming(self) -> bool {
        matches!(self, Self::Stream)
    }
}

/// 发给上游的协议，决定怎么生成 / 聚合 SSE。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpstreamWire {
    AnthropicMessages,
    OpenAiChat,
    OpenAiResponses,
    GeminiNative,
}

impl UpstreamWire {
    /// Antigravity 的网关使用 Gemini 原生或 OpenAI Chat，转发前已去掉 /agy 前缀。
    pub(crate) fn from_agy_path(path: &str) -> Option<Self> {
        match path {
            "/v1/chat/completions" => Some(Self::OpenAiChat),
            _ if path.starts_with("/v1beta/models/") && is_gemini_generate_path(path) => {
                Some(Self::GeminiNative)
            }
            _ => None,
        }
    }

    pub(crate) fn from_claude_api_format(api_format: &str) -> Option<Self> {
        match api_format {
            "anthropic" => Some(Self::AnthropicMessages),
            "openai_chat" => Some(Self::OpenAiChat),
            "openai_responses" => Some(Self::OpenAiResponses),
            "gemini_native" => Some(Self::GeminiNative),
            _ => None,
        }
    }
}

fn split_path(endpoint: &str) -> (&str, Option<&str>) {
    match endpoint.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (endpoint, None),
    }
}

fn is_gemini_generate_path(path: &str) -> bool {
    path.ends_with(":generateContent") || path.ends_with(":streamGenerateContent")
}

/// 只有对话请求才改：模型列表、计 token、Codex 压缩等端点没有流式之分，碰了会坏。
pub(crate) fn is_conversation_endpoint(app_type: &AppType, endpoint: &str) -> bool {
    let (path, _) = split_path(endpoint);
    match app_type {
        AppType::Claude | AppType::ClaudeDesktop => path == "/v1/messages",
        AppType::Codex | AppType::GrokBuild => matches!(
            path,
            "/responses" | "/v1/responses" | "/chat/completions" | "/v1/chat/completions"
        ),
        AppType::Gemini => is_gemini_generate_path(path),
        AppType::Agy => UpstreamWire::from_agy_path(path).is_some(),
        _ => false,
    }
}

fn gemini_endpoint_is_streaming(endpoint: &str) -> bool {
    let (path, query) = split_path(endpoint);
    path.ends_with(":streamGenerateContent")
        || query.is_some_and(|query| query.split('&').any(|pair| pair == "alt=sse"))
}

/// 客户端自己要不要流式：看 `stream` 字段，Gemini 原生看端点。
/// 不看 `Accept` 头：handler 也不看，按它还原出的形态才对得上。
pub(crate) fn client_wants_streaming(endpoint: &str, body: &Value) -> bool {
    body.get("stream").and_then(Value::as_bool).unwrap_or(false)
        || gemini_endpoint_is_streaming(endpoint)
}

/// 按模式改写发给上游的请求，返回改写后的端点（只有 Gemini 原生的端点会变）。
///
/// 在协议转换之前调用：各转换器都照抄 `stream`，Claude 侧的 Gemini 原生端点也按它选，
/// 所以改这一处就够了。
pub(crate) fn rewrite_request(
    mode: UpstreamStreamMode,
    endpoint: &str,
    body: &mut Value,
) -> String {
    let streaming = mode.upstream_streaming();
    if is_gemini_generate_path(split_path(endpoint).0) {
        return rewrite_gemini_endpoint(endpoint, streaming);
    }
    if let Some(object) = body.as_object_mut() {
        object.insert("stream".to_string(), Value::Bool(streaming));
        if !streaming {
            // OpenAI 只许流式请求带 stream_options，非流式带着会 400。
            object.remove("stream_options");
        }
    }
    endpoint.to_string()
}

fn rewrite_gemini_endpoint(endpoint: &str, streaming: bool) -> String {
    let (path, query) = split_path(endpoint);
    let path = if streaming {
        match path.strip_suffix(":generateContent") {
            Some(prefix) => format!("{prefix}:streamGenerateContent"),
            None => path.to_string(),
        }
    } else {
        match path.strip_suffix(":streamGenerateContent") {
            Some(prefix) => format!("{prefix}:generateContent"),
            None => path.to_string(),
        }
    };
    let mut pairs: Vec<&str> = query
        .unwrap_or("")
        .split('&')
        .filter(|pair| !pair.is_empty() && *pair != "alt=sse")
        .collect();
    if streaming {
        pairs.push("alt=sse");
    }
    if pairs.is_empty() {
        path
    } else {
        format!("{path}?{}", pairs.join("&"))
    }
}

// ============================================================================
// 响应还原
// ============================================================================

/// 把上游的成功响应还原成客户端要的形态，见模块说明。
///
/// 读不了、解不开、认不出的响应原样交回（已缓冲的照缓冲交回），让下游按原来的
/// 逻辑报错；只有「明确是 SSE 却聚合失败」会返回错误，留在重试循环里换下一家。
pub(crate) async fn restore_client_shape(
    response: ProxyResponse,
    client_streaming: bool,
    wire: UpstreamWire,
    read_timeout: Option<Duration>,
) -> Result<ProxyResponse, ProxyError> {
    let upstream_sse = response.is_sse();
    if client_streaming && upstream_sse {
        return Ok(response);
    }

    let (response, hook) = response.take_success_terminal_hook();
    let status = response.status();
    let headers = response.headers().clone();
    let read = response.bytes_with_limit(MAX_RESPONSE_BODY_BYTES);
    let raw = match read_timeout.filter(|timeout| !timeout.is_zero()) {
        Some(timeout) => tokio::time::timeout(timeout, read).await.map_err(|_| {
            ProxyError::Timeout(format!(
                "upstream response not complete within {}s",
                timeout.as_secs()
            ))
        })??,
        None => read.await?,
    };

    let reattach = |response: ProxyResponse| match hook {
        Some(hook) => response.with_success_terminal_hook(hook),
        None => response,
    };
    let unchanged = |raw: Bytes| ProxyResponse::buffered(status, headers.clone(), raw);

    let decoded = match get_content_encoding(&headers) {
        Some(encoding) => {
            match decompress_body_with_limit(&encoding, &raw, MAX_RESPONSE_BODY_BYTES) {
                Ok(Some(decoded)) => decoded,
                _ => return Ok(reattach(unchanged(raw))),
            }
        }
        None => raw.to_vec(),
    };
    let Ok(text) = String::from_utf8(decoded) else {
        return Ok(reattach(unchanged(raw)));
    };
    let looks_sse = upstream_sse || super::handlers::body_looks_like_sse(&text);

    let restored = if client_streaming {
        if looks_sse {
            // 网关回了 SSE 却没标头：补上头，下游按流式处理。
            Some(text)
        } else {
            serde_json::from_str::<Value>(&text)
                .ok()
                .map(|value| json_to_sse(wire, &value))
        }
    } else if looks_sse {
        let value = sse_to_json(wire, &text)?;
        Some(serde_json::to_string(&value).map_err(|error| {
            ProxyError::Internal(format!("Failed to serialize aggregated response: {error}"))
        })?)
    } else {
        None
    };

    let Some(body) = restored else {
        return Ok(reattach(unchanged(raw)));
    };
    let content_type = if client_streaming {
        "text/event-stream"
    } else {
        "application/json"
    };
    Ok(reattach(ProxyResponse::buffered(
        status,
        rewritten_headers(&headers, content_type),
        Bytes::from(body),
    )))
}

fn rewritten_headers(headers: &http::HeaderMap, content_type: &'static str) -> http::HeaderMap {
    let mut headers = headers.clone();
    headers.remove(http::header::CONTENT_LENGTH);
    headers.remove(http::header::CONTENT_ENCODING);
    headers.remove(http::header::TRANSFER_ENCODING);
    headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static(content_type),
    );
    headers
}

fn json_to_sse(wire: UpstreamWire, value: &Value) -> String {
    match wire {
        UpstreamWire::AnthropicMessages => anthropic_message_to_sse(value),
        UpstreamWire::OpenAiChat => chat_completion_to_sse(value),
        UpstreamWire::OpenAiResponses => responses_to_sse(value),
        UpstreamWire::GeminiNative => gemini_response_to_sse(value),
    }
}

fn sse_to_json(wire: UpstreamWire, text: &str) -> Result<Value, ProxyError> {
    match wire {
        UpstreamWire::AnthropicMessages => anthropic_sse_to_message(text),
        UpstreamWire::OpenAiChat => super::handlers::chat_sse_to_response_value(text),
        UpstreamWire::OpenAiResponses => super::handlers::responses_sse_to_response_value(text),
        UpstreamWire::GeminiNative => gemini_sse_to_response(text),
    }
}

fn named_event(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn data_event(data: &Value) -> String {
    format!("data: {data}\n\n")
}

// ----------------------------------------------------------------------------
// Anthropic Messages
// ----------------------------------------------------------------------------

/// 完整 Message → 官方事件序列：message_start、每个内容块的 start / delta / stop、
/// message_delta（stop_reason + 最终用量）、message_stop。
fn anthropic_message_to_sse(message: &Value) -> String {
    if message.get("type").and_then(Value::as_str) == Some("error") {
        return named_event("error", message);
    }

    let mut out = String::new();
    let usage = message.get("usage").cloned().unwrap_or_else(|| json!({}));
    let mut start_usage = usage.clone();
    if let Some(object) = start_usage.as_object_mut() {
        // 官方流里首帧的 output_tokens 不是最终值；最终值放在 message_delta。
        object.insert("output_tokens".to_string(), json!(0));
    }
    let mut start = message.clone();
    if let Some(object) = start.as_object_mut() {
        object.insert("content".to_string(), json!([]));
        object.insert("stop_reason".to_string(), Value::Null);
        object.insert("stop_sequence".to_string(), Value::Null);
        object.insert("usage".to_string(), start_usage);
    }
    out.push_str(&named_event(
        "message_start",
        &json!({"type": "message_start", "message": start}),
    ));

    let blocks = message
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (index, block) in blocks.iter().enumerate() {
        let (start_block, deltas) = anthropic_block_parts(block);
        out.push_str(&named_event(
            "content_block_start",
            &json!({"type": "content_block_start", "index": index, "content_block": start_block}),
        ));
        for delta in deltas {
            out.push_str(&named_event(
                "content_block_delta",
                &json!({"type": "content_block_delta", "index": index, "delta": delta}),
            ));
        }
        out.push_str(&named_event(
            "content_block_stop",
            &json!({"type": "content_block_stop", "index": index}),
        ));
    }

    out.push_str(&named_event(
        "message_delta",
        &json!({
            "type": "message_delta",
            "delta": {
                "stop_reason": message.get("stop_reason").cloned().unwrap_or(Value::Null),
                "stop_sequence": message.get("stop_sequence").cloned().unwrap_or(Value::Null),
            },
            "usage": usage,
        }),
    ));
    out.push_str(&named_event(
        "message_stop",
        &json!({"type": "message_stop"}),
    ));
    out
}

/// 一个内容块拆成 content_block_start 里的骨架和随后的 delta。
fn anthropic_block_parts(block: &Value) -> (Value, Vec<Value>) {
    let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
    let mut skeleton = block.clone();
    let mut deltas = Vec::new();
    match block_type {
        "text" => {
            let text = block.get("text").and_then(Value::as_str).unwrap_or("");
            if let Some(object) = skeleton.as_object_mut() {
                object.insert("text".to_string(), json!(""));
            }
            if !text.is_empty() {
                deltas.push(json!({"type": "text_delta", "text": text}));
            }
        }
        "thinking" => {
            let thinking = block.get("thinking").and_then(Value::as_str).unwrap_or("");
            let signature = block.get("signature").and_then(Value::as_str);
            if let Some(object) = skeleton.as_object_mut() {
                object.insert("thinking".to_string(), json!(""));
                object.remove("signature");
            }
            if !thinking.is_empty() {
                deltas.push(json!({"type": "thinking_delta", "thinking": thinking}));
            }
            if let Some(signature) = signature {
                deltas.push(json!({"type": "signature_delta", "signature": signature}));
            }
        }
        "tool_use" | "server_tool_use" => {
            let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
            if let Some(object) = skeleton.as_object_mut() {
                object.insert("input".to_string(), json!({}));
            }
            let partial_json = serde_json::to_string(&input).unwrap_or_else(|_| "{}".into());
            if partial_json != "{}" {
                deltas.push(json!({"type": "input_json_delta", "partial_json": partial_json}));
            }
        }
        // redacted_thinking、web_search_tool_result 等：官方流也是在 start 里给全。
        _ => {}
    }
    (skeleton, deltas)
}

fn sse_events(text: &str) -> Vec<(String, Value)> {
    let mut blocks = SseBlocks::new(text.trim_start_matches('\u{feff}'));
    let mut events = Vec::new();
    let mut push = |block: &str| {
        let mut name = String::new();
        let mut data_lines = Vec::new();
        for line in block.lines() {
            let line = line.trim_start();
            if let Some(event) = strip_sse_field(line, "event") {
                name = event.trim().to_string();
            } else if let Some(data) = strip_sse_field(line, "data") {
                data_lines.push(data);
            }
        }
        let data = data_lines.join("\n");
        if data.trim().is_empty() || data.trim() == "[DONE]" {
            return;
        }
        if let Ok(value) = serde_json::from_str::<Value>(&data) {
            if name.is_empty() {
                name = value
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
            }
            events.push((name, value));
        }
    };
    for block in blocks.by_ref() {
        push(block);
    }
    push(blocks.remainder());
    events
}

/// 官方事件序列 → 完整 Message。没收到结束信号视为截断，报错留在重试循环里。
fn anthropic_sse_to_message(text: &str) -> Result<Value, ProxyError> {
    let mut message: Option<Value> = None;
    let mut blocks: BTreeMap<u64, Value> = BTreeMap::new();
    let mut tool_inputs: BTreeMap<u64, String> = BTreeMap::new();
    let mut finished = false;

    for (name, data) in sse_events(text) {
        match name.as_str() {
            "message_start" => {
                message = data.get("message").cloned();
            }
            "content_block_start" => {
                let index = data.get("index").and_then(Value::as_u64).unwrap_or(0);
                let block = data.get("content_block").cloned().unwrap_or(Value::Null);
                blocks.insert(index, block);
            }
            "content_block_delta" => {
                let index = data.get("index").and_then(Value::as_u64).unwrap_or(0);
                let Some(delta) = data.get("delta") else {
                    continue;
                };
                let block = blocks.entry(index).or_insert_with(|| json!({}));
                apply_anthropic_delta(block, delta, tool_inputs.entry(index).or_default());
            }
            "message_delta" => {
                let Some(message) = message.as_mut().and_then(Value::as_object_mut) else {
                    continue;
                };
                if let Some(delta) = data.get("delta").and_then(Value::as_object) {
                    for (key, value) in delta {
                        message.insert(key.clone(), value.clone());
                    }
                    if delta
                        .get("stop_reason")
                        .is_some_and(|value| !value.is_null())
                    {
                        finished = true;
                    }
                }
                if let Some(usage) = data.get("usage").and_then(Value::as_object) {
                    let target = message
                        .entry("usage".to_string())
                        .or_insert_with(|| json!({}));
                    if let Some(target) = target.as_object_mut() {
                        for (key, value) in usage {
                            target.insert(key.clone(), value.clone());
                        }
                    }
                }
            }
            "message_stop" => finished = true,
            "error" => {
                let detail = data
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("error event received");
                return Err(ProxyError::TransformError(format!(
                    "Upstream SSE error: {detail}"
                )));
            }
            _ => {}
        }
    }

    let mut message = message.ok_or_else(|| {
        ProxyError::TransformError("No message_start event in upstream SSE".to_string())
    })?;
    if !finished {
        return Err(ProxyError::TransformError(
            "Upstream SSE ended before message_stop".to_string(),
        ));
    }
    let content: Vec<Value> = blocks
        .into_iter()
        .map(|(index, mut block)| {
            if let Some(buffer) = tool_inputs.get(&index).filter(|buffer| !buffer.is_empty()) {
                let input = serde_json::from_str(buffer).unwrap_or_else(|_| json!({}));
                if let Some(object) = block.as_object_mut() {
                    object.insert("input".to_string(), input);
                }
            }
            block
        })
        .collect();
    if let Some(object) = message.as_object_mut() {
        object.insert("content".to_string(), Value::Array(content));
    }
    Ok(message)
}

fn apply_anthropic_delta(block: &mut Value, delta: &Value, tool_input: &mut String) {
    let Some(object) = block.as_object_mut() else {
        return;
    };
    let mut append = |key: &str, piece: Option<&str>| {
        let Some(piece) = piece else {
            return;
        };
        let current = object
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        object.insert(key.to_string(), json!(current + piece));
    };
    match delta.get("type").and_then(Value::as_str).unwrap_or("") {
        "text_delta" => append("text", delta.get("text").and_then(Value::as_str)),
        "thinking_delta" => append("thinking", delta.get("thinking").and_then(Value::as_str)),
        "signature_delta" => {
            if let Some(signature) = delta.get("signature") {
                object.insert("signature".to_string(), signature.clone());
            }
        }
        "input_json_delta" => {
            if let Some(partial) = delta.get("partial_json").and_then(Value::as_str) {
                tool_input.push_str(partial);
            }
        }
        "citations_delta" => {
            if let Some(citation) = delta.get("citation") {
                let citations = object
                    .entry("citations".to_string())
                    .or_insert_with(|| json!([]));
                if let Some(citations) = citations.as_array_mut() {
                    citations.push(citation.clone());
                }
            }
        }
        _ => {}
    }
}

// ----------------------------------------------------------------------------
// OpenAI Chat Completions
// ----------------------------------------------------------------------------

/// chat.completion → 三个 chunk：完整 delta、finish_reason、usage，再加 `[DONE]`。
fn chat_completion_to_sse(completion: &Value) -> String {
    let Some(choices) = completion.get("choices").and_then(Value::as_array) else {
        // 没有 choices（例如 2xx 里装着 error）：原样作为一帧交给下游处理。
        return format!("{}data: [DONE]\n\n", data_event(completion));
    };

    let mut envelope = Map::new();
    for key in [
        "id",
        "created",
        "model",
        "system_fingerprint",
        "service_tier",
    ] {
        if let Some(value) = completion.get(key) {
            envelope.insert(key.to_string(), value.clone());
        }
    }
    envelope.insert("object".to_string(), json!("chat.completion.chunk"));
    let chunk = |choices: Value, usage: Option<&Value>| {
        let mut chunk = envelope.clone();
        chunk.insert("choices".to_string(), choices);
        if let Some(usage) = usage {
            chunk.insert("usage".to_string(), usage.clone());
        }
        Value::Object(chunk)
    };

    let mut deltas = Vec::new();
    let mut finishes = Vec::new();
    for (position, choice) in choices.iter().enumerate() {
        let index = choice.get("index").cloned().unwrap_or(json!(position));
        let mut delta = choice.get("message").cloned().unwrap_or_else(|| json!({}));
        if let Some(object) = delta.as_object_mut() {
            object.retain(|_, value| !value.is_null());
            if let Some(tool_calls) = object.get_mut("tool_calls").and_then(Value::as_array_mut) {
                for (call_index, call) in tool_calls.iter_mut().enumerate() {
                    if let Some(call) = call.as_object_mut() {
                        call.entry("index".to_string())
                            .or_insert_with(|| json!(call_index));
                    }
                }
            }
        }
        deltas.push(json!({"index": index, "delta": delta, "finish_reason": null}));
        finishes.push(json!({
            "index": index,
            "delta": {},
            "finish_reason": choice.get("finish_reason").cloned().unwrap_or(json!("stop")),
        }));
    }

    let mut out = String::new();
    out.push_str(&data_event(&chunk(Value::Array(deltas), None)));
    out.push_str(&data_event(&chunk(Value::Array(finishes), None)));
    if let Some(usage) = completion.get("usage").filter(|usage| !usage.is_null()) {
        out.push_str(&data_event(&chunk(json!([]), Some(usage))));
    }
    out.push_str("data: [DONE]\n\n");
    out
}

// ----------------------------------------------------------------------------
// OpenAI Responses
// ----------------------------------------------------------------------------

/// Response 对象 → 官方事件序列：created、in_progress，每个输出项的 added / 增量 /
/// done，最后按状态发 completed、incomplete 或 failed（都带完整 Response）。
fn responses_to_sse(response: &Value) -> String {
    let mut sequence = 0u64;
    let mut out = String::new();
    let mut emit = |name: &str, mut data: Value| {
        if let Some(object) = data.as_object_mut() {
            object.insert("type".to_string(), json!(name));
            object.insert("sequence_number".to_string(), json!(sequence));
        }
        sequence += 1;
        out.push_str(&named_event(name, &data));
    };

    let mut pending = response.clone();
    if let Some(object) = pending.as_object_mut() {
        object.insert("status".to_string(), json!("in_progress"));
        object.insert("output".to_string(), json!([]));
        object.remove("usage");
    }
    emit("response.created", json!({"response": pending.clone()}));
    emit("response.in_progress", json!({"response": pending}));

    let items = response
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (output_index, item) in items.iter().enumerate() {
        let item_id = item.get("id").cloned().unwrap_or(Value::Null);
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        let mut skeleton = item.clone();
        if let Some(object) = skeleton.as_object_mut() {
            match item_type {
                "message" => {
                    object.insert("content".to_string(), json!([]));
                    object.insert("status".to_string(), json!("in_progress"));
                }
                "function_call" => {
                    object.insert("arguments".to_string(), json!(""));
                    object.insert("status".to_string(), json!("in_progress"));
                }
                "reasoning" => {
                    object.insert("summary".to_string(), json!([]));
                    object.remove("content");
                    object.remove("encrypted_content");
                }
                _ => {}
            }
        }
        emit(
            "response.output_item.added",
            json!({"output_index": output_index, "item": skeleton}),
        );

        let at = |extra: Value| {
            let mut data = json!({"item_id": item_id, "output_index": output_index});
            if let (Some(data), Some(extra)) = (data.as_object_mut(), extra.as_object()) {
                for (key, value) in extra {
                    data.insert(key.clone(), value.clone());
                }
            }
            data
        };
        match item_type {
            "message" => {
                let parts = item
                    .get("content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for (content_index, part) in parts.iter().enumerate() {
                    let part_type = part.get("type").and_then(Value::as_str).unwrap_or("");
                    let mut part_skeleton = part.clone();
                    if let Some(object) = part_skeleton.as_object_mut() {
                        match part_type {
                            "output_text" => {
                                object.insert("text".to_string(), json!(""));
                                object.insert("annotations".to_string(), json!([]));
                            }
                            "refusal" => {
                                object.insert("refusal".to_string(), json!(""));
                            }
                            _ => {}
                        }
                    }
                    emit(
                        "response.content_part.added",
                        at(json!({"content_index": content_index, "part": part_skeleton})),
                    );
                    match part_type {
                        "output_text" => {
                            let text = part.get("text").cloned().unwrap_or(json!(""));
                            emit(
                                "response.output_text.delta",
                                at(
                                    json!({"content_index": content_index, "delta": text, "logprobs": []}),
                                ),
                            );
                            emit(
                                "response.output_text.done",
                                at(
                                    json!({"content_index": content_index, "text": text, "logprobs": []}),
                                ),
                            );
                        }
                        "refusal" => {
                            let refusal = part.get("refusal").cloned().unwrap_or(json!(""));
                            emit(
                                "response.refusal.delta",
                                at(json!({"content_index": content_index, "delta": refusal})),
                            );
                            emit(
                                "response.refusal.done",
                                at(json!({"content_index": content_index, "refusal": refusal})),
                            );
                        }
                        _ => {}
                    }
                    emit(
                        "response.content_part.done",
                        at(json!({"content_index": content_index, "part": part})),
                    );
                }
            }
            "reasoning" => {
                let summary = item
                    .get("summary")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for (summary_index, part) in summary.iter().enumerate() {
                    let text = part.get("text").cloned().unwrap_or(json!(""));
                    emit(
                        "response.reasoning_summary_part.added",
                        at(
                            json!({"summary_index": summary_index, "part": {"type": "summary_text", "text": ""}}),
                        ),
                    );
                    emit(
                        "response.reasoning_summary_text.delta",
                        at(json!({"summary_index": summary_index, "delta": text})),
                    );
                    emit(
                        "response.reasoning_summary_text.done",
                        at(json!({"summary_index": summary_index, "text": text})),
                    );
                    emit(
                        "response.reasoning_summary_part.done",
                        at(json!({"summary_index": summary_index, "part": part})),
                    );
                }
                let content = item
                    .get("content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for (content_index, part) in content.iter().enumerate() {
                    if part.get("type").and_then(Value::as_str) != Some("reasoning_text") {
                        continue;
                    }
                    let text = part.get("text").cloned().unwrap_or(json!(""));
                    emit(
                        "response.reasoning_text.delta",
                        at(json!({"content_index": content_index, "delta": text})),
                    );
                    emit(
                        "response.reasoning_text.done",
                        at(json!({"content_index": content_index, "text": text})),
                    );
                }
            }
            "function_call" => {
                let arguments = item.get("arguments").cloned().unwrap_or(json!(""));
                emit(
                    "response.function_call_arguments.delta",
                    at(json!({"delta": arguments})),
                );
                emit(
                    "response.function_call_arguments.done",
                    at(json!({"arguments": arguments})),
                );
            }
            _ => {}
        }
        emit(
            "response.output_item.done",
            json!({"output_index": output_index, "item": item}),
        );
    }

    let terminal = match response.get("status").and_then(Value::as_str) {
        Some("incomplete") => "response.incomplete",
        Some("failed") => "response.failed",
        _ => "response.completed",
    };
    emit(terminal, json!({"response": response}));
    out
}

// ----------------------------------------------------------------------------
// Gemini Native
// ----------------------------------------------------------------------------

/// Gemini 的流式就是一连串 GenerateContentResponse，整个响应作为一帧即可。
fn gemini_response_to_sse(response: &Value) -> String {
    match response.as_array() {
        Some(chunks) => chunks.iter().map(data_event).collect(),
        None => data_event(response),
    }
}

/// 一连串 GenerateContentResponse → 一个：各候选的 parts 依次拼接（相邻的同类文本
/// 合成一段），结束原因、安全评级、用量取最后出现的。
fn gemini_sse_to_response(text: &str) -> Result<Value, ProxyError> {
    let events = sse_events(text);
    if events.is_empty() {
        return Err(ProxyError::TransformError(
            "No chunks in upstream Gemini SSE".to_string(),
        ));
    }

    let mut merged = Map::new();
    let mut candidates: BTreeMap<u64, Map<String, Value>> = BTreeMap::new();
    for (_, chunk) in events {
        if let Some(error) = chunk.get("error") {
            let detail = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("error chunk received");
            return Err(ProxyError::TransformError(format!(
                "Upstream SSE error: {detail}"
            )));
        }
        let Some(object) = chunk.as_object() else {
            continue;
        };
        for (key, value) in object {
            if key != "candidates" && !value.is_null() {
                merged.insert(key.clone(), value.clone());
            }
        }
        let Some(chunk_candidates) = object.get("candidates").and_then(Value::as_array) else {
            continue;
        };
        for (position, candidate) in chunk_candidates.iter().enumerate() {
            let index = candidate
                .get("index")
                .and_then(Value::as_u64)
                .unwrap_or(position as u64);
            let target = candidates.entry(index).or_default();
            let Some(candidate) = candidate.as_object() else {
                continue;
            };
            for (key, value) in candidate {
                if key == "content" {
                    merge_gemini_content(target, value);
                } else if !value.is_null() {
                    target.insert(key.clone(), value.clone());
                }
            }
        }
    }
    if !candidates.is_empty() {
        merged.insert(
            "candidates".to_string(),
            Value::Array(candidates.into_values().map(Value::Object).collect()),
        );
    }
    Ok(Value::Object(merged))
}

fn merge_gemini_content(target: &mut Map<String, Value>, content: &Value) {
    let entry = target
        .entry("content".to_string())
        .or_insert_with(|| json!({"parts": []}));
    let Some(entry) = entry.as_object_mut() else {
        return;
    };
    if let Some(role) = content.get("role") {
        entry.insert("role".to_string(), role.clone());
    }
    let parts = entry
        .entry("parts".to_string())
        .or_insert_with(|| json!([]));
    let Some(parts) = parts.as_array_mut() else {
        return;
    };
    for part in content
        .get("parts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(last) = parts.last_mut() {
            if gemini_text_parts_mergeable(last, part) {
                let combined = format!(
                    "{}{}",
                    last.get("text").and_then(Value::as_str).unwrap_or(""),
                    part.get("text").and_then(Value::as_str).unwrap_or("")
                );
                if let Some(last) = last.as_object_mut() {
                    last.insert("text".to_string(), json!(combined));
                    if let Some(signature) = part.get("thoughtSignature") {
                        last.insert("thoughtSignature".to_string(), signature.clone());
                    }
                }
                continue;
            }
        }
        parts.push(part.clone());
    }
}

/// 只合并纯文本片段（同为思考或同为正文）；函数调用等其他片段一律单独保留。
fn gemini_text_parts_mergeable(last: &Value, next: &Value) -> bool {
    let plain_text = |part: &Value| {
        part.as_object().is_some_and(|object| {
            object.get("text").is_some_and(Value::is_string)
                && object
                    .keys()
                    .all(|key| matches!(key.as_str(), "text" | "thought" | "thoughtSignature"))
        })
    };
    let thought = |part: &Value| {
        part.get("thought")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    plain_text(last)
        && plain_text(next)
        && thought(last) == thought(next)
        && last.get("thoughtSignature").is_none()
}

#[cfg(test)]
mod tests;
