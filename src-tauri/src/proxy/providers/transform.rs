//! 格式转换模块
//!
//! 实现通用的 Anthropic ↔ OpenAI Chat Completions 格式转换，供 `openai_chat` 供应商使用
//! 参考: anthropic-proxy-rs

use super::codex_chat_common::chat_thinking_part_text;
use super::inline_think::split_leading_think_block;
use crate::proxy::{
    error::ProxyError,
    json_canonical::canonical_json_string,
    tool_media::{
        chat_media_part_from_tool_part, flush_pending_chat_tool_media, plan_chat_tool_output_media,
        queue_chat_tool_output_media, ToolMediaScope,
    },
};
use serde_json::{json, Value};
use std::borrow::Cow;

const ANTHROPIC_BILLING_HEADER_PREFIX: &str = "x-anthropic-billing-header:";

/// Strip only a leading Claude Code attribution line from system text.
///
/// Claude Code can send dynamic `x-anthropic-billing-header` metadata at the
/// start of `system`. If forwarded into OpenAI Chat messages or Responses
/// `instructions`, the rotating `cch=` value changes the prompt prefix on every
/// request and prevents prefix cache reuse (#2350). Later occurrences are kept
/// to avoid deleting user-authored prompt text.
pub(crate) fn strip_leading_anthropic_billing_header(text: &str) -> &str {
    if !text.starts_with(ANTHROPIC_BILLING_HEADER_PREFIX) {
        return text;
    }

    let Some(line_end) = text
        .as_bytes()
        .iter()
        .position(|byte| *byte == b'\n' || *byte == b'\r')
    else {
        return "";
    };

    let bytes = text.as_bytes();
    let mut rest_start = line_end + 1;
    if bytes[line_end] == b'\r' && bytes.get(line_end + 1) == Some(&b'\n') {
        rest_start += 1;
    }

    let rest = &text[rest_start..];
    if let Some(stripped) = rest.strip_prefix("\r\n") {
        stripped
    } else if let Some(stripped) = rest.strip_prefix('\n') {
        stripped
    } else if let Some(stripped) = rest.strip_prefix('\r') {
        stripped
    } else {
        rest
    }
}

/// Render an Anthropic plain-text `document` block (`source.type = "text"`)
/// as prompt text for upstreams that have no text-document part.
///
/// Claude Code sends attached text files (`.log`, `.txt`, ...) this way, with
/// the full body in `source.data` (#10327). The title (file name) is kept so
/// the model can still tell which file it is reading. Other document sources
/// (base64 PDF, URL) return `None` and keep their protocol-specific handling.
pub(crate) fn anthropic_text_document_as_text(block: &Value) -> Option<String> {
    let source = block.get("source")?;
    if source.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let data = source.get("data").and_then(Value::as_str)?;
    let title = block
        .get("title")
        .or_else(|| block.get("filename"))
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty());
    let open = match title {
        Some(title) => format!("<document title=\"{title}\">\n"),
        None => "<document>\n".to_string(),
    };
    let separator = if data.ends_with('\n') || data.is_empty() {
        ""
    } else {
        "\n"
    };
    Some(format!("{open}{data}{separator}</document>"))
}

/// Detect OpenAI o-series reasoning models (o1, o3, o4-mini, etc.)
/// These models require `max_completion_tokens` instead of `max_tokens`.
pub fn is_openai_o_series(model: &str) -> bool {
    model.len() > 1
        && model.starts_with('o')
        && model.as_bytes().get(1).is_some_and(|b| b.is_ascii_digit())
}

/// Detect Responses-compatible models that support reasoning effort.
///
/// Supported families:
/// - o-series: o1, o3, o4-mini, etc.
/// - GPT-5+: gpt-5, gpt-5.1, gpt-5.4, gpt-5-codex, etc.
/// - xAI Grok 4.5+ (`grok-4.x` with numeric minor version x ≥ 5,
///   so future releases like grok-4.10 need no whitelist update); retain the
///   previous `grok-build-*` family for saved providers.
pub fn supports_reasoning_effort(model: &str) -> bool {
    let normalized = model.to_lowercase();
    is_openai_o_series(&normalized)
        || normalized
            .strip_prefix("gpt-")
            .and_then(|rest| rest.chars().next())
            .is_some_and(|c| c.is_ascii_digit() && c >= '5')
        || normalized
            .strip_prefix("grok-4.")
            .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
            .and_then(|minor| minor.parse::<u32>().ok())
            .is_some_and(|minor| minor >= 5)
        || normalized.starts_with("grok-build-")
}

/// Detect models whose OpenAI reasoning effort supports a distinct `max` tier.
///
/// Matched by family instead of by name, so new releases need no list update:
/// GPT 5.6 and later, bare or as a Sol / Terra / Luna / Astra variant (every such
/// model on the OpenAI model pages and in the Codex catalog accepts `max`, e.g.
/// gpt-5.6-sol, gpt-6-astra, gpt-6.1-sol, gpt-6.1-terra). Other variants
/// (`-pro`, `-codex`, `-mini`, dated snapshots, …) keep falling back to `xhigh`.
fn supports_max_reasoning_effort(model: &str) -> bool {
    let normalized = model.to_ascii_lowercase();
    let Some(rest) = normalized.strip_prefix("gpt-") else {
        return false;
    };
    let (version, variant) = rest.split_once('-').unwrap_or((rest, ""));
    if !matches!(variant, "" | "sol" | "terra" | "luna" | "astra") {
        return false;
    }
    let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
    match (major.parse::<u32>(), minor.parse::<u32>()) {
        (Ok(major), Ok(minor)) => major > 5 || (major == 5 && minor >= 6),
        _ => false,
    }
}

/// Detect models whose OpenAI reasoning effort accepts an explicit `none` tier.
///
/// Keep this independent of `max` support: Astra and GPT-6.1 Sol require reasoning.
fn supports_none_reasoning_effort(model: &str) -> bool {
    matches!(
        model.to_ascii_lowercase().as_str(),
        "gpt-5.1"
            | "gpt-5.2"
            | "gpt-5.3-codex"
            | "gpt-5.4"
            | "gpt-5.4-mini"
            | "gpt-5.5"
            | "gpt-5.6-sol"
            | "gpt-5.6-terra"
            | "gpt-5.6-luna"
            | "gpt-6-sol"
            | "gpt-6-luna"
    )
}

/// Resolve the appropriate OpenAI `reasoning_effort` from an Anthropic request body.
///
/// Priority:
/// 1. Explicit `thinking.type = disabled` on a model that accepts `none`
///    return `none`. This takes precedence over
///    `output_config.effort` (Workflow subagents send both fields) and is what
///    Claude Code's Auto-mode classifier needs to avoid spending its small
///    output budget on reasoning. Older models do not accept `none`, so they
///    keep the low/omitted behavior described below.
/// 2. Explicit `output_config.effort` — preserves the user's intent directly.
///    `low`/`medium`/`high`/`xhigh` map 1:1 (`xhigh` is what Claude Code's
///    `/effort xhigh` sends); `max` stays `max` for models that support a
///    distinct max tier, otherwise it falls back to `xhigh`. Unknown values are ignored.
///    When thinking is off (`thinking` absent or `disabled`) the effort drops to
///    the lowest tier: Claude Code keeps sending `effort` with thinking turned
///    off (and Workflow subagents send `disabled` + effort), and forwarding it
///    verbatim would make OpenAI/xAI reason at full strength anyway. `none` /
///    `minimal` are not accepted by every whitelisted model, so the floor is `low`.
///    Models whose omitted `thinking` still means adaptive (the 5.x Claude models) are
///    made explicit before the transform by
///    [`make_default_adaptive_thinking_explicit`], since the mapped model name no
///    longer carries that default.
/// 3. Fallback: `thinking.type` + `budget_tokens`:
///    - `adaptive` → `xhigh` (adaptive = maximum reasoning effort)
///    - `enabled` with budget → `low` (<4 000) / `medium` (4 000–15 999) / `high` (≥16 000)
///    - `enabled` without budget → `high` (conservative default)
///    - `disabled` / absent → `None`
///
/// The result is finally clamped to the tiers the target model accepts
/// (see [`clamp_reasoning_effort_for_model`]).
pub fn resolve_reasoning_effort(body: &Value) -> Option<&'static str> {
    resolve_reasoning_effort_with_none(body, true)
}

/// Resolve reasoning effort for the ChatGPT Codex OAuth Responses endpoint.
/// That endpoint does not consistently accept `none`, even for models that
/// support it through the standard OpenAI API.
pub(crate) fn resolve_reasoning_effort_for_codex_oauth(body: &Value) -> Option<&'static str> {
    resolve_reasoning_effort_with_none(body, false)
}

fn resolve_reasoning_effort_with_none(body: &Value, allow_none: bool) -> Option<&'static str> {
    let model = body
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or_default();
    resolve_requested_reasoning_effort(body, model, allow_none)
        .map(|effort| clamp_reasoning_effort_for_model(model, effort))
}

fn resolve_requested_reasoning_effort(
    body: &Value,
    model: &str,
    allow_none: bool,
) -> Option<&'static str> {
    // --- Priority 1: explicitly disabled thinking on a `none`-capable model ---
    if allow_none
        && body.pointer("/thinking/type").and_then(|t| t.as_str()) == Some("disabled")
        && supports_none_reasoning_effort(model)
    {
        return Some("none");
    }

    // --- Priority 2: explicit output_config.effort ---
    if let Some(effort) = body
        .pointer("/output_config/effort")
        .and_then(|v| v.as_str())
    {
        let mapped = match effort {
            "low" => Some("low"),
            "medium" => Some("medium"),
            "high" => Some("high"),
            "xhigh" => Some("xhigh"),
            "max" if supports_max_reasoning_effort(model) => Some("max"),
            "max" => Some("xhigh"),
            _ => None, // unknown value — do not inject
        };
        let thinking_off = matches!(
            body.pointer("/thinking/type").and_then(|t| t.as_str()),
            None | Some("disabled")
        );
        return if thinking_off {
            mapped.map(|_| "low")
        } else {
            mapped
        };
    }

    // --- Priority 3: thinking.type + budget_tokens fallback ---
    effort_from_thinking(body)
}

/// Effort implied by `thinking` alone (no `output_config.effort`): `adaptive` →
/// `xhigh`, `enabled` → bucketed by `budget_tokens`, `disabled` / absent → `None`.
pub(crate) fn effort_from_thinking(body: &Value) -> Option<&'static str> {
    let thinking = body.get("thinking")?;
    match thinking.get("type").and_then(|t| t.as_str()) {
        Some("adaptive") => Some("xhigh"),
        Some("enabled") => {
            let budget = thinking.get("budget_tokens").and_then(|b| b.as_u64());
            match budget {
                Some(b) if b < 4_000 => Some("low"),
                Some(b) if b < 16_000 => Some("medium"),
                Some(_) => Some("high"),
                None => Some("high"), // enabled but no budget — assume strong reasoning
            }
        }
        _ => None, // disabled or missing
    }
}

/// Clamp an effort to the tiers the target model accepts (OpenAI model pages):
/// `gpt-5-pro` only accepts `high`; the later `gpt-5.x-pro` models accept
/// `medium`/`high`/`xhigh`, so `low` is raised to `medium`.
fn clamp_reasoning_effort_for_model(model: &str, effort: &'static str) -> &'static str {
    let normalized = model.to_ascii_lowercase();
    if normalized == "gpt-5-pro" || normalized.starts_with("gpt-5-pro-") {
        return "high";
    }
    let is_gpt_pro = normalized.starts_with("gpt-")
        && (normalized.ends_with("-pro") || normalized.contains("-pro-"));
    if is_gpt_pro && effort == "low" {
        return "medium";
    }
    effort
}

/// Anthropic leaves adaptive thinking on when `thinking` is omitted for the 5.x
/// models (Fable, Mythos, Opus, Sonnet — Claude Code omits it for Fable and
/// Opus 5.5 when thinking is "off", because those cannot turn thinking off). Once the request
/// is mapped to another vendor's model that default is lost, and
/// [`resolve_reasoning_effort`] would read the omission as "thinking off". Make
/// it explicit from the client's model before converting to Chat / Responses.
pub fn make_default_adaptive_thinking_explicit(body: &mut Value, client_model: Option<&str>) {
    let Some(client_model) = client_model else {
        return;
    };
    if body
        .get("thinking")
        .is_some_and(|thinking| !thinking.is_null())
        || !crate::proxy::thinking_optimizer::adaptive_thinking_is_default(client_model)
    {
        return;
    }
    if let Some(obj) = body.as_object_mut() {
        obj.insert("thinking".to_string(), json!({"type": "adaptive"}));
    }
}

/// Anthropic 请求 → OpenAI Chat Completions 请求
///
/// `preserve_reasoning_content` 仅用于明确需要 DeepSeek/MiMo
/// `reasoning_content` 兼容字段的 provider。默认转换保持通用 OpenAI-compatible
/// 请求体，避免向严格后端发送未知字段。
pub fn anthropic_to_openai_with_reasoning_content(
    body: Value,
    preserve_reasoning_content: bool,
) -> Result<Value, ProxyError> {
    let mut result = json!({});

    // NOTE: 模型映射由上游统一处理（proxy::model_mapper），格式转换层只做结构转换。
    if let Some(model) = body.get("model").and_then(|m| m.as_str()) {
        result["model"] = json!(model);
    }

    let mut messages = Vec::new();

    // 处理 system prompt
    if let Some(system) = body.get("system") {
        if let Some(text) = system.as_str() {
            let text = strip_leading_anthropic_billing_header(text);
            if !text.is_empty() {
                messages.push(json!({"role": "system", "content": text}));
            }
        } else if let Some(arr) = system.as_array() {
            // 顶层 system 数组合并为一条 system 消息（跨轮字节稳定，不影响前缀缓存）
            let mut parts = Vec::new();
            for msg in arr {
                if let Some(text) = msg.get("text").and_then(|t| t.as_str()) {
                    let text = strip_leading_anthropic_billing_header(text);
                    if text.is_empty() {
                        continue;
                    }
                    parts.push(text.to_string());
                }
            }
            if !parts.is_empty() {
                messages.push(json!({"role": "system", "content": parts.join("\n")}));
            }
        }
    }

    // 转换 messages
    if let Some(msgs) = body.get("messages").and_then(|m| m.as_array()) {
        for msg in msgs {
            let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("user");
            let content = msg.get("content");
            let converted = convert_message_to_openai(role, content, preserve_reasoning_content)?;
            messages.extend(converted);
        }
    }

    result["messages"] = json!(messages);

    // 转换参数 — o-series 模型需要 max_completion_tokens
    let model = body.get("model").and_then(|m| m.as_str()).unwrap_or("");
    if let Some(v) = body.get("max_tokens") {
        if is_openai_o_series(model) {
            result["max_completion_tokens"] = v.clone();
        } else {
            result["max_tokens"] = v.clone();
        }
    }
    if let Some(v) = body.get("temperature") {
        result["temperature"] = v.clone();
    }
    if let Some(v) = body.get("top_p") {
        result["top_p"] = v.clone();
    }
    if let Some(v) = body.get("stop_sequences") {
        result["stop"] = v.clone();
    }
    if let Some(v) = body.get("stream") {
        result["stream"] = v.clone();
    }

    // Map Anthropic thinking → OpenAI reasoning_effort
    if supports_reasoning_effort(model) {
        if let Some(effort) = resolve_reasoning_effort(&body) {
            result["reasoning_effort"] = json!(effort);
        }
    }

    // 转换 tools (过滤 BatchTool)
    if let Some(tools) = body.get("tools").and_then(|t| t.as_array()) {
        let openai_tools: Vec<Value> = tools
            .iter()
            .filter(|t| t.get("type").and_then(|v| v.as_str()) != Some("BatchTool"))
            .map(|t| {
                let mut function = json!({
                    "name": t.get("name").and_then(|n| n.as_str()).unwrap_or(""),
                });
                // 缺失的 description 省略而非输出 null：hosted 工具（web_search 等）
                // 与未填描述的自定义/MCP 工具都不带该字段，严格上游收到 null 会
                // 拒绝整个请求（400 "expected string, received null"）。
                if let Some(description) = t.get("description").filter(|d| !d.is_null()) {
                    function["description"] = description.clone();
                }
                function["parameters"] =
                    clean_schema(t.get("input_schema").cloned().unwrap_or(json!({})));
                json!({"type": "function", "function": function})
            })
            .collect();

        if !openai_tools.is_empty() {
            result["tools"] = json!(openai_tools);
        }
    }

    if let Some(v) = body.get("tool_choice") {
        result["tool_choice"] = map_tool_choice_to_chat(v);
    }

    Ok(result)
}

/// 为 OpenAI Chat Completions 流式请求注入 `stream_options.include_usage`。
///
/// OpenAI 兼容上游在流式下默认不在 SSE 里返回 usage，必须显式声明 include_usage
/// 才会在末尾吐 usage chunk。缺这一注入会导致流式请求的 token/成本/缓存全部漏记
/// （input/output/cache 全为 0）。保留客户端可能透传的其它 stream_options 字段，
/// 仅补 include_usage；非流式请求不动。
///
/// 由 Claude→openai_chat（claude.rs）与 Codex Responses→Chat（transform_codex_chat.rs）
/// 两条转换路径共用，确保两个客户端方向行为一致。
pub(crate) fn inject_openai_stream_include_usage(result: &mut Value) {
    let is_stream = result
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !is_stream {
        return;
    }
    match result.get_mut("stream_options") {
        Some(Value::Object(opts)) => {
            opts.insert("include_usage".to_string(), json!(true));
        }
        _ => {
            result["stream_options"] = json!({ "include_usage": true });
        }
    }
}

/// Send mid-conversation system messages as `user` messages at their position.
///
/// For upstreams that hoist every `role: system` message into Gemini's leading
/// `systemInstruction` (GitHub Copilot and OpenAI-compatible Gemini gateways,
/// #9613 / #10090). Claude Code / Claude Desktop append new `role: system`
/// messages each turn, so hoisting rewrites the start of the request and the
/// upstream prefix cache misses the whole history. The leading run of system
/// messages is kept as is; later ones become `user` messages in place, so the
/// converted request is append-only across turns. A system message between an
/// assistant `tool_calls` message and its `tool` results is moved right after
/// the results, keeping them adjacent. Same approach as `anthropic_to_gemini`
/// (#9450).
pub(crate) fn demote_mid_conversation_system_messages(result: &mut Value) {
    fn has_role(message: &Value, role: &str) -> bool {
        message.get("role").and_then(Value::as_str) == Some(role)
    }

    let Some(messages) = result.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    let leading = messages
        .iter()
        .take_while(|message| has_role(message, "system"))
        .count();
    if !messages[leading..]
        .iter()
        .any(|message| has_role(message, "system"))
    {
        return;
    }

    let tail = messages.split_off(leading);
    let mut deferred = Vec::new();
    for mut message in tail {
        if has_role(&message, "system") {
            let empty = match message.get("content") {
                None | Some(Value::Null) => true,
                Some(Value::String(text)) => text.is_empty(),
                Some(Value::Array(parts)) => parts.is_empty(),
                Some(_) => false,
            };
            if !empty {
                message["role"] = json!("user");
                deferred.push(message);
            }
            continue;
        }
        if !has_role(&message, "tool") {
            messages.append(&mut deferred);
        }
        messages.push(message);
    }
    messages.append(&mut deferred);
}

/// Translate an Anthropic `tool_choice` into the OpenAI Chat Completions form.
///
/// Anthropic forms:
///   "auto" / "any" / "none"           (string enum)
///   {"type": "auto" | "any" | "none"}
///   {"type": "tool", "name": "<X>"}
///
/// OpenAI Chat forms:
///   "auto" / "none" / "required"      (note: no "any" — use "required")
///   {"type": "function", "function": {"name": "<X>"}}
///
/// The Responses API uses a flatter `{"type":"function","name":"X"}` selector,
/// so it has a sibling `map_tool_choice_to_responses` in `transform_responses.rs`.
/// Keep the two in sync.
fn map_tool_choice_to_chat(tool_choice: &Value) -> Value {
    match tool_choice {
        Value::String(s) => match s.as_str() {
            "any" => json!("required"),
            _ => json!(s),
        },
        Value::Object(obj) => match obj.get("type").and_then(|t| t.as_str()) {
            Some("any") => json!("required"),
            Some("auto") => json!("auto"),
            Some("none") => json!("none"),
            Some("tool") => {
                let name = obj.get("name").and_then(|n| n.as_str()).unwrap_or("");
                json!({
                    "type": "function",
                    "function": { "name": name }
                })
            }
            _ => tool_choice.clone(),
        },
        _ => tool_choice.clone(),
    }
}

/// 转换单条消息到 OpenAI 格式（可能产生多条消息）
fn convert_message_to_openai(
    role: &str,
    content: Option<&Value>,
    preserve_reasoning_content: bool,
) -> Result<Vec<Value>, ProxyError> {
    let mut result = Vec::new();

    let content = match content {
        Some(c) => c,
        None => {
            result.push(json!({"role": role, "content": null}));
            return Ok(result);
        }
    };

    // 字符串内容
    if let Some(text) = content.as_str() {
        result.push(json!({"role": role, "content": text}));
        return Ok(result);
    }

    // 数组内容（多模态/工具调用）
    if let Some(blocks) = content.as_array() {
        let mut content_parts = Vec::new();
        let mut tool_calls = Vec::new();
        let mut pending_tool_media = Vec::new();
        // reasoning_parts: 仅在兼容 DeepSeek/MiMo thinking tool-call 路径时
        // 生成 reasoning_content，通用 OpenAI-compatible 路径不发送该非标准字段。
        let mut reasoning_parts = Vec::new();

        for block in blocks {
            let block_type = block.get("type").and_then(|t| t.as_str()).unwrap_or("");

            match block_type {
                "text" => {
                    if let Some(text) = block.get("text").and_then(|t| t.as_str()) {
                        content_parts.push(json!({"type": "text", "text": text}));
                    }
                }
                "image" => {
                    if let Some(image) =
                        chat_media_part_from_tool_part(block, ToolMediaScope::ImagesOnly)
                    {
                        content_parts.push(image);
                    }
                }
                "document" => {
                    if let Some(text) = anthropic_text_document_as_text(block) {
                        content_parts.push(json!({"type": "text", "text": text}));
                    }
                }
                "tool_use" => {
                    let id = block.get("id").and_then(|i| i.as_str()).unwrap_or("");
                    let name = block.get("name").and_then(|n| n.as_str()).unwrap_or("");
                    let input = block.get("input").cloned().unwrap_or(json!({}));
                    tool_calls.push(json!({
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": canonical_json_string(&input)
                        }
                    }));
                }
                "tool_result" => {
                    // tool_result 变成单独的 tool role 消息
                    let tool_use_id = block
                        .get("tool_use_id")
                        .and_then(|i| i.as_str())
                        .unwrap_or("");
                    let content_val = block.get("content");
                    let media_plan = content_val.cloned().and_then(plan_chat_tool_output_media);
                    let content_str = if let Some(media_plan) = media_plan {
                        queue_chat_tool_output_media(
                            &mut pending_tool_media,
                            tool_use_id,
                            media_plan.media_parts,
                        );
                        media_plan.tool_content
                    } else {
                        // Keep the no-media representation exactly equal to
                        // the legacy converter for prompt-cache stability.
                        match content_val {
                            Some(Value::String(s)) => s.clone(),
                            Some(v) => canonical_json_string(v),
                            None => String::new(),
                        }
                    };
                    result.push(json!({
                        "role": "tool",
                        "tool_call_id": tool_use_id,
                        "content": content_str
                    }));
                }
                "thinking" => {
                    // 提取 thinking 内容，后续可作为 reasoning_content 传给需要它的上游。
                    if let Some(thinking) = block.get("thinking").and_then(|t| t.as_str()) {
                        if !thinking.is_empty() {
                            reasoning_parts.push(thinking.to_string());
                        }
                    }
                }
                "redacted_thinking" if preserve_reasoning_content => {
                    // Claude Code encrypts historical thinking into redacted_thinking blocks.
                    // MiMo/DeepSeek require non-empty reasoning_content on assistant tool-call
                    // messages, so inject a minimal placeholder when the real content is
                    // unavailable. Skip when preserve_reasoning_content is off (generic
                    // OpenAI-compatible path).
                    reasoning_parts.push("[redacted thinking]".to_string());
                }
                _ => {}
            }
        }

        // Chat tool messages cannot carry image parts. Keep parallel tool
        // results adjacent, then present all extracted media in one user turn
        // before any ordinary message content from the same Anthropic turn.
        flush_pending_chat_tool_media(&mut result, &mut pending_tool_media);

        // 添加带内容和/或工具调用的消息
        if !content_parts.is_empty() || !tool_calls.is_empty() {
            let mut msg = json!({"role": role});

            // 内容处理
            if content_parts.is_empty() {
                msg["content"] = Value::Null;
            } else if content_parts.len() == 1 {
                // 单 text block 简化为纯字符串
                if let Some(text) = content_parts[0].get("text") {
                    msg["content"] = text.clone();
                } else {
                    msg["content"] = json!(content_parts);
                }
            } else {
                msg["content"] = json!(content_parts);
            }

            // 工具调用
            if !tool_calls.is_empty() {
                msg["tool_calls"] = json!(tool_calls);
            }

            if preserve_reasoning_content && role == "assistant" && !tool_calls.is_empty() {
                let reasoning_content = if reasoning_parts.is_empty() {
                    "tool call".to_string()
                } else {
                    reasoning_parts.join("\n")
                };
                msg["reasoning_content"] = json!(reasoning_content);
            }

            result.push(msg);
        }

        return Ok(result);
    }

    // 其他情况直接透传
    result.push(json!({"role": role, "content": content}));
    Ok(result)
}

/// 清理工具参数的 JSON schema，并为根 schema 补齐 OpenAI 要求的 object 类型。
pub fn clean_schema(schema: Value) -> Value {
    clean_schema_inner(schema, true)
}

fn clean_schema_inner(mut schema: Value, is_root: bool) -> Value {
    if let Some(obj) = schema.as_object_mut() {
        let missing_type = is_root && !obj.contains_key("type");
        if missing_type {
            obj.insert("type".to_string(), json!("object"));
        }
        if missing_type && !obj.contains_key("properties") {
            obj.insert("properties".to_string(), json!({}));
        }

        // 移除 "format": "uri"
        if obj.get("format").and_then(|v| v.as_str()) == Some("uri") {
            obj.remove("format");
        }

        // 递归清理嵌套 schema
        if let Some(properties) = obj.get_mut("properties").and_then(|v| v.as_object_mut()) {
            for (_, value) in properties.iter_mut() {
                *value = clean_schema_inner(value.clone(), false);
            }
        }

        if let Some(items) = obj.get_mut("items") {
            *items = clean_schema_inner(items.clone(), false);
        }
    }
    schema
}

/// 部分 OpenAI 兼容网关（ClinePass，#5658）把非流式 Chat Completions 响应包成
/// `{"data": {...}, "success": true}`。只认顶层没有 `choices` 数组、`data` 里有的形状，
/// 标准响应不受影响。
fn is_chat_completion_envelope(body: &Value) -> bool {
    !body.get("choices").is_some_and(Value::is_array)
        && body
            .get("data")
            .and_then(|data| data.get("choices"))
            .is_some_and(Value::is_array)
}

/// 把包在 `data` 里的 Chat Completions 响应解开；顶层的非 null 字段优先于 `data`
/// 里的同名字段。不是这种形状时原样返回。
pub(crate) fn unwrap_chat_completion_envelope(body: Value) -> Value {
    if !is_chat_completion_envelope(&body) {
        return body;
    }
    let Value::Object(mut outer) = body else {
        unreachable!("envelope check requires an object");
    };
    let Some(Value::Object(mut completion)) = outer.remove("data") else {
        unreachable!("envelope check requires an object `data`");
    };
    for (key, value) in outer {
        // 顶层 `choices` 此时只可能是非数组的占位值，不能盖掉 `data` 里的真值
        if key != "choices" && !value.is_null() {
            completion.insert(key, value);
        }
    }
    Value::Object(completion)
}

/// 只读场景（用量解析）用的同款解包：仅包层响应才复制一份。
pub(crate) fn chat_completion_body(body: &Value) -> Cow<'_, Value> {
    if is_chat_completion_envelope(body) {
        Cow::Owned(unwrap_chat_completion_envelope(body.clone()))
    } else {
        Cow::Borrowed(body)
    }
}

/// 请求只要 1 个 token 时（Claude Code 的 `/model` 切换前检查），Copilot 的 Chat 接口会回
/// HTTP 200 加 `choices: []`。补成「到达长度上限、没有正文」，否则客户端收到 422、模型切不过去
/// （#1678）。别的请求回空 `choices` 仍然报错，客户端才会重试（#4962）。
pub(crate) fn fill_empty_single_token_choices(body: Value) -> Value {
    let mut body = unwrap_chat_completion_envelope(body);
    if body.get("choices") == Some(&json!([])) {
        body["choices"] =
            json!([{"message": {"role": "assistant", "content": null}, "finish_reason": "length"}]);
    }
    body
}

/// OpenAI 响应 → Anthropic 响应
pub fn openai_to_anthropic(body: Value) -> Result<Value, ProxyError> {
    let body = unwrap_chat_completion_envelope(body);
    let choices = body
        .get("choices")
        .and_then(|c| c.as_array())
        .ok_or_else(|| ProxyError::TransformError("No choices in response".to_string()))?;

    let choice = choices
        .first()
        .ok_or_else(|| ProxyError::TransformError("Empty choices array".to_string()))?;

    let message = choice
        .get("message")
        .ok_or_else(|| ProxyError::TransformError("No message in choice".to_string()))?;

    let mut content = Vec::new();
    let mut has_tool_use = false;

    // DeepSeek provider 会把思考内容放在 message.reasoning_content，GitHub Copilot 放在
    // message.reasoning_text（#11071）。
    if let Some(reasoning) = ["reasoning_content", "reasoning_text"]
        .into_iter()
        .filter_map(|key| message.get(key)?.as_str())
        .find(|text| !text.is_empty())
    {
        content.push(json!({"type": "thinking", "thinking": reasoning}));
    }

    // 文本/拒绝内容。正文开头内联的 <think>/<thinking> 块（DeepSeek 系、MiniMax M3 等
    // Chat 兼容上游）拆成 thinking 块，与流式路径一致；只看第一段文本。
    let mut leading_text = true;
    let mut push_text = |content: &mut Vec<Value>, text: &str| {
        let split = if leading_text {
            leading_text = false;
            split_leading_think_block(text)
        } else {
            None
        };
        let Some((thinking, answer)) = split else {
            content.push(json!({"type": "text", "text": text}));
            return;
        };
        if !thinking.is_empty() {
            content.push(json!({"type": "thinking", "thinking": thinking}));
        }
        if !answer.is_empty() {
            content.push(json!({"type": "text", "text": answer}));
        }
    };
    if let Some(msg_content) = message.get("content") {
        if let Some(text) = msg_content.as_str() {
            if !text.is_empty() {
                push_text(&mut content, text);
            }
        } else if let Some(parts) = msg_content.as_array() {
            for part in parts {
                let part_type = part.get("type").and_then(|t| t.as_str()).unwrap_or("");
                match part_type {
                    "text" | "output_text" => {
                        if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                            if !text.is_empty() {
                                push_text(&mut content, text);
                            }
                        }
                    }
                    // Mistral 开思考后的分段 content（#9902）
                    "thinking" => {
                        if let Some(thinking) = chat_thinking_part_text(part) {
                            content.push(json!({"type": "thinking", "thinking": thinking}));
                        }
                    }
                    "refusal" => {
                        if let Some(refusal) = part.get("refusal").and_then(|r| r.as_str()) {
                            if !refusal.is_empty() {
                                content.push(json!({"type": "text", "text": refusal}));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    // Some providers put refusal at message-level.
    if let Some(refusal) = message.get("refusal").and_then(|r| r.as_str()) {
        if !refusal.is_empty() {
            content.push(json!({"type": "text", "text": refusal}));
        }
    }

    // 工具调用（tool_calls）
    if let Some(tool_calls) = message.get("tool_calls").and_then(|t| t.as_array()) {
        if !tool_calls.is_empty() {
            has_tool_use = true;
        }
        for tc in tool_calls {
            let id = tc.get("id").and_then(|i| i.as_str()).unwrap_or("");
            let empty_obj = json!({});
            let func = tc.get("function").unwrap_or(&empty_obj);
            let name = func.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args_str = func
                .get("arguments")
                .and_then(|a| a.as_str())
                .unwrap_or("{}");
            let input: Value = serde_json::from_str(args_str).unwrap_or(json!({}));

            content.push(json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": input
            }));
        }
    }
    // 兼容旧格式（function_call）
    if !has_tool_use {
        if let Some(function_call) = message.get("function_call") {
            let id = function_call
                .get("id")
                .and_then(|i| i.as_str())
                .unwrap_or("");
            let name = function_call
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("");
            let has_arguments = function_call.get("arguments").is_some();

            let input = match function_call.get("arguments") {
                Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(json!({})),
                Some(v @ Value::Object(_)) | Some(v @ Value::Array(_)) => v.clone(),
                _ => json!({}),
            };

            if !name.is_empty() || has_arguments {
                content.push(json!({
                    "type": "tool_use",
                    "id": id,
                    "name": name,
                    "input": input
                }));
                has_tool_use = true;
            }
        }
    }

    // 映射 finish_reason → stop_reason
    let stop_reason = choice
        .get("finish_reason")
        .and_then(|r| r.as_str())
        .map(|r| match r {
            "stop" => "end_turn",
            "length" => "max_tokens",
            "tool_calls" | "function_call" => "tool_use",
            "content_filter" => "end_turn",
            other => {
                log::warn!(
                    "[Claude/OpenAI] Unknown finish_reason in non-streaming response: {other}"
                );
                "end_turn"
            }
        })
        .or(if has_tool_use { Some("tool_use") } else { None });

    // usage — map cache tokens from OpenAI format to Anthropic format
    let usage = body.get("usage").cloned().unwrap_or(json!({}));
    // OpenAI prompt_tokens 含缓存命中，Anthropic input_tokens 不含 → 减去 cache_read 与
    // cache_creation，使 input 成为 fresh input。本路径以 app_type="claude" 记账（calculator
    // 不再扣减），若不减则缓存会被计入 input 与各 cache 桶两次。三桶互斥，恒等：
    // input + cache_read + cache_creation == prompt_tokens（inclusive 上游）。
    // 与流式 build_anthropic_usage_json (#2774) 及 transform_gemini 的 saturating_sub 对称。
    // 最终 cache_read/cache_creation：直传字段优先于 OpenAI nested details。
    // 每环要求「存在且非 0」：显式 0 按未上报处理继续向后找（#8041：部分中转把
    // 靠前字段硬编码为桩 0，真值只在低顺位字段），DeepSeek 文档化命中字段末位兜底。
    fn provided_nonzero(value: Option<&Value>) -> Option<u64> {
        value.and_then(Value::as_u64).filter(|tokens| *tokens > 0)
    }
    let cached = provided_nonzero(usage.get("cache_read_input_tokens"))
        .or_else(|| provided_nonzero(usage.pointer("/prompt_tokens_details/cached_tokens")))
        .or_else(|| provided_nonzero(usage.get("prompt_cache_hit_tokens")))
        .unwrap_or(0);
    let cache_creation = usage
        .get("cache_creation_input_tokens")
        .and_then(|v| v.as_u64())
        .or_else(|| {
            usage
                .pointer("/prompt_tokens_details/cache_write_tokens")
                .or_else(|| usage.pointer("/input_tokens_details/cache_write_tokens"))
                .and_then(|v| v.as_u64())
        })
        .unwrap_or(0);
    let input_tokens = usage
        .get("prompt_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .saturating_sub(cached)
        .saturating_sub(cache_creation) as u32;
    let output_tokens = usage
        .get("completion_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;

    let mut usage_json = json!({
        "input_tokens": input_tokens,
        "output_tokens": output_tokens
    });

    if cached > 0 {
        usage_json["cache_read_input_tokens"] = json!(cached);
    }
    if cache_creation > 0 {
        usage_json["cache_creation_input_tokens"] = json!(cache_creation);
    }

    let result = json!({
        "id": body.get("id").and_then(|i| i.as_str()).unwrap_or(""),
        "type": "message",
        "role": "assistant",
        "content": content,
        "model": body.get("model").and_then(|m| m.as_str()).unwrap_or(""),
        "stop_reason": stop_reason,
        "stop_sequence": null,
        "usage": usage_json
    });

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_anthropic_to_openai_simple() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["model"], "claude-3-opus");
        assert_eq!(result["max_tokens"], 1024);
        assert_eq!(result["messages"][0]["role"], "user");
        assert_eq!(result["messages"][0]["content"], "Hello");
    }

    #[test]
    fn test_anthropic_to_openai_with_system() {
        let input = json!({
            "model": "claude-3-sonnet",
            "max_tokens": 1024,
            "system": "You are a helpful assistant.",
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["messages"][0]["role"], "system");
        assert_eq!(
            result["messages"][0]["content"],
            "You are a helpful assistant."
        );
        assert_eq!(result["messages"][1]["role"], "user");
    }

    #[test]
    fn test_anthropic_to_openai_strips_leading_billing_header_from_system_string() {
        let input = json!({
            "model": "claude-3-sonnet",
            "max_tokens": 1024,
            "system": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\n\nYou are a helpful assistant.",
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["messages"][0]["role"], "system");
        assert_eq!(
            result["messages"][0]["content"],
            "You are a helpful assistant."
        );
        assert_eq!(result["messages"][1]["role"], "user");
    }

    #[test]
    fn test_anthropic_to_openai_strips_billing_header_from_system_array_parts() {
        let input = json!({
            "model": "claude-3-sonnet",
            "max_tokens": 1024,
            "system": [
                {"type": "text", "text": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\n"},
                {"type": "text", "text": "Stable prompt"}
            ],
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["messages"][0]["role"], "system");
        assert_eq!(result["messages"][0]["content"], "Stable prompt");
        assert_eq!(result["messages"][1]["role"], "user");
    }

    #[test]
    fn test_anthropic_to_openai_preserves_prompt_after_billing_header_in_same_part() {
        let input = json!({
            "model": "claude-3-sonnet",
            "max_tokens": 1024,
            "system": [
                {"type": "text", "text": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\n\nStable prompt part 1"},
                {"type": "text", "text": "Stable prompt part 2"}
            ],
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["messages"][0]["role"], "system");
        assert_eq!(
            result["messages"][0]["content"],
            "Stable prompt part 1\nStable prompt part 2"
        );
        assert_eq!(result["messages"][1]["role"], "user");
    }

    #[test]
    fn test_anthropic_to_openai_keeps_non_leading_billing_header_text() {
        let input = json!({
            "model": "claude-3-sonnet",
            "max_tokens": 1024,
            "system": "Keep this literal:\nx-anthropic-billing-header: example",
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["messages"][0]["role"], "system");
        assert_eq!(
            result["messages"][0]["content"],
            "Keep this literal:\nx-anthropic-billing-header: example"
        );
    }

    #[test]
    fn test_anthropic_to_openai_with_tools() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": "What's the weather?"}],
            "tools": [{
                "name": "get_weather",
                "description": "Get weather info",
                "input_schema": {"type": "object", "properties": {"location": {"type": "string"}}}
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["tools"][0]["type"], "function");
        assert_eq!(result["tools"][0]["function"]["name"], "get_weather");
        assert_eq!(
            result["tools"][0]["function"]["parameters"]["type"],
            json!("object")
        );
        assert_eq!(
            result["tools"][0]["function"]["parameters"]["properties"]["location"]["type"],
            json!("string")
        );
    }

    #[test]
    fn test_anthropic_to_openai_defaults_missing_tool_schema_type() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": "What's the weather?"}],
            "tools": [{
                "name": "get_weather",
                "description": "Get weather info",
                "input_schema": {"properties": {"location": {"type": "string"}}}
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let parameters = &result["tools"][0]["function"]["parameters"];
        assert_eq!(parameters["type"], json!("object"));
        assert_eq!(
            parameters["properties"]["location"]["type"],
            json!("string")
        );
    }

    #[test]
    fn test_anthropic_to_openai_defaults_empty_tool_schema() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": "Do work"}],
            "tools": [{"name": "do_work", "input_schema": {}}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let parameters = &result["tools"][0]["function"]["parameters"];
        assert_eq!(parameters, &json!({"type": "object", "properties": {}}));
    }

    #[test]
    fn test_clean_schema_only_defaults_root_to_object() {
        let schema = json!({
            "properties": {
                "nullable_value": {
                    "anyOf": [{"type": "string"}, {"type": "null"}]
                },
                "list": {
                    "items": {"type": "string"}
                }
            }
        });

        let result = clean_schema(schema);
        assert_eq!(result["type"], json!("object"));
        assert_eq!(
            result["properties"]["nullable_value"],
            json!({"anyOf": [{"type": "string"}, {"type": "null"}]})
        );
        assert_eq!(
            result["properties"]["list"],
            json!({"items": {"type": "string"}})
        );
    }

    #[test]
    fn test_anthropic_to_openai_strips_cache_control_from_merged_system() {
        let input = json!({
            "model": "claude-3-sonnet",
            "max_tokens": 1024,
            "system": [
                {"type": "text", "text": "You are Claude Code.", "cache_control": {"type": "ephemeral"}},
                {"type": "text", "text": "Be concise.", "cache_control": {"type": "ephemeral"}}
            ],
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["messages"].as_array().unwrap().len(), 2);
        assert_eq!(result["messages"][0]["role"], "system");
        assert_eq!(
            result["messages"][0]["content"],
            "You are Claude Code.\nBe concise."
        );
        assert!(result["messages"][0].get("cache_control").is_none());
        assert_eq!(result["messages"][1]["role"], "user");
    }

    #[test]
    fn test_anthropic_to_openai_strips_cache_control_from_mixed_system() {
        let input = json!({
            "model": "claude-3-sonnet",
            "max_tokens": 1024,
            "system": [
                {"type": "text", "text": "You are Claude Code.", "cache_control": {"type": "ephemeral"}},
                {"type": "text", "text": "Be concise."}
            ],
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["messages"][0]["role"], "system");
        assert_eq!(
            result["messages"][0]["content"],
            "You are Claude Code.\nBe concise."
        );
        assert!(result["messages"][0].get("cache_control").is_none());
    }

    #[test]
    fn demote_mid_conversation_system_keeps_leading_run_and_tool_adjacency() {
        let mut result = json!({
            "messages": [
                {"role": "system", "content": "head"},
                {"role": "system", "content": "env"},
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "a", "type": "function", "function": {"name": "f", "arguments": "{}"}},
                    {"id": "b", "type": "function", "function": {"name": "f", "arguments": "{}"}}
                ]},
                {"role": "system", "content": "between"},
                {"role": "tool", "tool_call_id": "a", "content": "1"},
                {"role": "system", "content": ""},
                {"role": "tool", "tool_call_id": "b", "content": "2"},
                {"role": "user", "content": "next"},
                {"role": "system", "content": [{"type": "text", "text": "tail"}]}
            ]
        });

        demote_mid_conversation_system_messages(&mut result);

        assert_eq!(
            result["messages"],
            json!([
                {"role": "system", "content": "head"},
                {"role": "system", "content": "env"},
                {"role": "user", "content": "q"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "a", "type": "function", "function": {"name": "f", "arguments": "{}"}},
                    {"id": "b", "type": "function", "function": {"name": "f", "arguments": "{}"}}
                ]},
                {"role": "tool", "tool_call_id": "a", "content": "1"},
                {"role": "tool", "tool_call_id": "b", "content": "2"},
                {"role": "user", "content": "between"},
                {"role": "user", "content": "next"},
                {"role": "user", "content": [{"type": "text", "text": "tail"}]}
            ])
        );
    }

    #[test]
    fn demote_mid_conversation_system_is_append_only_across_turns() {
        let turn = |extra: Vec<Value>| {
            let mut messages = vec![
                json!({"role": "system", "content": "head"}),
                json!({"role": "user", "content": "q"}),
                json!({"role": "assistant", "content": null, "tool_calls": [
                    {"id": "a", "type": "function", "function": {"name": "f", "arguments": "{}"}}
                ]}),
                json!({"role": "system", "content": "budget 1"}),
                json!({"role": "tool", "tool_call_id": "a", "content": "1"}),
            ];
            messages.extend(extra);
            let mut result = json!({ "messages": messages });
            demote_mid_conversation_system_messages(&mut result);
            result["messages"].as_array().unwrap().clone()
        };

        let first = turn(vec![]);
        let second = turn(vec![
            json!({"role": "assistant", "content": "done"}),
            json!({"role": "system", "content": "budget 2"}),
        ]);
        assert_eq!(&second[..first.len()], &first[..]);

        // Requests without a later system message are left untouched.
        let mut plain = json!({"messages": [
            {"role": "system", "content": "head"},
            {"role": "user", "content": "q"}
        ]});
        let before = plain.clone();
        demote_mid_conversation_system_messages(&mut plain);
        assert_eq!(plain, before);
    }

    #[test]
    fn test_anthropic_to_openai_preserves_mid_conversation_system_in_place() {
        // Claude Code 会在对话中间注入 system 消息（如 <total_tokens>），
        // 必须保持原位，不合并不上提，否则破坏前缀缓存。
        let input = json!({
            "model": "claude-3-sonnet",
            "max_tokens": 1024,
            "system": "You are Claude Code.",
            "messages": [
                {"role": "user", "content": "Hello"},
                {"role": "assistant", "content": "Hi there!"},
                {"role": "system", "content": "<total_tokens>14963538 tokens left</total_tokens>"},
                {"role": "user", "content": "Continue"}
            ]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let messages = result["messages"].as_array().unwrap();

        // 顶层 system 在最前面
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "You are Claude Code.");

        // 中途 system 保持原位（第 3 条，index=3），不被合并或上提
        assert_eq!(messages[3]["role"], "system");
        assert_eq!(
            messages[3]["content"],
            "<total_tokens>14963538 tokens left</total_tokens>"
        );

        // 总共 5 条消息，没有合并
        assert_eq!(messages.len(), 5);
    }

    #[test]
    fn test_anthropic_to_openai_strips_cache_control_from_conflicting_system() {
        let input = json!({
            "model": "claude-3-sonnet",
            "max_tokens": 1024,
            "system": [
                {"type": "text", "text": "You are Claude Code.", "cache_control": {"type": "ephemeral"}},
                {"type": "text", "text": "Be concise.", "cache_control": {"type": "ephemeral", "ttl": "5m"}}
            ],
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["messages"][0]["role"], "system");
        assert_eq!(
            result["messages"][0]["content"],
            "You are Claude Code.\nBe concise."
        );
        assert!(result["messages"][0].get("cache_control").is_none());
    }

    #[test]
    fn test_anthropic_to_openai_tool_use() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "messages": [{
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "Let me check"},
                    {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let msg = &result["messages"][0];
        assert_eq!(msg["role"], "assistant");
        assert!(msg.get("tool_calls").is_some());
        assert_eq!(msg["tool_calls"][0]["id"], "call_123");
        assert!(msg.get("reasoning_content").is_none());
    }

    #[test]
    fn test_anthropic_to_openai_tool_use_preserves_reasoning_content() {
        let input = json!({
            "model": "deepseek-v4-flash",
            "max_tokens": 1024,
            "messages": [{
                "role": "assistant",
                "content": [
                    {"type": "thinking", "thinking": "I should call the tool."},
                    {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, true).unwrap();
        let msg = &result["messages"][0];
        assert_eq!(msg["role"], "assistant");
        assert_eq!(msg["reasoning_content"], "I should call the tool.");
        assert!(msg.get("tool_calls").is_some());
        assert_eq!(msg["tool_calls"][0]["id"], "call_123");
    }

    #[test]
    fn test_anthropic_to_openai_tool_use_injects_placeholder_reasoning_content_when_missing() {
        let input = json!({
            "model": "deepseek-v4-flash",
            "max_tokens": 1024,
            "messages": [{
                "role": "assistant",
                "content": [
                    {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, true).unwrap();
        let msg = &result["messages"][0];
        assert_eq!(msg["role"], "assistant");
        assert_eq!(msg["reasoning_content"], "tool call");
        assert!(msg.get("tool_calls").is_some());
        assert_eq!(msg["tool_calls"][0]["id"], "call_123");
    }

    #[test]
    fn test_anthropic_to_openai_omits_missing_tool_description() {
        let input = json!({
            "model": "claude-opus-5",
            "max_tokens": 50,
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [
                {"name": "Bash", "description": "Run a bash command",
                 "input_schema": {"type": "object"}},
                {"name": "NoDesc",
                 "input_schema": {"type": "object"}},
                {"type": "web_search_20250305", "name": "web_search", "max_uses": 8}
            ]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let tools = result["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 3);
        // 带 description 的工具原样保留
        assert_eq!(
            tools[0]["function"]["description"],
            json!("Run a bash command")
        );
        // 缺 description 的自定义工具与 hosted 工具：省略字段，而不是序列化成 null
        assert!(tools[1]["function"].get("description").is_none());
        assert!(tools[2]["function"].get("description").is_none());
        assert!(tools[1]["function"].get("parameters").is_some());
    }

    #[test]
    fn test_anthropic_to_openai_tool_use_uses_redacted_thinking_placeholder() {
        let input = json!({
            "model": "mimo-v2.5-pro",
            "max_tokens": 1024,
            "messages": [{
                "role": "assistant",
                "content": [
                    {"type": "redacted_thinking", "data": "opaque"},
                    {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, true).unwrap();
        let msg = &result["messages"][0];
        assert_eq!(msg["reasoning_content"], "[redacted thinking]");
        assert_eq!(msg["tool_calls"][0]["id"], "call_123");
    }

    #[test]
    fn test_anthropic_to_openai_does_not_emit_reasoning_content_by_default() {
        let input = json!({
            "model": "gpt-5.4",
            "max_tokens": 1024,
            "messages": [{
                "role": "assistant",
                "content": [
                    {"type": "thinking", "thinking": "I should call the tool."},
                    {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let msg = &result["messages"][0];
        assert_eq!(msg["role"], "assistant");
        assert!(msg.get("tool_calls").is_some());
        assert!(msg.get("reasoning_content").is_none());
    }

    #[test]
    fn test_anthropic_to_openai_skips_thinking_only_message() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "messages": [{
                "role": "assistant",
                "content": [
                    {"type": "thinking", "thinking": "No visible content yet."}
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["messages"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn test_anthropic_to_openai_tool_result() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "tool_result", "tool_use_id": "call_123", "content": "Sunny, 25°C"}
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let msg = &result["messages"][0];
        assert_eq!(msg["role"], "tool");
        assert_eq!(msg["tool_call_id"], "call_123");
        assert_eq!(msg["content"], "Sunny, 25°C");
    }

    #[test]
    fn test_anthropic_to_openai_no_media_tool_results_keep_legacy_representation() {
        let raw_json_string = "{ \"status\": \"ok\", \"count\": 2 }";
        let input = json!({
            "model": "claude-3-opus",
            "messages": [{
                "role": "user",
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "call_string",
                        "content": raw_json_string
                    },
                    {
                        "type": "tool_result",
                        "tool_use_id": "call_array",
                        "content": [{"type": "text", "text": "plain"}]
                    }
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let messages = result["messages"].as_array().unwrap();

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["content"], raw_json_string);
        assert_eq!(
            messages[1]["content"],
            canonical_json_string(&json!([{"type": "text", "text": "plain"}]))
        );
    }

    #[test]
    fn test_anthropic_to_openai_moves_tool_result_image_to_user_message() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "messages": [{
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "call_image",
                    "content": [
                        {"type": "text", "text": "caption"},
                        {
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": "image/png",
                                "data": "CLAUDE_CHAT_IMAGE_SENTINEL"
                            },
                            "cache_control": {"type": "ephemeral"},
                            "prompt_cache_breakpoint": true
                        }
                    ]
                }]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let messages = result["messages"].as_array().unwrap();

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "tool");
        assert_eq!(messages[0]["tool_call_id"], "call_image");
        assert!(messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("tool result media moved"));
        assert!(!messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("CLAUDE_CHAT_IMAGE_SENTINEL"));
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(
            messages[1]["content"][0]["text"],
            "[cc-switch: media output of tool call call_image]"
        );
        assert_eq!(messages[1]["content"][1]["type"], "image_url");
        assert!(messages[1]["content"][1].get("cache_control").is_none());
        assert!(messages[1]["content"][1]
            .get("prompt_cache_breakpoint")
            .is_none());
        assert_eq!(
            messages[1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,CLAUDE_CHAT_IMAGE_SENTINEL"
        );
    }

    #[test]
    fn test_anthropic_to_openai_batches_parallel_tool_result_media() {
        let input = json!({
            "model": "claude-3-opus",
            "messages": [{
                "role": "user",
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "call_1",
                        "content": [{
                            "type": "image",
                            "source": {"type": "base64", "media_type": "image/png", "data": "ONE"}
                        }]
                    },
                    {
                        "type": "tool_result",
                        "tool_use_id": "call_2",
                        "content": [{
                            "type": "image",
                            "source": {"type": "base64", "media_type": "image/jpeg", "data": "TWO"}
                        }]
                    }
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let messages = result["messages"].as_array().unwrap();

        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0]["role"], "tool");
        assert_eq!(messages[1]["role"], "tool");
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(messages[2]["content"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn test_anthropic_to_openai_keeps_text_document_body() {
        // Claude Code sends attached text files as text documents (#10327).
        let input = json!({
            "model": "claude-3-opus",
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "document", "title": "app.log", "source": {
                        "type": "text", "media_type": "text/plain", "data": "boot ok"
                    }},
                    {"type": "text", "text": "Read the log."}
                ]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        let content = result["messages"][0]["content"].as_array().unwrap();
        assert_eq!(
            content[0],
            json!({"type": "text", "text": "<document title=\"app.log\">\nboot ok\n</document>"})
        );
        assert_eq!(content[1]["text"], "Read the log.");
    }

    #[test]
    fn test_anthropic_to_openai_maps_remote_image_source() {
        let input = json!({
            "model": "claude-3-opus",
            "messages": [{
                "role": "user",
                "content": [{
                    "type": "image",
                    "source": {
                        "type": "url",
                        "url": "https://example.com/image.png"
                    },
                    "cache_control": {"type": "ephemeral"},
                    "prompt_cache_breakpoint": true
                }]
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(
            result["messages"][0]["content"][0]["image_url"]["url"],
            "https://example.com/image.png"
        );
        assert!(result["messages"][0]["content"][0]
            .get("cache_control")
            .is_none());
        assert!(result["messages"][0]["content"][0]
            .get("prompt_cache_breakpoint")
            .is_none());
    }

    #[test]
    fn test_openai_to_anthropic_simple() {
        let input = json!({
            "id": "chatcmpl-123",
            "object": "chat.completion",
            "created": 1234567890,
            "model": "gpt-4",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Hello!"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        });

        let result = openai_to_anthropic(input).unwrap();
        assert_eq!(result["id"], "chatcmpl-123");
        assert_eq!(result["type"], "message");
        assert_eq!(result["content"][0]["type"], "text");
        assert_eq!(result["content"][0]["text"], "Hello!");
        assert_eq!(result["stop_reason"], "end_turn");
        assert_eq!(result["usage"]["input_tokens"], 10);
        assert_eq!(result["usage"]["output_tokens"], 5);
    }

    #[test]
    fn test_openai_to_anthropic_unwraps_data_envelope() {
        // #5658：ClinePass 把非流式 Chat 响应包在 data 里
        let input = json!({
            "success": true,
            "data": {
                "id": "chatcmpl-wrapped",
                "object": "chat.completion",
                "model": "cline-pass/deepseek-v4.1-flash",
                "choices": [{
                    "message": {"role": "assistant", "content": "OK"},
                    "finish_reason": "stop"
                }],
                "usage": {"prompt_tokens": 12, "completion_tokens": 1, "total_tokens": 13}
            }
        });

        let result = openai_to_anthropic(input).unwrap();
        assert_eq!(result["id"], "chatcmpl-wrapped");
        assert_eq!(result["model"], "cline-pass/deepseek-v4.1-flash");
        assert_eq!(result["content"][0]["text"], "OK");
        assert_eq!(result["stop_reason"], "end_turn");
        assert_eq!(result["usage"]["input_tokens"], 12);
        assert_eq!(result["usage"]["output_tokens"], 1);
    }

    #[test]
    fn test_unwrap_chat_completion_envelope_prefers_top_level_fields() {
        let input = json!({
            "id": "top-id",
            "usage": null,
            "choices": null,
            "data": {
                "id": "inner-id",
                "model": "inner-model",
                "choices": [{"message": {"role": "assistant", "content": "x"}}],
                "usage": {"prompt_tokens": 3, "completion_tokens": 2}
            }
        });

        let result = unwrap_chat_completion_envelope(input);
        assert_eq!(result["id"], "top-id");
        assert_eq!(result["model"], "inner-model");
        assert_eq!(result["usage"]["prompt_tokens"], 3);
        assert!(result["choices"].is_array());
        assert!(result.get("data").is_none());
    }

    #[test]
    fn test_unwrap_chat_completion_envelope_leaves_other_shapes_alone() {
        // 顶层已有 choices 的标准响应、data 里没有 choices 的响应都原样返回
        let standard = json!({
            "id": "chatcmpl-1",
            "choices": [{"message": {"role": "assistant", "content": "hi"}}],
            "data": {"choices": [{"message": {"role": "assistant", "content": "other"}}]}
        });
        assert_eq!(unwrap_chat_completion_envelope(standard.clone()), standard);

        let unrelated = json!({"data": {"text": "no choices"}});
        assert_eq!(
            unwrap_chat_completion_envelope(unrelated.clone()),
            unrelated
        );
        assert!(openai_to_anthropic(unrelated).is_err());
    }

    fn chat_response_with_content(content: Value) -> Value {
        json!({
            "id": "chatcmpl-think",
            "object": "chat.completion",
            "model": "deepseek-v4.1-flash",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": content},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        })
    }

    #[test]
    fn test_openai_to_anthropic_splits_leading_inline_think_block() {
        // #7722：上游把思考内联进 content 开头，两种标签都要拆成 thinking 块
        for content in [
            "<thinking>tool call</thinking>\n日志很大。",
            "<think>tool call</think>\n\n日志很大。",
        ] {
            let result = openai_to_anthropic(chat_response_with_content(json!(content))).unwrap();
            assert_eq!(
                result["content"],
                json!([
                    {"type": "thinking", "thinking": "tool call"},
                    {"type": "text", "text": "日志很大。"}
                ]),
                "content {content:?}"
            );
        }
    }

    #[test]
    fn test_openai_to_anthropic_splits_inline_think_in_first_text_part_only() {
        let result = openai_to_anthropic(chat_response_with_content(json!([
            {"type": "text", "text": "<think>plan</think>answer"},
            {"type": "text", "text": "<think>kept</think>"}
        ])))
        .unwrap();
        assert_eq!(
            result["content"],
            json!([
                {"type": "thinking", "thinking": "plan"},
                {"type": "text", "text": "answer"},
                {"type": "text", "text": "<think>kept</think>"}
            ])
        );
    }

    #[test]
    fn test_openai_to_anthropic_keeps_text_that_is_not_a_leading_think_block() {
        // 未闭合的块、正文中途出现的标签都原样保留
        for content in ["<think>unclosed", "see the <thinking>x</thinking> tag"] {
            let result = openai_to_anthropic(chat_response_with_content(json!(content))).unwrap();
            assert_eq!(
                result["content"],
                json!([{"type": "text", "text": content}]),
                "content {content:?}"
            );
        }
    }

    #[test]
    fn test_openai_to_anthropic_preserves_id_for_usage_dedup() {
        let input = json!({
            "id": "chatcmpl-claude-compatible",
            "object": "chat.completion",
            "model": "claude-sonnet-4-5",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Hello!"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        });

        let result = openai_to_anthropic(input).unwrap();
        let usage = crate::proxy::usage::parser::TokenUsage::from_claude_response(&result)
            .expect("converted Anthropic response should parse usage");

        assert_eq!(
            usage.message_id.as_deref(),
            Some("chatcmpl-claude-compatible")
        );
        assert_eq!(
            usage.dedup_request_id(None),
            "session:chatcmpl-claude-compatible"
        );
    }

    #[test]
    fn test_openai_to_anthropic_with_tool_calls() {
        let input = json!({
            "id": "chatcmpl-123",
            "object": "chat.completion",
            "created": 1234567890,
            "model": "gpt-4",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_123",
                        "type": "function",
                        "function": {"name": "get_weather", "arguments": "{\"location\": \"Tokyo\"}"}
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": {
                "prompt_tokens": 10,
                "completion_tokens": 5,
                "total_tokens": 15,
                "prompt_tokens_details": {"cached_tokens": 4}
            }
        });

        let result = openai_to_anthropic(input).unwrap();
        assert_eq!(result["content"][0]["type"], "tool_use");
        assert_eq!(result["content"][0]["id"], "call_123");
        assert_eq!(result["content"][0]["name"], "get_weather");
        assert_eq!(result["content"][0]["input"]["location"], "Tokyo");
        assert_eq!(result["stop_reason"], "tool_use");
        assert_eq!(
            result["usage"],
            json!({"input_tokens": 6, "output_tokens": 5, "cache_read_input_tokens": 4})
        );
    }

    #[test]
    fn test_copilot_reasoning_text_becomes_thinking_and_is_not_replayed() {
        // #11071：Copilot 的思考在 message.reasoning_text；下一轮带回来时不能多发字段。
        let response = openai_to_anthropic(json!({
            "id": "chatcmpl_copilot",
            "model": "gemini-4-neon",
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "reasoning_text": "Check the config first.",
                    "reasoning_opaque": "opaque-signature",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {"name": "read", "arguments": "{}"}
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        }))
        .unwrap();
        assert_eq!(
            response["content"][0],
            json!({"type": "thinking", "thinking": "Check the config first."})
        );
        assert_eq!(response["content"][1]["type"], "tool_use");

        let replayed = anthropic_to_openai_with_reasoning_content(
            json!({
                "model": "gemini-4-neon",
                "max_tokens": 1024,
                "messages": [{"role": "assistant", "content": response["content"]}]
            }),
            false,
        )
        .unwrap();
        let message = replayed["messages"][0].as_object().unwrap();
        assert!(message.contains_key("tool_calls"));
        assert!(message.keys().all(|key| !key.starts_with("reasoning")));
        assert!(!replayed.to_string().contains("Check the config first."));
    }

    #[test]
    fn test_deepseek_reasoning_content_round_trips_for_tool_calls() {
        let upstream_response = json!({
            "id": "chatcmpl-deepseek",
            "object": "chat.completion",
            "created": 1234567890,
            "model": "deepseek-v4-flash",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "reasoning_content": "Need the current date before calling weather.",
                    "content": "Let me check the date first.",
                    "tool_calls": [{
                        "id": "call_date",
                        "type": "function",
                        "function": {"name": "get_date", "arguments": "{}"}
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        });

        let anthropic_response = openai_to_anthropic(upstream_response).unwrap();
        assert_eq!(anthropic_response["content"][0]["type"], "thinking");
        assert_eq!(
            anthropic_response["content"][0]["thinking"],
            "Need the current date before calling weather."
        );
        assert_eq!(anthropic_response["content"][1]["type"], "text");
        assert_eq!(anthropic_response["content"][2]["type"], "tool_use");
        assert_eq!(anthropic_response["content"][2]["id"], "call_date");

        let follow_up_request = json!({
            "model": "deepseek-v4-flash",
            "max_tokens": 1024,
            "messages": [{
                "role": "assistant",
                "content": anthropic_response["content"].clone()
            }]
        });
        let replayed = anthropic_to_openai_with_reasoning_content(follow_up_request, true).unwrap();
        let msg = &replayed["messages"][0];

        assert_eq!(
            msg["reasoning_content"],
            "Need the current date before calling weather."
        );
        assert_eq!(msg["tool_calls"][0]["id"], "call_date");
        assert_eq!(msg["tool_calls"][0]["function"]["name"], "get_date");
    }

    #[test]
    fn test_model_passthrough() {
        // 格式转换层只做结构转换，模型映射由上游 proxy::model_mapper 处理
        let input = json!({
            "model": "gpt-4o",
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["model"], "gpt-4o");
    }

    #[test]
    fn test_anthropic_to_openai_does_not_inject_prompt_cache_key() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert!(result.get("prompt_cache_key").is_none());
    }

    #[test]
    fn test_anthropic_to_openai_strips_all_cache_control() {
        let input = json!({
            "model": "claude-3-opus",
            "max_tokens": 1024,
            "system": [
                {"type": "text", "text": "System prompt", "cache_control": {"type": "ephemeral"}}
            ],
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": "Hello", "cache_control": {"type": "ephemeral", "ttl": "5m"}}
                ]
            }],
            "tools": [{
                "name": "get_weather",
                "description": "Get weather",
                "input_schema": {"type": "object"},
                "cache_control": {"type": "ephemeral"}
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        // System message: no cache_control
        assert!(result["messages"][0].get("cache_control").is_none());
        // User message: content simplified to string (no cache_control → flat string)
        assert_eq!(result["messages"][1]["content"], "Hello");
        // Tool: no cache_control
        assert!(result["tools"][0].get("cache_control").is_none());
    }

    /// 精确复现 Issue #3805 报告的 400 错误场景:
    /// GLM/Qwen 等严格校验模型拒绝 cache_control 和 content 数组格式
    #[test]
    fn test_regression_gh3805_no_cache_control_leak_to_openai() {
        let input = json!({
            "model": "glm-5.1",
            "max_tokens": 1024,
            "system": [
                {"type": "text", "text": "You are helpful.", "cache_control": {"type": "ephemeral"}}
            ],
            "messages": [
                {"role": "user", "content": [
                    {"type": "text", "text": "Hello", "cache_control": {"type": "ephemeral"}}
                ]}
            ],
            "tools": [{
                "name": "search",
                "description": "Search the web",
                "input_schema": {"type": "object"},
                "cache_control": {"type": "ephemeral"}
            }]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();

        // 验证: messages 中不存在 cache_control
        for (i, msg) in result["messages"].as_array().unwrap().iter().enumerate() {
            assert!(
                msg.get("cache_control").is_none(),
                "messages[{i}] must not have cache_control"
            );
        }

        // 验证: content 中没有 cache_control
        for (i, msg) in result["messages"].as_array().unwrap().iter().enumerate() {
            if let Some(content) = msg.get("content") {
                assert!(
                    !content.is_array()
                        || content
                            .as_array()
                            .unwrap()
                            .iter()
                            .all(|part| part.get("cache_control").is_none()),
                    "messages[{i}] content parts must not have cache_control"
                );
            }
        }

        // 验证: system content 为纯字符串格式（不是数组）
        let sys_msg = &result["messages"][0];
        assert_eq!(sys_msg["role"], "system");
        assert!(
            sys_msg["content"].is_string(),
            "system content must be string, got: {}",
            sys_msg["content"]
        );

        // 验证: user content 为纯字符串格式（不是数组）
        let user_msg = &result["messages"][1];
        assert_eq!(user_msg["role"], "user");
        assert!(
            user_msg["content"].is_string(),
            "user content must be string, got: {}",
            user_msg["content"]
        );

        // 验证: tools 中不存在 cache_control
        if let Some(tools) = result["tools"].as_array() {
            for (i, tool) in tools.iter().enumerate() {
                assert!(
                    tool.get("cache_control").is_none(),
                    "tools[{i}] must not have cache_control"
                );
            }
        }
    }

    #[test]
    fn test_openai_to_anthropic_with_cache_tokens() {
        let input = json!({
            "id": "chatcmpl-123",
            "model": "gpt-4",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Hello!"},
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 50,
                "prompt_tokens_details": {
                    "cached_tokens": 80
                }
            }
        });

        let result = openai_to_anthropic(input).unwrap();
        // prompt_tokens(100) 含 cached(80)，转换后 input 应为 fresh = 100 - 80 = 20
        assert_eq!(result["usage"]["input_tokens"], 20);
        assert_eq!(result["usage"]["output_tokens"], 50);
        assert_eq!(result["usage"]["cache_read_input_tokens"], 80);
    }

    #[test]
    fn test_openai_to_anthropic_with_direct_cache_fields() {
        let input = json!({
            "id": "chatcmpl-123",
            "model": "gpt-4",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Hello!"},
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 50,
                "cache_read_input_tokens": 60,
                "cache_creation_input_tokens": 20
            }
        });

        let result = openai_to_anthropic(input).unwrap();
        // cache_read(60)+cache_creation(20) 均从 prompt(100) 扣除，fresh = 100 - 60 - 20 = 20
        // 守恒：input(20) + cache_read(60) + cache_creation(20) == prompt(100)
        assert_eq!(result["usage"]["input_tokens"], 20);
        assert_eq!(result["usage"]["cache_read_input_tokens"], 60);
        assert_eq!(result["usage"]["cache_creation_input_tokens"], 20);
    }

    #[test]
    fn test_openai_to_anthropic_clamps_input_when_cache_exceeds_prompt() {
        // prompt(100) < cache_read(60)+cache_creation(50)=110：saturating 钳到 0，防下溢。
        // 钉桩：阻止未来把 saturating_sub 误改成普通减法(debug panic / release wrap)。
        let input = json!({
            "id": "chatcmpl-uf",
            "model": "gpt-4",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "x"},
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 10,
                "cache_read_input_tokens": 60,
                "cache_creation_input_tokens": 50
            }
        });
        let result = openai_to_anthropic(input).unwrap();
        assert_eq!(result["usage"]["input_tokens"], 0);
        assert_eq!(result["usage"]["cache_read_input_tokens"], 60);
        assert_eq!(result["usage"]["cache_creation_input_tokens"], 50);
    }

    #[test]
    fn test_openai_to_anthropic_stub_zero_cache_read_falls_through_to_deepseek_hit_tokens() {
        // #8041 报告者 payload：显式 0 的 cache_read_input_tokens 按「未上报」处理
        // 继续向后找（与 usage/parser.rs、流式 extract_cache_read_tokens 同规则），
        // 真值在末位兜底 prompt_cache_hit_tokens；fresh input = 6650 - 6400 = 250。
        let input = json!({
            "id": "chatcmpl-stub0",
            "model": "gpt-4",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Hello!"},
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": 6650,
                "completion_tokens": 16,
                "cache_read_input_tokens": 0,
                "prompt_cache_hit_tokens": 6400
            }
        });

        let result = openai_to_anthropic(input).unwrap();
        assert_eq!(result["usage"]["cache_read_input_tokens"], 6400);
        assert_eq!(result["usage"]["input_tokens"], 250);
    }

    #[test]
    fn test_openai_to_anthropic_finish_reason_content_filter_maps_end_turn() {
        let input = json!({
            "id": "chatcmpl-123",
            "model": "gpt-4",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "Blocked"},
                "finish_reason": "content_filter"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 1}
        });

        let result = openai_to_anthropic(input).unwrap();
        assert_eq!(result["stop_reason"], "end_turn");
    }

    #[test]
    fn test_openai_to_anthropic_with_legacy_function_call() {
        let input = json!({
            "id": "chatcmpl-123",
            "model": "gpt-4",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": null,
                    "function_call": {
                        "name": "get_weather",
                        "arguments": "{\"location\":\"Tokyo\"}"
                    }
                },
                "finish_reason": "function_call"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5}
        });

        let result = openai_to_anthropic(input).unwrap();
        assert_eq!(result["content"][0]["type"], "tool_use");
        assert_eq!(result["content"][0]["name"], "get_weather");
        assert_eq!(result["content"][0]["input"]["location"], "Tokyo");
        assert_eq!(result["stop_reason"], "tool_use");
    }

    #[test]
    fn test_openai_to_anthropic_with_content_parts_and_refusal() {
        let input = json!({
            "id": "chatcmpl-123",
            "model": "gpt-4",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": [
                        {"type": "text", "text": "Hello"},
                        {"type": "refusal", "refusal": "I can't do that"}
                    ]
                },
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5}
        });

        let result = openai_to_anthropic(input).unwrap();
        assert_eq!(result["content"][0]["type"], "text");
        assert_eq!(result["content"][0]["text"], "Hello");
        assert_eq!(result["content"][1]["type"], "text");
        assert_eq!(result["content"][1]["text"], "I can't do that");
    }

    #[test]
    fn test_openai_to_anthropic_with_mistral_thinking_chunks() {
        // #9902：Mistral 开思考后 content 是 thinking / text 分段数组
        let input = json!({
            "id": "chatcmpl-mistral",
            "model": "mistral-large-4",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": [
                        {"type": "thinking", "thinking": [{"type": "text", "text": "We "}, {"type": "text", "text": "add"}]},
                        {"type": "text", "text": "391"}
                    ]
                },
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5}
        });

        let result = openai_to_anthropic(input).unwrap();
        assert_eq!(result["content"][0]["type"], "thinking");
        assert_eq!(result["content"][0]["thinking"], "We add");
        assert_eq!(result["content"][1]["type"], "text");
        assert_eq!(result["content"][1]["text"], "391");
        assert_eq!(result["content"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn test_is_openai_o_series() {
        assert!(is_openai_o_series("o1"));
        assert!(is_openai_o_series("o1-preview"));
        assert!(is_openai_o_series("o1-mini"));
        assert!(is_openai_o_series("o3"));
        assert!(is_openai_o_series("o3-mini"));
        assert!(is_openai_o_series("o4-mini"));
        assert!(!is_openai_o_series("gpt-4o"));
        assert!(!is_openai_o_series("openai-gpt"));
        assert!(!is_openai_o_series("o"));
        assert!(!is_openai_o_series(""));
    }

    #[test]
    fn test_supports_reasoning_effort() {
        assert!(supports_reasoning_effort("o1"));
        assert!(supports_reasoning_effort("o3-mini"));
        assert!(supports_reasoning_effort("gpt-5"));
        assert!(supports_reasoning_effort("gpt-5.4"));
        assert!(supports_reasoning_effort("gpt-5-codex"));
        assert!(supports_reasoning_effort("grok-4.5"));
        assert!(supports_reasoning_effort("grok-4.6"));
        assert!(supports_reasoning_effort("grok-4.6-build"));
        assert!(supports_reasoning_effort("grok-build-0.1"));
        // The rule covers the whole grok-4.x (x >= 5) family, so future
        // releases need no whitelist update.
        assert!(supports_reasoning_effort("grok-4.7"));
        assert!(supports_reasoning_effort("grok-4.7-build"));
        assert!(supports_reasoning_effort("grok-4.10"));
        assert!(supports_reasoning_effort("grok-4.10-build"));
        assert!(supports_reasoning_effort("GROK-4.10-BUILD"));
        assert!(!supports_reasoning_effort("grok-4."));
        assert!(!supports_reasoning_effort("grok-4.build"));
        assert!(!supports_reasoning_effort("grok-4.4"));
        assert!(!supports_reasoning_effort("gpt-4o"));
        assert!(!supports_reasoning_effort("claude-sonnet-4-6"));
        assert!(!supports_reasoning_effort("grok-4"));
    }

    // ── resolve_reasoning_effort unit tests ──

    #[test]
    fn test_output_config_low_maps_to_reasoning_effort_low() {
        let body = json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "low"}});
        assert_eq!(resolve_reasoning_effort(&body), Some("low"));
    }

    #[test]
    fn test_output_config_medium_maps_to_reasoning_effort_medium() {
        let body = json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "medium"}});
        assert_eq!(resolve_reasoning_effort(&body), Some("medium"));
    }

    #[test]
    fn test_output_config_high_maps_to_reasoning_effort_high() {
        let body = json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "high"}});
        assert_eq!(resolve_reasoning_effort(&body), Some("high"));
    }

    #[test]
    fn test_output_config_max_preserved_for_supported_models() {
        for model in [
            "gpt-5.6",
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "gpt-5.6-luna",
            "gpt-6-astra",
            "gpt-6-sol",
            "gpt-6-luna",
            // #9122: GPT-6.1 Sol / Terra accept max (OpenAI model pages, Codex catalog).
            "gpt-6.1-sol",
            "GPT-6.1-Terra",
            // 2026-12-11：gpt-6.3-astra 的 effort 含 max。
            "gpt-6.3-astra",
        ] {
            let body = json!({
                "model": model,
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": "max"}
            });
            assert_eq!(
                resolve_reasoning_effort(&body),
                Some("max"),
                "model {model}"
            );
        }
    }

    #[test]
    fn test_output_config_max_falls_back_to_xhigh_outside_max_families() {
        for model in [
            "gpt-5.5",
            "gpt-5.6-cyber",
            "gpt-6.1-codex",
            "gpt-6-pro",
            "gpt-6.1-sol-2026-10-01",
            "gpt-5.10-sol-x",
            "o3",
        ] {
            let body = json!({
                "model": model,
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": "max"}
            });
            assert_eq!(
                resolve_reasoning_effort(&body),
                Some("xhigh"),
                "model {model}"
            );
        }
    }

    #[test]
    fn test_output_config_max_falls_back_to_xhigh_for_older_model() {
        let body = json!({
            "model": "gpt-5.4",
            "thinking": {"type": "adaptive"},
            "output_config": {"effort": "max"}
        });
        assert_eq!(resolve_reasoning_effort(&body), Some("xhigh"));
    }

    #[test]
    fn test_output_config_xhigh_maps_verbatim() {
        // Claude Code's `/effort xhigh` sends output_config.effort="xhigh"
        let body = json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "xhigh"}});
        assert_eq!(resolve_reasoning_effort(&body), Some("xhigh"));
    }

    #[test]
    fn test_output_config_takes_priority_over_thinking() {
        // Even with thinking.adaptive present, explicit effort wins
        let body = json!({
            "output_config": {"effort": "low"},
            "thinking": {"type": "adaptive"}
        });
        assert_eq!(resolve_reasoning_effort(&body), Some("low"));
    }

    #[test]
    fn test_output_config_without_thinking_clamps_to_low() {
        // Claude Code with thinking turned off omits `thinking` but still sends
        // `effort: "high"`; the upstream must not reason at full strength.
        for effort in ["low", "medium", "high", "xhigh", "max"] {
            let body = json!({"model": "gpt-6-sol", "output_config": {"effort": effort}});
            assert_eq!(resolve_reasoning_effort(&body), Some("low"), "{effort}");
        }
    }

    #[test]
    fn test_output_config_with_thinking_disabled_maps_to_none_for_none_capable_models() {
        // Workflow subagents send `thinking: disabled` alongside an effort.
        // `none` wins so the classifier does not spend its budget on reasoning.
        let body = json!({
            "model": "gpt-6-sol",
            "thinking": {"type": "disabled"},
            "output_config": {"effort": "max"}
        });
        assert_eq!(resolve_reasoning_effort(&body), Some("none"));
    }

    #[test]
    fn test_output_config_with_thinking_disabled_clamps_to_low_for_older_models() {
        // GPT-5 does not accept `none`, so preserve the previous floor.
        let body = json!({
            "model": "gpt-5",
            "thinking": {"type": "disabled"},
            "output_config": {"effort": "max"}
        });
        assert_eq!(resolve_reasoning_effort(&body), Some("low"));
    }

    #[test]
    fn test_disabled_thinking_maps_to_none_for_explicitly_supported_models() {
        for model in [
            "gpt-5.1",
            "gpt-5.2",
            "gpt-5.3-codex",
            "gpt-5.4",
            "gpt-5.4-mini",
            "gpt-5.5",
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "gpt-5.6-luna",
            "gpt-6-sol",
            "gpt-6-luna",
        ] {
            let body = json!({"model": model, "thinking": {"type": "disabled"}});
            assert_eq!(resolve_reasoning_effort(&body), Some("none"), "{model}");
        }
    }

    #[test]
    fn test_disabled_thinking_keeps_none_off_for_unsupported_models() {
        for model in [
            "gpt-5",
            "gpt-5-mini",
            "gpt-5.3-codex-spark",
            "gpt-6-astra",
            "gpt-6.1-sol",
            "gpt-7-sol",
            "o3",
        ] {
            let body = json!({"model": model, "thinking": {"type": "disabled"}});
            assert_eq!(resolve_reasoning_effort(&body), None, "{model}");
        }
    }

    #[test]
    fn test_chat_completions_disabled_thinking_maps_none_for_supported_models() {
        for model in ["gpt-5.1", "gpt-5.4", "gpt-5.5", "gpt-5.6-sol"] {
            let input = json!({
                "model": model,
                "thinking": {"type": "disabled"},
                "messages": [{"role": "user", "content": "Hello"}]
            });
            let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
            assert_eq!(result["reasoning_effort"], "none", "{model}");
        }
    }

    #[test]
    fn test_disabled_thinking_does_not_disable_required_reasoning() {
        for model in ["gpt-6-astra", "gpt-6.1-sol", "gpt-7-sol"] {
            let mut body = json!({"model": model, "thinking": {"type": "disabled"}});
            assert_eq!(resolve_reasoning_effort(&body), None);
            body["output_config"] = json!({"effort": "high"});
            assert_eq!(resolve_reasoning_effort(&body), Some("low"));
        }
    }

    #[test]
    fn test_pro_models_never_receive_unsupported_low_effort() {
        // gpt-5.x-pro only accepts medium/high/xhigh.
        for model in [
            "gpt-5.2-pro",
            "gpt-5.4-pro",
            "gpt-5.4-pro-2026-03-05",
            "gpt-5.5-pro",
        ] {
            let thinking_off = json!({"model": model, "output_config": {"effort": "high"}});
            assert_eq!(
                resolve_reasoning_effort(&thinking_off),
                Some("medium"),
                "{model}"
            );
            let explicit_low = json!({
                "model": model,
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": "low"}
            });
            assert_eq!(
                resolve_reasoning_effort(&explicit_low),
                Some("medium"),
                "{model}"
            );
            let small_budget = json!({
                "model": model,
                "thinking": {"type": "enabled", "budget_tokens": 1024}
            });
            assert_eq!(
                resolve_reasoning_effort(&small_budget),
                Some("medium"),
                "{model}"
            );
            let explicit_xhigh = json!({
                "model": model,
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": "xhigh"}
            });
            assert_eq!(
                resolve_reasoning_effort(&explicit_xhigh),
                Some("xhigh"),
                "{model}"
            );
        }
    }

    #[test]
    fn test_gpt_5_pro_only_receives_high_effort() {
        for effort in ["low", "medium", "high", "xhigh", "max"] {
            let body = json!({
                "model": "gpt-5-pro",
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": effort}
            });
            assert_eq!(resolve_reasoning_effort(&body), Some("high"), "{effort}");
        }
        let thinking_off = json!({"model": "gpt-5-pro", "output_config": {"effort": "high"}});
        assert_eq!(resolve_reasoning_effort(&thinking_off), Some("high"));
    }

    #[test]
    fn test_o_series_pro_keeps_low_effort() {
        let body = json!({"model": "o3-pro", "output_config": {"effort": "high"}});
        assert_eq!(resolve_reasoning_effort(&body), Some("low"));
    }

    #[test]
    fn test_default_adaptive_client_model_keeps_effort_after_mapping() {
        // Claude Code omits `thinking` for Fable when thinking is "off" (Fable
        // cannot turn it off); after mapping to GPT the effort must survive.
        for client_model in [
            "claude-fable-5-1",
            "claude-sonnet-5",
            "claude-mythos-5",
            "claude-opus-5",
            "claude-opus-5-5",
        ] {
            let mut body = json!({"model": "gpt-6-sol", "output_config": {"effort": "high"}});
            make_default_adaptive_thinking_explicit(&mut body, Some(client_model));
            assert_eq!(body["thinking"]["type"], "adaptive", "{client_model}");
            assert_eq!(
                resolve_reasoning_effort(&body),
                Some("high"),
                "{client_model}"
            );
        }
    }

    #[test]
    fn test_default_adaptive_helper_leaves_other_requests_alone() {
        // Opus 4.8 does not think by default: omission still means off.
        let mut omitted = json!({"model": "gpt-6-sol", "output_config": {"effort": "high"}});
        make_default_adaptive_thinking_explicit(&mut omitted, Some("claude-opus-4-8"));
        assert!(omitted.get("thinking").is_none());
        assert_eq!(resolve_reasoning_effort(&omitted), Some("low"));

        // An explicit `disabled` (Claude Code's Sonnet 5 "off") is kept.
        let mut disabled = json!({
            "model": "gpt-6-sol",
            "thinking": {"type": "disabled"},
            "output_config": {"effort": "high"}
        });
        make_default_adaptive_thinking_explicit(&mut disabled, Some("claude-sonnet-5"));
        assert_eq!(disabled["thinking"]["type"], "disabled");

        let mut unknown_client = json!({"model": "gpt-6-sol"});
        make_default_adaptive_thinking_explicit(&mut unknown_client, None);
        assert!(unknown_client.get("thinking").is_none());

        let mut null_thinking = json!({"model": "gpt-6-sol", "thinking": null});
        make_default_adaptive_thinking_explicit(&mut null_thinking, Some("claude-fable-5-1"));
        assert_eq!(null_thinking["thinking"]["type"], "adaptive");
    }

    #[test]
    fn test_output_config_unknown_value_no_reasoning_effort() {
        let body = json!({"output_config": {"effort": "turbo"}});
        assert_eq!(resolve_reasoning_effort(&body), None);
    }

    #[test]
    fn test_thinking_enabled_small_budget_maps_low() {
        let body = json!({"thinking": {"type": "enabled", "budget_tokens": 1024}});
        assert_eq!(resolve_reasoning_effort(&body), Some("low"));
    }

    #[test]
    fn test_thinking_enabled_medium_budget_maps_medium() {
        let body = json!({"thinking": {"type": "enabled", "budget_tokens": 8000}});
        assert_eq!(resolve_reasoning_effort(&body), Some("medium"));
    }

    #[test]
    fn test_thinking_enabled_large_budget_maps_high() {
        let body = json!({"thinking": {"type": "enabled", "budget_tokens": 32000}});
        assert_eq!(resolve_reasoning_effort(&body), Some("high"));
    }

    #[test]
    fn test_thinking_enabled_without_budget_maps_high() {
        let body = json!({"thinking": {"type": "enabled"}});
        assert_eq!(resolve_reasoning_effort(&body), Some("high"));
    }

    #[test]
    fn test_thinking_adaptive_maps_xhigh() {
        let body = json!({"thinking": {"type": "adaptive"}});
        assert_eq!(resolve_reasoning_effort(&body), Some("xhigh"));
    }

    #[test]
    fn test_thinking_disabled_no_reasoning_effort() {
        let body = json!({"thinking": {"type": "disabled"}});
        assert_eq!(resolve_reasoning_effort(&body), None);
    }

    #[test]
    fn test_thinking_disabled_maps_to_none_for_none_capable_models() {
        let body = json!({"model": "gpt-6-luna", "thinking": {"type": "disabled"}});
        assert_eq!(resolve_reasoning_effort(&body), Some("none"));
    }

    #[test]
    fn test_thinking_disabled_keeps_no_effort_for_older_models() {
        let body = json!({"model": "gpt-5", "thinking": {"type": "disabled"}});
        assert_eq!(resolve_reasoning_effort(&body), None);
    }

    #[test]
    fn test_no_thinking_field_no_reasoning_effort() {
        let body = json!({"messages": [{"role": "user", "content": "Hello"}]});
        assert_eq!(resolve_reasoning_effort(&body), None);
    }

    // ── Integration: anthropic_to_openai with resolve_reasoning_effort ──

    #[test]
    fn test_non_reasoning_model_no_reasoning_effort() {
        let input = json!({
            "model": "gpt-4o",
            "max_tokens": 1024,
            "thinking": {"type": "enabled", "budget_tokens": 2048},
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert!(result.get("reasoning_effort").is_none());
    }

    #[test]
    fn test_reasoning_model_with_output_config_effort() {
        let input = json!({
            "model": "gpt-5.4",
            "max_tokens": 1024,
            "thinking": {"type": "adaptive"},
            "output_config": {"effort": "medium"},
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["reasoning_effort"], "medium");
    }

    #[test]
    fn test_reasoning_model_no_thinking_no_effort() {
        let input = json!({
            "model": "gpt-5.4",
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert!(result.get("reasoning_effort").is_none());
    }

    #[test]
    fn test_anthropic_to_openai_o_series_max_completion_tokens() {
        for model in &["o1", "o3-mini", "o4-mini"] {
            let input = json!({
                "model": model,
                "max_tokens": 4096,
                "messages": [{"role": "user", "content": "Hello"}]
            });

            let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
            assert!(
                result.get("max_tokens").is_none(),
                "{model} should not have max_tokens"
            );
            assert_eq!(
                result["max_completion_tokens"], 4096,
                "{model} should use max_completion_tokens"
            );
        }
    }

    #[test]
    fn test_anthropic_to_openai_non_o_series_keeps_max_tokens() {
        let input = json!({
            "model": "gpt-4o",
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
        assert_eq!(result["max_tokens"], 1024);
        assert!(result.get("max_completion_tokens").is_none());
    }

    fn run_tool_choice(value: Value) -> Value {
        let input = json!({
            "model": "gpt-4o",
            "messages": [{"role": "user", "content": "Hello"}],
            "tools": [{
                "name": "search",
                "description": "search the web",
                "input_schema": {"type": "object", "properties": {}}
            }],
            "tool_choice": value,
        });
        anthropic_to_openai_with_reasoning_content(input, false).unwrap()["tool_choice"].clone()
    }

    #[test]
    fn tool_choice_string_any_maps_to_required() {
        assert_eq!(run_tool_choice(json!("any")), json!("required"));
    }

    #[test]
    fn tool_choice_string_auto_and_none_pass_through() {
        assert_eq!(run_tool_choice(json!("auto")), json!("auto"));
        assert_eq!(run_tool_choice(json!("none")), json!("none"));
    }

    #[test]
    fn tool_choice_object_any_maps_to_required() {
        assert_eq!(run_tool_choice(json!({"type": "any"})), json!("required"));
    }

    #[test]
    fn tool_choice_object_auto_and_none_collapse_to_string() {
        assert_eq!(run_tool_choice(json!({"type": "auto"})), json!("auto"));
        assert_eq!(run_tool_choice(json!({"type": "none"})), json!("none"));
    }

    #[test]
    fn tool_choice_forced_tool_maps_to_nested_function_selector() {
        // Anthropic {"type":"tool","name":"X"} must become OpenAI Chat
        // {"type":"function","function":{"name":"X"}} — the *nested* form, not
        // the flat Responses-API form.
        assert_eq!(
            run_tool_choice(json!({"type": "tool", "name": "search"})),
            json!({"type": "function", "function": {"name": "search"}}),
        );
    }
}
