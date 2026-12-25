//! OpenAI Responses ↔ Gemini Native (`generateContent`) conversion module
//! (used when a Codex / Grok Build provider's upstream speaks Gemini Native).
//!
//! Reuses `gemini_schema`, `gemini_shadow`, `transform_gemini`, and
//! `transform_codex_chat` helpers so tool schemas, thought signatures,
//! custom/namespace tools, and prefix-cache stability stay aligned across apps.

use super::codex_chat_common::requires_gemini_thought_signature;
use super::codex_compaction;
use super::gemini_schema::build_gemini_function_declaration;
use super::gemini_shadow::{GeminiAssistantTurn, GeminiShadowStore, GeminiToolCallMeta};
use super::transform_codex_chat::{
    build_codex_tool_context_from_request, chat_reasoning_item_id, response_id_from_chat_id,
    response_message_item_id_indexed, response_tool_call_item_from_chat_name, CodexToolContext,
};
use super::transform_gemini::{
    build_thought_signature_map_from_shadow_turns, build_tool_name_map_from_shadow_turns,
    extract_tool_call_meta, fill_skip_thought_signatures, gemini_thinking_control,
    has_function_call, is_gemini_3_series, is_synthesized_tool_call_id,
    merge_thought_signatures_from_shadow, merge_tool_names_from_parts,
    merge_tool_names_from_shadow, normalize_tool_name, shadow_parts, split_function_response_parts,
    stored_parts, synthesize_tool_call_id, GeminiThinkingControl,
};
use crate::proxy::error::ProxyError;
use crate::proxy::sse::{strip_sse_field, SseBlocks};
use crate::proxy::tool_media::{
    strip_and_clamp_media_from_tool_value, ToolMediaScope, TOOL_RESULT_MEDIA_ATTACHED_MARKER,
};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

const ORPHAN_TOOL_OUTPUT_MARKER: &str = "[tool_result without a matching tool_call]";
/// Gemini `GenerateContentRequest.tools[].function_declarations` hard limit.
const GEMINI_MAX_FUNCTION_DECLARATIONS: usize = 512;

fn count_raw_tool_entries(tools: &[Value]) -> usize {
    tools
        .iter()
        .map(|tool| {
            if tool.get("type").and_then(Value::as_str) == Some("namespace") {
                tool.get("tools")
                    .or_else(|| tool.get("children"))
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len)
            } else {
                1
            }
        })
        .sum()
}

fn count_raw_tool_declarations(body: &Value) -> usize {
    let top_level = body
        .get("tools")
        .and_then(Value::as_array)
        .map_or(0, |tools| count_raw_tool_entries(tools));
    let from_input: usize = body
        .get("input")
        .and_then(Value::as_array)
        .map_or(0, |items| {
            items
                .iter()
                .filter(|item| {
                    matches!(
                        item.get("type").and_then(Value::as_str),
                        Some("tool_search_output" | "additional_tools")
                    )
                })
                .filter_map(|item| item.get("tools").and_then(Value::as_array))
                .map(|tools| count_raw_tool_entries(tools))
                .sum()
        });
    top_level + from_input
}

/// Convert a Gemini `usageMetadata` object into an OpenAI Responses `usage`
/// object.
///
/// Both Gemini's `promptTokenCount` and OpenAI Responses' `input_tokens`
/// include cached input tokens, with `cachedContentTokenCount` exposed as the
/// `input_tokens_details.cached_tokens` subset so Codex displays cache hits and
/// `CostCalculator` bills cache reads at the discounted rate.
pub(crate) fn gemini_usage_to_responses_usage(usage: Option<&Value>) -> Value {
    let Some(usage) = usage.filter(|value| value.is_object()) else {
        return json!({
            "input_tokens": 0,
            "input_tokens_details": { "cached_tokens": 0 },
            "output_tokens": 0,
            "output_tokens_details": { "reasoning_tokens": 0 },
            "total_tokens": 0
        });
    };

    let prompt_tokens = usage
        .get("promptTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_tokens = usage
        .get("cachedContentTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let candidates_tokens = usage
        .get("candidatesTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let thoughts_tokens = usage
        .get("thoughtsTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total_tokens_raw = usage.get("totalTokenCount").and_then(Value::as_u64);
    let output_tokens = match total_tokens_raw {
        Some(total) if total >= prompt_tokens => total - prompt_tokens,
        _ => candidates_tokens.saturating_add(thoughts_tokens),
    };
    let total_tokens = total_tokens_raw
        .unwrap_or(0)
        .max(prompt_tokens.saturating_add(output_tokens));

    json!({
        "input_tokens": prompt_tokens,
        "input_tokens_details": { "cached_tokens": cached_tokens },
        "output_tokens": output_tokens,
        "output_tokens_details": { "reasoning_tokens": thoughts_tokens },
        "total_tokens": total_tokens
    })
}

/// Map Gemini's terminal state to a Responses status and reason or error code.
pub(crate) fn gemini_response_status(
    finish_reason: Option<&str>,
    blocked: bool,
) -> (&'static str, Option<&str>) {
    if blocked {
        return ("incomplete", Some("content_filter"));
    }
    match finish_reason.filter(|reason| !reason.is_empty()) {
        Some("STOP") => ("completed", None),
        Some("MAX_TOKENS" | "CONTINUATION") => ("incomplete", Some("max_output_tokens")),
        Some(
            "SAFETY"
            | "RECITATION"
            | "SPII"
            | "BLOCKLIST"
            | "PROHIBITED_CONTENT"
            | "IMAGE_SAFETY"
            | "IMAGE_PROHIBITED_CONTENT",
        ) => ("incomplete", Some("content_filter")),
        None | Some("FINISH_REASON_UNSPECIFIED") => ("failed", Some("stream_truncated")),
        Some(reason) => ("failed", Some(reason)),
    }
}

/// The standalone endpoint always returns JSON and requests compaction by
/// path. Internally use the same trigger as the Responses streaming variant.
pub(crate) fn prepare_standalone_compaction(body: &mut Value) -> Result<(), ProxyError> {
    let mut input = match body.get_mut("input").map(Value::take) {
        Some(Value::Array(items)) => items,
        Some(Value::String(text)) if !text.trim().is_empty() => {
            vec![codex_compaction::user_message_item(&text)]
        }
        _ => Vec::new(),
    };
    if input.is_empty() {
        return Err(ProxyError::InvalidRequest(
            "Gemini compaction requires conversation input".to_string(),
        ));
    }
    if !input
        .last()
        .is_some_and(codex_compaction::is_compaction_trigger)
    {
        input.push(json!({ "type": "compaction_trigger" }));
    }
    body["input"] = Value::Array(input);
    body["stream"] = Value::Bool(false);
    Ok(())
}

/// Convert an OpenAI Responses request body into a Gemini Native
/// `generateContent` request body, replaying stored `thoughtSignature` values
/// from `shadow_store` when available.
pub fn responses_request_to_gemini_with_shadow(
    body: Value,
    shadow_store: Option<&GeminiShadowStore>,
    provider_id: Option<&str>,
    session_id: Option<&str>,
) -> Result<Value, ProxyError> {
    // Codex Desktop can wedge developer notices (e.g. `<image_resize_notice>`)
    // between the outputs of a parallel tool batch. Gemini requires the turn after
    // a `functionCall` turn to carry every matching `functionResponse`, so move
    // those notices after the batch first.
    let mut body = body;
    super::transform_codex_responses_reorder::normalize_tool_output_grouping(&mut body);
    let tool_context = build_codex_tool_context_from_request(&body);
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let supports_multimodal_function_response = is_gemini_3_series(model);

    let mut result = json!({});

    // Leading `instructions` and leading `system`/`developer` input items go
    // into `systemInstruction`. Later system/developer items stay in place as
    // `user` contents so the converted history remains append-only across turns
    // and preserves Gemini's implicit prefix cache (#9450 / #10300).
    let mut system_parts = Vec::new();
    if let Some(instructions) = body.get("instructions").and_then(Value::as_str) {
        if !instructions.trim().is_empty() {
            system_parts.push(instructions.to_string());
        }
    }

    let raw_items: Vec<Value> = match body.get("input") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(text)) if !text.is_empty() => vec![json!({
            "type": "message",
            "role": "user",
            "content": [{ "type": "input_text", "text": text }]
        })],
        _ => Vec::new(),
    };

    let leading_system_count = raw_items
        .iter()
        .take_while(|item| is_responses_system_item(item))
        .count();
    for item in &raw_items[..leading_system_count] {
        system_parts.extend(extract_responses_text_fragments(item));
    }
    if !system_parts.is_empty() {
        result["systemInstruction"] = json!({
            "parts": [{ "text": system_parts.join("\n\n") }]
        });
    }

    // Collect all call_ids referenced in history to query retained signatures
    // (which outlive the 64-turn full-content shadow window).
    let call_ids: HashSet<String> = raw_items[leading_system_count..]
        .iter()
        .filter(|item| is_model_call_item(item))
        .filter_map(extract_call_id)
        .map(ToString::to_string)
        .collect();

    let (shadow_turns, retained_signatures) = shadow_store
        .zip(provider_id)
        .zip(session_id)
        .and_then(|((store, pid), sid)| {
            store.get_session(pid, sid, call_ids.iter().map(String::as_str))
        })
        .map(|snapshot| (snapshot.turns, snapshot.thought_signatures))
        .unwrap_or_default();

    let (mut contents, current_turn_start) = convert_responses_items_to_contents(
        &raw_items[leading_system_count..],
        &tool_context,
        &shadow_turns,
        retained_signatures,
        supports_multimodal_function_response,
    )?;

    if contents.is_empty() {
        return Err(ProxyError::InvalidRequest(
            "cannot convert Codex request to Gemini Native: empty contents".to_string(),
        ));
    }

    if requires_gemini_thought_signature(model) {
        let filled = fill_skip_thought_signatures(&mut contents[current_turn_start..]);
        if filled > 0 {
            log::debug!(
                "[Codex/Gemini] Filled {filled} missing Gemini thought signature(s) with the skip placeholder"
            );
        }
    }

    result["contents"] = json!(contents);

    if let Some(generation_config) = build_responses_generation_config(&body, model) {
        result["generationConfig"] = generation_config;
    }

    let function_declarations: Vec<Value> = tool_context
        .chat_tools()
        .iter()
        .filter_map(|tool| {
            let func = tool.get("function")?;
            let name = func.get("name").and_then(Value::as_str)?;
            let description = func.get("description").and_then(Value::as_str);
            let parameters = func.get("parameters").cloned().unwrap_or_else(|| json!({}));
            Some(build_gemini_function_declaration(
                name,
                description,
                parameters,
            ))
        })
        .collect();

    if function_declarations.len() > GEMINI_MAX_FUNCTION_DECLARATIONS {
        let raw_count = count_raw_tool_declarations(&body);
        let count = function_declarations.len();
        log::warn!(
            "[Codex/Gemini] Rejecting request before upstream send: raw_tools={raw_count}, deduplicated_declarations={count}, limit={GEMINI_MAX_FUNCTION_DECLARATIONS}"
        );
        return Err(ProxyError::InvalidRequest(format!(
            "Gemini Native supports at most {GEMINI_MAX_FUNCTION_DECLARATIONS} function declarations per request, got {count} (from {raw_count} raw tool entries before deduplication). Disable unused MCP servers or plugins to stay within {GEMINI_MAX_FUNCTION_DECLARATIONS}."
        )));
    }

    if !function_declarations.is_empty() {
        result["tools"] = json!([{ "functionDeclarations": function_declarations }]);

        if tool_context.is_compaction_request() {
            // Compaction summarizes the thread; forbid new tool calls.
            result["toolConfig"] = json!({
                "functionCallingConfig": { "mode": "NONE" }
            });
        } else if let Some(tool_config) =
            map_responses_tool_choice(body.get("tool_choice"), &tool_context)
        {
            result["toolConfig"] = tool_config;
        }
    }

    Ok(result)
}

pub(crate) fn gemini_response_error(error: &Value) -> Value {
    let mut error =
        super::transform_codex_chat::chat_error_to_response_error(Some(error))["error"].take();
    if let Some(code) = error["code"].as_i64() {
        error["code"] = json!(code.to_string());
    }
    error
}

/// Convert a non-streaming Gemini `GenerateContentResponse` into an OpenAI
/// Responses JSON object and record the assistant turn in `shadow_store`.
pub fn gemini_response_to_responses_with_shadow(
    body: Value,
    tool_context: &CodexToolContext,
    shadow_store: Option<&GeminiShadowStore>,
    provider_id: Option<&str>,
    session_id: Option<&str>,
    fallback_model: Option<&str>,
) -> Result<Value, ProxyError> {
    let response_id = response_id_from_chat_id(
        body.get("responseId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty()),
    );
    let model = body
        .get("modelVersion")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
        .or(fallback_model)
        .unwrap_or("")
        .to_string();
    let usage = gemini_usage_to_responses_usage(body.get("usageMetadata"));

    if let Some(error) = body.get("error").filter(|error| !error.is_null()) {
        let mut response =
            build_responses_envelope(&response_id, &model, "failed", None, Vec::new(), usage);
        response["error"] = gemini_response_error(error);
        return Ok(response);
    }

    if let Some(block_reason) = body
        .pointer("/promptFeedback/blockReason")
        .and_then(Value::as_str)
    {
        let text = format!("Request blocked by Gemini safety filters: {block_reason}");
        let msg_id = response_message_item_id_indexed(&response_id, 0);
        return Ok(build_responses_envelope(
            &response_id,
            &model,
            "incomplete",
            Some("content_filter"),
            vec![json!({
                "id": msg_id,
                "type": "message",
                "status": "completed",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": text, "annotations": [] }]
            })],
            usage,
        ));
    }

    let Some(candidate) = body
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    else {
        // Keep billable usage on failed summaries even when Gemini returned no candidate.
        if tool_context.is_compaction_request() {
            return Ok(build_responses_envelope(
                &response_id,
                &model,
                "failed",
                Some("empty_compaction"),
                Vec::new(),
                usage,
            ));
        }
        return Err(ProxyError::TransformError(
            "No candidates in Gemini response".to_string(),
        ));
    };

    let mut parts = candidate
        .pointer("/content/parts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    // Synthesize unique IDs for any `functionCall` lacking one so the client
    // output and shadow store always share the exact same call_id.
    for part in &mut parts {
        let Some(fc) = part.get_mut("functionCall").and_then(Value::as_object_mut) else {
            continue;
        };
        let needs_synth = fc
            .get("id")
            .and_then(Value::as_str)
            .map(str::is_empty)
            .unwrap_or(true);
        if needs_synth {
            fc.insert("id".to_string(), json!(synthesize_tool_call_id()));
        }
    }

    let finish_reason = candidate.get("finishReason").and_then(Value::as_str);
    let (status, reason) = gemini_response_status(finish_reason, false);
    if status == "failed" {
        return Ok(build_responses_envelope(
            &response_id,
            &model,
            status,
            reason,
            Vec::new(),
            usage,
        ));
    }

    let mut output = Vec::new();
    let mut output_index: u32 = 0;
    let mut visible_text_parts = Vec::new();

    for part in &parts {
        let is_thought = part.get("thought").and_then(Value::as_bool) == Some(true);
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            if is_thought {
                if !text.is_empty() {
                    let rs_id = chat_reasoning_item_id(&response_id, output_index);
                    output.push(json!({
                        "id": rs_id,
                        "type": "reasoning",
                        "summary": [{ "type": "summary_text", "text": text }]
                    }));
                    output_index += 1;
                }
            } else if !text.is_empty() {
                visible_text_parts.push(text.to_string());
                let msg_id = response_message_item_id_indexed(&response_id, output_index);
                output.push(json!({
                    "id": msg_id,
                    "type": "message",
                    "status": "completed",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": text, "annotations": [] }]
                }));
                output_index += 1;
            }
            continue;
        }

        if let Some(fc) = part.get("functionCall").filter(|_| status == "completed") {
            let call_id = fc
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(synthesize_tool_call_id);
            let name = fc.get("name").and_then(Value::as_str).unwrap_or("");
            let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
            let args_str = serde_json::to_string(&args).unwrap_or_else(|_| "{}".to_string());
            let item_id = super::transform_codex_chat::response_tool_call_item_id_from_chat_name(
                &call_id,
                name,
                tool_context,
            );
            let item = response_tool_call_item_from_chat_name(
                &item_id,
                "completed",
                &call_id,
                name,
                &args_str,
                None,
                tool_context,
            );
            output.push(item);
            output_index += 1;
        }
    }

    if let (Some(store), Some(pid), Some(sid), Some(content)) = (
        shadow_store.filter(|_| status == "completed" && !tool_context.is_compaction_request()),
        provider_id,
        session_id,
        candidate.get("content"),
    ) {
        let mut shadow_content = content.clone();
        if let Some(parts_slot) = shadow_content.get_mut("parts") {
            *parts_slot = json!(parts.clone());
        }
        store.record_assistant_turn(pid, sid, shadow_content, extract_tool_call_meta(&parts));
    }

    if tool_context.is_compaction_request() {
        let summary = visible_text_parts.join("\n");
        if status == "completed" && !summary.trim().is_empty() {
            output = vec![codex_compaction::compaction_output_item(&summary)];
        } else if status == "completed" {
            return Ok(build_responses_envelope(
                &response_id,
                &model,
                "failed",
                Some("empty_compaction"),
                Vec::new(),
                usage,
            ));
        }
    }

    Ok(build_responses_envelope(
        &response_id,
        &model,
        status,
        reason,
        output,
        usage,
    ))
}

/// Aggregate an unmarked Gemini SSE response body (e.g. when a relay ignores
/// non-streaming Content-Type) into a single `GenerateContentResponse` JSON.
pub fn gemini_sse_to_response_value(body_str: &str) -> Result<Value, ProxyError> {
    let mut response_id: Option<String> = None;
    let mut model_version: Option<String> = None;
    let mut latest_usage: Option<Value> = None;
    let mut latest_finish_reason: Option<String> = None;
    let mut prompt_feedback: Option<Value> = None;
    let mut upstream_error: Option<Value> = None;
    let mut accumulated_thought = String::new();
    let mut accumulated_text = String::new();
    let mut text_thought_signature: Option<String> = None;
    let mut tool_calls = Vec::new();
    let mut saw_any_chunk = false;

    let mut blocks = SseBlocks::new(body_str);
    while let Some(block) = blocks.next_including_remainder() {
        let mut data_lines = Vec::new();
        for line in block.lines() {
            if let Some(data) = strip_sse_field(line, "data") {
                data_lines.push(data);
            }
        }
        if data_lines.is_empty() {
            continue;
        }
        let data = data_lines.join("\n");
        if data.trim() == "[DONE]" {
            break;
        }
        let Ok(chunk) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        saw_any_chunk = true;
        if response_id.is_none() {
            response_id = chunk
                .get("responseId")
                .and_then(Value::as_str)
                .map(ToString::to_string);
        }
        if model_version.is_none() {
            model_version = chunk
                .get("modelVersion")
                .and_then(Value::as_str)
                .map(ToString::to_string);
        }
        if let Some(usage) = chunk.get("usageMetadata").filter(|v| v.is_object()) {
            latest_usage = Some(usage.clone());
        }
        if let Some(error) = chunk.get("error").filter(|error| !error.is_null()) {
            upstream_error = Some(error.clone());
            break;
        }
        if let Some(feedback) = chunk.get("promptFeedback").filter(|v| v.is_object()) {
            if feedback.get("blockReason").is_some() {
                prompt_feedback = Some(feedback.clone());
            }
        }
        if let Some(candidate) = chunk
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
        {
            if let Some(reason) = candidate
                .get("finishReason")
                .and_then(Value::as_str)
                .filter(|reason| !reason.is_empty() && *reason != "FINISH_REASON_UNSPECIFIED")
            {
                latest_finish_reason = Some(reason.to_string());
            }
            if let Some(parts) = candidate
                .pointer("/content/parts")
                .and_then(Value::as_array)
            {
                accumulated_thought.push_str(&extract_thought_text(parts));
                accumulated_text.push_str(&super::streaming_gemini::extract_visible_text(parts));
                if let Some(sig) = super::streaming_gemini::extract_text_thought_signature(parts) {
                    text_thought_signature = Some(sig);
                }
                append_stream_tool_calls(&mut tool_calls, parts);
            }
        }
    }

    if !saw_any_chunk {
        return Err(ProxyError::TransformError(
            "Empty or unparseable Gemini SSE body".to_string(),
        ));
    }

    let mut result = json!({});
    if let Some(id) = response_id {
        result["responseId"] = json!(id);
    }
    if let Some(model) = model_version {
        result["modelVersion"] = json!(model);
    }
    if let Some(usage) = latest_usage {
        result["usageMetadata"] = usage;
    }
    if let Some(error) = upstream_error {
        result["error"] = error;
        return Ok(result);
    }
    if let Some(feedback) = prompt_feedback {
        result["promptFeedback"] = feedback;
        return Ok(result);
    }

    let mut parts = Vec::new();
    if !accumulated_thought.is_empty() {
        parts.push(json!({ "thought": true, "text": accumulated_thought }));
    }
    parts.extend(super::streaming_gemini::build_shadow_assistant_parts(
        (!accumulated_text.is_empty()).then_some(accumulated_text.as_str()),
        text_thought_signature.as_deref(),
        &tool_calls,
    ));

    let mut candidate = json!({
        "content": {
            "role": "model",
            "parts": parts
        }
    });
    if let Some(reason) = latest_finish_reason {
        candidate["finishReason"] = json!(reason);
    }
    result["candidates"] = json!([candidate]);
    Ok(result)
}

pub(crate) fn extract_thought_text(parts: &[Value]) -> String {
    parts
        .iter()
        .filter(|part| part.get("thought").and_then(Value::as_bool) == Some(true))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<String>()
}

/// Native SSE delivers new parts. Only an explicit upstream ID identifies
/// another update to a call across frames.
pub(crate) fn append_stream_tool_calls(calls: &mut Vec<GeminiToolCallMeta>, parts: &[Value]) {
    for mut call in super::streaming_gemini::extract_tool_calls(parts, None) {
        if let Some(id) = &call.id {
            if let Some(previous) = calls
                .iter_mut()
                .find(|previous| previous.id.as_ref() == Some(id))
            {
                call.thought_signature = call
                    .thought_signature
                    .or_else(|| previous.thought_signature.take());
                *previous = call;
                continue;
            }
        } else {
            call.id = Some(synthesize_tool_call_id());
        }
        calls.push(call);
    }
}

pub(crate) fn build_responses_envelope(
    response_id: &str,
    model: &str,
    status: &str,
    reason: Option<&str>,
    output: Vec<Value>,
    usage: Value,
) -> Value {
    let mut envelope = json!({
        "id": response_id,
        "object": "response",
        "status": status,
        "model": model,
        "output": output,
        "usage": usage
    });
    if status == "incomplete" {
        envelope["incomplete_details"] = json!({ "reason": reason });
    } else if status == "failed" {
        let code = reason.unwrap_or("upstream_error");
        let message = match code {
            "stream_truncated" => {
                "Gemini response ended without a terminal finish reason".to_string()
            }
            "empty_compaction" => "Gemini returned an empty compaction summary".to_string(),
            _ => format!("Gemini generation failed: {code}"),
        };
        envelope["error"] = json!({ "code": code, "message": message });
    }
    envelope
}

// ---------------------------------------------------------------------------
// Request conversion helpers
// ---------------------------------------------------------------------------

fn is_responses_system_item(item: &Value) -> bool {
    matches!(
        item.get("role").and_then(Value::as_str),
        Some("system" | "developer")
    )
}

fn is_model_call_item(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("function_call" | "custom_tool_call" | "tool_search_call")
    )
}

fn is_tool_output_item(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("function_call_output" | "custom_tool_call_output" | "tool_search_output")
    )
}

fn is_model_item(item: &Value) -> bool {
    is_model_call_item(item) || item.get("role").and_then(Value::as_str) == Some("assistant")
}

fn extract_call_id(item: &Value) -> Option<&str> {
    item.get("call_id")
        .or_else(|| item.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn extract_responses_text_fragments(item: &Value) -> Vec<String> {
    match item.get("content") {
        Some(Value::String(text)) if !text.is_empty() => vec![text.clone()],
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| {
                let text = part
                    .get("text")
                    .or_else(|| part.get("refusal"))
                    .and_then(Value::as_str)?;
                (!text.is_empty()).then(|| text.to_string())
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_data_uri_to_inline_data(uri: &str) -> Option<Value> {
    let trimmed = uri.trim();
    if !trimmed
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        return None;
    }
    let (meta, data) = trimmed[5..].split_once(',')?;
    if data.is_empty() || !meta.to_ascii_lowercase().contains(";base64") {
        return None;
    }
    let mime_type = meta.split(';').next().unwrap_or("image/png");
    Some(json!({
        "inlineData": {
            "mimeType": mime_type,
            "data": data
        }
    }))
}

fn mime_from_filename(filename: Option<&str>) -> &'static str {
    let ext = filename
        .and_then(|name| name.rsplit('.').next())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("txt" | "md" | "rs" | "ts" | "js" | "json" | "toml" | "yaml" | "yml") => "text/plain",
        _ => "application/pdf",
    }
}

fn convert_message_content_parts(content: Option<&Value>) -> Vec<Value> {
    let Some(content) = content else {
        return Vec::new();
    };
    if let Some(text) = content.as_str() {
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![json!({ "text": text })]
        };
    }
    let Some(items) = content.as_array() else {
        return Vec::new();
    };

    let mut parts = Vec::new();
    for part in items {
        let part_type = part.get("type").and_then(Value::as_str).unwrap_or("");
        match part_type {
            "input_text" | "output_text" | "text" => {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        parts.push(json!({ "text": text }));
                    }
                }
            }
            "refusal" => {
                if let Some(text) = part.get("refusal").and_then(Value::as_str) {
                    if !text.is_empty() {
                        parts.push(json!({ "text": text }));
                    }
                }
            }
            "input_image" => {
                let image_url = part
                    .get("image_url")
                    .and_then(|v| v.as_str().or_else(|| v.get("url").and_then(Value::as_str)));
                if let Some(url) = image_url {
                    if let Some(inline) = parse_data_uri_to_inline_data(url) {
                        parts.push(inline);
                    }
                }
            }
            "input_file" => {
                if let Some(file_data) = part.get("file_data").and_then(Value::as_str) {
                    if let Some(inline) = parse_data_uri_to_inline_data(file_data) {
                        parts.push(inline);
                    } else if !file_data.trim().is_empty() {
                        let mime = mime_from_filename(part.get("filename").and_then(Value::as_str));
                        parts.push(json!({
                            "inlineData": {
                                "mimeType": mime,
                                "data": file_data.trim()
                            }
                        }));
                    }
                }
            }
            _ => {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        parts.push(json!({ "text": text }));
                    }
                }
            }
        }
    }
    parts
}

fn call_item_chat_name(item: &Value, tool_context: &CodexToolContext) -> String {
    match item.get("type").and_then(Value::as_str) {
        Some("tool_search_call") => {
            tool_context.chat_name_for_response_function("tool_search", None)
        }
        _ => {
            let name = item.get("name").and_then(Value::as_str).unwrap_or("");
            let namespace = item.get("namespace").and_then(Value::as_str);
            tool_context.chat_name_for_response_function(name, namespace)
        }
    }
}

fn call_item_args(item: &Value) -> Value {
    match item.get("type").and_then(Value::as_str) {
        Some("custom_tool_call") => {
            let raw = item.get("input").and_then(Value::as_str).unwrap_or("");
            json!({ "input": raw })
        }
        Some("tool_search_call") => item
            .get("arguments")
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({})),
        _ => match item.get("arguments") {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s)
                .ok()
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({})),
            Some(v) if v.is_object() => v.clone(),
            _ => json!({}),
        },
    }
}

fn normalize_responses_tool_output(output: Option<&Value>) -> (Value, Vec<Value>) {
    let Some(output) = output else {
        return (json!({ "content": "" }), Vec::new());
    };

    let mut cleaned = output.clone();
    let replacement = json!({
        "type": "text",
        "text": TOOL_RESULT_MEDIA_ATTACHED_MARKER
    });
    let mut chat_media_parts = Vec::new();
    let replaced = strip_and_clamp_media_from_tool_value(
        &mut cleaned,
        &mut chat_media_parts,
        ToolMediaScope::InlineImagesOnly,
        &replacement,
        TOOL_RESULT_MEDIA_ATTACHED_MARKER,
    );

    let media_parts: Vec<Value> = if replaced > 0 {
        chat_media_parts
            .iter()
            .filter_map(super::transform_gemini::gemini_part_from_chat_image)
            .collect()
    } else {
        Vec::new()
    };

    let value = if replaced > 0 { &cleaned } else { output };
    let response = match value {
        Value::String(text) => json!({ "content": text }),
        Value::Array(blocks) => {
            let texts: Vec<&str> = blocks
                .iter()
                .filter(|block| {
                    matches!(
                        block.get("type").and_then(Value::as_str),
                        Some("input_text" | "output_text" | "text")
                    )
                })
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect();
            if texts.is_empty() {
                json!({ "content": Value::Array(blocks.clone()) })
            } else {
                json!({ "content": texts.join("\n") })
            }
        }
        other => json!({ "content": other.clone() }),
    };

    (response, media_parts)
}

enum GroupedTurn {
    System(Vec<Value>),
    User(Vec<Value>),
    Model {
        items: Vec<Value>,
        tool_call_ids: HashSet<String>,
        tool_call_names: HashSet<String>,
    },
    ToolOutputs(Vec<Value>),
}

fn group_responses_items(items: &[Value], tool_context: &CodexToolContext) -> Vec<GroupedTurn> {
    let mut turns: Vec<GroupedTurn> = Vec::new();

    for item in items {
        let item_type = item.get("type").and_then(Value::as_str);
        if item_type == Some("reasoning") {
            // Reasoning items do not enter Gemini `contents`; skip without
            // splitting an adjacent assistant turn.
            continue;
        }

        if codex_compaction::is_compaction_trigger(item) {
            turns.push(GroupedTurn::User(vec![json!({
                "text": codex_compaction::COMPACT_PROMPT
            })]));
            continue;
        }

        if codex_compaction::is_compaction_item(item) {
            if let Some(text) = codex_compaction::compaction_item_replay_text(item) {
                turns.push(GroupedTurn::User(vec![json!({ "text": text })]));
            }
            continue;
        }

        if is_responses_system_item(item) {
            let parts: Vec<Value> = extract_responses_text_fragments(item)
                .into_iter()
                .map(|text| json!({ "text": text }))
                .collect();
            if !parts.is_empty() {
                turns.push(GroupedTurn::System(parts));
            }
            continue;
        }

        if is_model_item(item) {
            let (call_id, chat_name) = if is_model_call_item(item) {
                (
                    extract_call_id(item).map(ToString::to_string),
                    Some(call_item_chat_name(item, tool_context)),
                )
            } else {
                (None, None)
            };
            if let Some(GroupedTurn::Model {
                items: model_items,
                tool_call_ids,
                tool_call_names,
            }) = turns.last_mut()
            {
                model_items.push(item.clone());
                if let Some(id) = call_id {
                    tool_call_ids.insert(id);
                }
                if let Some(name) = chat_name {
                    tool_call_names.insert(normalize_tool_name(&name).to_string());
                    tool_call_names.insert(name);
                }
            } else {
                let mut tool_call_ids = HashSet::new();
                let mut tool_call_names = HashSet::new();
                if let Some(id) = call_id {
                    tool_call_ids.insert(id);
                }
                if let Some(name) = chat_name {
                    tool_call_names.insert(normalize_tool_name(&name).to_string());
                    tool_call_names.insert(name);
                }
                turns.push(GroupedTurn::Model {
                    items: vec![item.clone()],
                    tool_call_ids,
                    tool_call_names,
                });
            }
            continue;
        }

        if is_tool_output_item(item) {
            if let Some(GroupedTurn::ToolOutputs(outputs)) = turns.last_mut() {
                outputs.push(item.clone());
            } else {
                turns.push(GroupedTurn::ToolOutputs(vec![item.clone()]));
            }
            continue;
        }

        // Regular user message
        let parts = convert_message_content_parts(item.get("content"));
        if !parts.is_empty() {
            turns.push(GroupedTurn::User(parts));
        }
    }

    turns
}

fn find_matching_shadow_turn(
    tool_call_ids: &HashSet<String>,
    tool_call_names: &HashSet<String>,
    shadow_turns: &[GeminiAssistantTurn],
) -> Option<usize> {
    if tool_call_ids.is_empty() && tool_call_names.is_empty() {
        return None;
    }

    if !tool_call_ids.is_empty() {
        return shadow_turns.iter().position(|turn| {
            let mut ids: HashSet<&str> = turn
                .tool_calls
                .iter()
                .filter_map(|call| call.id.as_deref())
                .filter(|id| !id.is_empty())
                .collect();
            if let Some(parts) = stored_parts(&turn.assistant_content) {
                ids.extend(parts.iter().filter_map(|part| {
                    part.pointer("/functionCall/id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                }));
            }
            ids.len() == tool_call_ids.len() && ids.iter().all(|id| tool_call_ids.contains(*id))
        });
    }

    shadow_turns.iter().enumerate().find_map(|(idx, turn)| {
        turn.tool_calls
            .iter()
            .any(|call| {
                tool_call_names.contains(call.name.as_str())
                    || tool_call_names.contains(normalize_tool_name(&call.name))
            })
            .then_some(idx)
    })
}

fn convert_responses_items_to_contents(
    items: &[Value],
    tool_context: &CodexToolContext,
    shadow_turns: &[GeminiAssistantTurn],
    mut thought_signature_by_id: HashMap<String, String>,
    supports_multimodal_function_response: bool,
) -> Result<(Vec<Value>, usize), ProxyError> {
    let grouped = group_responses_items(items, tool_context);

    let mut tool_name_by_id = build_tool_name_map_from_shadow_turns(shadow_turns);
    thought_signature_by_id.extend(build_thought_signature_map_from_shadow_turns(shadow_turns));

    // Pre-scan all model call items so tool outputs always resolve their
    // function name even after a shadow turn ages out.
    for item in items {
        if is_model_call_item(item) {
            if let Some(id) = extract_call_id(item) {
                let name = call_item_chat_name(item, tool_context);
                if !name.is_empty() {
                    tool_name_by_id.entry(id.to_string()).or_insert(name);
                }
            }
        }
    }

    let total_model_turns = grouped
        .iter()
        .filter(|turn| matches!(turn, GroupedTurn::Model { .. }))
        .count();
    let effective_shadow_turns = if shadow_turns.len() > total_model_turns {
        &shadow_turns[shadow_turns.len() - total_model_turns..]
    } else {
        shadow_turns
    };
    let shadow_start_index = total_model_turns.saturating_sub(effective_shadow_turns.len());
    let mut model_seen_index = 0usize;
    let mut used_shadow_indices = HashSet::new();

    let mut contents: Vec<Value> = Vec::new();
    let mut current_turn_start = 0usize;
    let mut deferred_system: Vec<Value> = Vec::new();

    for turn in grouped {
        // Keep `functionResponse` directly after its `functionCall` turn; hold
        // any wedged mid-conversation system/developer turn until afterwards.
        if !deferred_system.is_empty() && !contents.last().is_some_and(has_function_call) {
            contents.append(&mut deferred_system);
            current_turn_start = contents.len();
        }

        match turn {
            GroupedTurn::System(parts) => {
                deferred_system.push(json!({ "role": "user", "parts": parts }));
            }
            GroupedTurn::User(parts) => {
                contents.push(json!({ "role": "user", "parts": parts }));
                current_turn_start = contents.len();
            }
            GroupedTurn::Model {
                items: model_items,
                tool_call_ids,
                tool_call_names,
            } => {
                let has_tools = !tool_call_ids.is_empty() || !tool_call_names.is_empty();
                let positional_shadow = model_seen_index
                    .checked_sub(shadow_start_index)
                    .filter(|index| *index < effective_shadow_turns.len())
                    .filter(|index| !used_shadow_indices.contains(index))
                    .filter(|index| {
                        // Positions drift after edits, model switches or shared-session turns.
                        let shadow = &effective_shadow_turns[*index];
                        if has_tools || !shadow.tool_calls.is_empty() {
                            return false;
                        }
                        let Some(parts) = stored_parts(&shadow.assistant_content) else {
                            return false;
                        };
                        let history_text = model_items
                            .iter()
                            .flat_map(extract_responses_text_fragments)
                            .collect::<String>();
                        !history_text.is_empty()
                            && !parts.iter().any(|part| part.get("functionCall").is_some())
                            && super::streaming_gemini::extract_visible_text(parts) == history_text
                    });
                let tool_match = find_matching_shadow_turn(
                    &tool_call_ids,
                    &tool_call_names,
                    effective_shadow_turns,
                )
                .filter(|index| !used_shadow_indices.contains(index));
                model_seen_index += 1;

                let parts = if let Some(shadow_index) = tool_match.or(positional_shadow) {
                    used_shadow_indices.insert(shadow_index);
                    let shadow_turn = &effective_shadow_turns[shadow_index];
                    merge_tool_names_from_shadow(shadow_turn, &mut tool_name_by_id);
                    merge_thought_signatures_from_shadow(shadow_turn, &mut thought_signature_by_id);
                    if let Some(parts) = shadow_parts(&shadow_turn.assistant_content) {
                        parts
                    } else {
                        build_model_parts(
                            &model_items,
                            tool_context,
                            &mut tool_name_by_id,
                            &thought_signature_by_id,
                        )
                    }
                } else {
                    build_model_parts(
                        &model_items,
                        tool_context,
                        &mut tool_name_by_id,
                        &thought_signature_by_id,
                    )
                };

                if !parts.is_empty() {
                    merge_tool_names_from_parts(&parts, &mut tool_name_by_id);
                    contents.push(json!({ "role": "model", "parts": parts }));
                }
            }
            GroupedTurn::ToolOutputs(outputs) => {
                let mut parts = Vec::new();
                for item in outputs {
                    let call_id = extract_call_id(&item).unwrap_or("");
                    let raw_output = item
                        .get("output")
                        .or_else(|| item.get("tools"))
                        .or_else(|| item.get("content"));
                    let (response, media_parts) = normalize_responses_tool_output(raw_output);

                    let Some(name) = tool_name_by_id.get(call_id).cloned().or_else(|| {
                        (item.get("type").and_then(Value::as_str) == Some("tool_search_output"))
                            .then(|| {
                                tool_context.chat_name_for_response_function("tool_search", None)
                            })
                    }) else {
                        let fallback_text = response
                            .get("content")
                            .and_then(Value::as_str)
                            .map(ToString::to_string)
                            .unwrap_or_else(|| response.to_string());
                        parts.push(json!({
                            "text": format!("{ORPHAN_TOOL_OUTPUT_MARKER}\n{fallback_text}")
                        }));
                        parts.extend(media_parts);
                        continue;
                    };

                    let mut function_response = json!({
                        "name": name,
                        "response": response
                    });
                    if !call_id.is_empty() && !is_synthesized_tool_call_id(call_id) {
                        function_response["id"] = json!(call_id);
                    }

                    if supports_multimodal_function_response && !media_parts.is_empty() {
                        function_response["parts"] = Value::Array(media_parts);
                        parts.push(json!({ "functionResponse": function_response }));
                    } else {
                        parts.push(json!({ "functionResponse": function_response }));
                        if !media_parts.is_empty() {
                            parts.push(json!({
                                "text": format!("[cc-switch: media output of tool call {call_id}]")
                            }));
                            parts.extend(media_parts);
                        }
                    }
                }

                if let Some((fn_responses, rest)) = split_function_response_parts(&parts) {
                    contents.push(json!({ "role": "user", "parts": fn_responses }));
                    contents.push(json!({ "role": "user", "parts": rest }));
                } else if !parts.is_empty() {
                    contents.push(json!({ "role": "user", "parts": parts }));
                }
            }
        }
    }

    if !deferred_system.is_empty() {
        contents.append(&mut deferred_system);
        current_turn_start = contents.len();
    }

    Ok((contents, current_turn_start))
}

fn build_model_parts(
    model_items: &[Value],
    tool_context: &CodexToolContext,
    tool_name_by_id: &mut HashMap<String, String>,
    thought_signature_by_id: &HashMap<String, String>,
) -> Vec<Value> {
    let mut parts = Vec::new();
    for item in model_items {
        if is_model_call_item(item) {
            let call_id = extract_call_id(item).unwrap_or("");
            let name = call_item_chat_name(item, tool_context);
            if !call_id.is_empty() && !name.is_empty() {
                tool_name_by_id.insert(call_id.to_string(), name.clone());
            }
            let mut fc = json!({
                "name": name,
                "args": call_item_args(item)
            });
            if !call_id.is_empty() && !is_synthesized_tool_call_id(call_id) {
                fc["id"] = json!(call_id);
            }
            let mut part = json!({ "functionCall": fc });
            if let Some(sig) = thought_signature_by_id.get(call_id) {
                part["thoughtSignature"] = json!(sig);
            }
            parts.push(part);
        } else {
            parts.extend(convert_message_content_parts(item.get("content")));
        }
    }
    parts
}

fn build_responses_generation_config(body: &Value, model: &str) -> Option<Value> {
    let mut config = Map::new();

    if let Some(value) = body.get("max_output_tokens") {
        config.insert("maxOutputTokens".to_string(), value.clone());
    }
    if let Some(value) = body.get("temperature") {
        config.insert("temperature".to_string(), value.clone());
    }
    if let Some(value) = body.get("top_p") {
        config.insert("topP".to_string(), value.clone());
    }
    if let Some(stop) = body.get("stop") {
        match stop {
            Value::String(s) if !s.is_empty() => {
                config.insert("stopSequences".to_string(), json!([s]));
            }
            Value::Array(arr) if !arr.is_empty() => {
                config.insert("stopSequences".to_string(), Value::Array(arr.clone()));
            }
            _ => {}
        }
    }
    if let Some(thinking_config) = build_responses_thinking_config(body, model) {
        config.insert("thinkingConfig".to_string(), thinking_config);
    }

    (!config.is_empty()).then_some(Value::Object(config))
}

fn build_responses_thinking_config(body: &Value, model: &str) -> Option<Value> {
    let effort = body
        .pointer("/reasoning/effort")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_ascii_lowercase();
    let control = gemini_thinking_control(model)?;

    match control {
        GeminiThinkingControl::Budget { off } => {
            let budget = match effort.as_str() {
                "none" | "off" | "disabled" => off,
                "minimal" | "low" => 1024,
                "medium" => 8192,
                "high" | "xhigh" | "max" | "ultra" => 24_576,
                _ => return None,
            };
            Some(json!({ "thinkingBudget": budget }))
        }
        GeminiThinkingControl::Level { minimal, medium } => {
            let level = match effort.as_str() {
                "none" | "off" | "disabled" | "minimal" if minimal => "minimal",
                "none" | "off" | "disabled" | "minimal" | "low" => "low",
                "medium" if medium => "medium",
                "medium" | "high" | "xhigh" | "max" | "ultra" => "high",
                _ => return None,
            };
            Some(json!({ "thinkingLevel": level }))
        }
    }
}

fn map_responses_tool_choice(
    tool_choice: Option<&Value>,
    tool_context: &CodexToolContext,
) -> Option<Value> {
    let tool_choice = tool_choice?;
    match tool_choice {
        Value::String(choice) => match choice.as_str() {
            "auto" => Some(json!({ "functionCallingConfig": { "mode": "AUTO" } })),
            "none" => Some(json!({ "functionCallingConfig": { "mode": "NONE" } })),
            "required" => Some(json!({ "functionCallingConfig": { "mode": "ANY" } })),
            _ => None,
        },
        Value::Object(obj) => match obj.get("type").and_then(Value::as_str)? {
            "function" | "custom" => {
                let name = obj.get("name").and_then(Value::as_str)?;
                let mapped = tool_context.chat_name_for_response_function(
                    name,
                    obj.get("namespace").and_then(Value::as_str),
                );
                Some(json!({
                    "functionCallingConfig": {
                        "mode": "ANY",
                        "allowedFunctionNames": [mapped]
                    }
                }))
            }
            "tool_search" => {
                let mapped = tool_context.chat_name_for_response_function("tool_search", None);
                Some(json!({
                    "functionCallingConfig": {
                        "mode": "ANY",
                        "allowedFunctionNames": [mapped]
                    }
                }))
            }
            "allowed_tools" => {
                let mode = match obj.get("mode").and_then(Value::as_str) {
                    Some("required") => "ANY",
                    Some("none") => "NONE",
                    _ => "AUTO",
                };
                let allowed: Vec<String> = obj
                    .get("tools")
                    .and_then(Value::as_array)
                    .map(|tools| {
                        tools
                            .iter()
                            .filter_map(|t| {
                                let name = t.get("name").and_then(Value::as_str)?;
                                Some(tool_context.chat_name_for_response_function(
                                    name,
                                    t.get("namespace").and_then(Value::as_str),
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut cfg = json!({ "mode": mode });
                if !allowed.is_empty() && mode != "NONE" {
                    cfg["allowedFunctionNames"] = json!(allowed);
                }
                Some(json!({ "functionCallingConfig": cfg }))
            }
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::providers::codex_chat_common::GEMINI_SKIP_THOUGHT_SIGNATURE;

    #[test]
    fn mid_conversation_developer_message_stays_in_place_for_prefix_cache() {
        let turn1 = json!({
            "model": "gemini-4-pro",
            "instructions": "You are Codex.",
            "input": [
                { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "Workspace rules" }] },
                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Hello" }] }
            ]
        });
        let turn2 = json!({
            "model": "gemini-4-pro",
            "instructions": "You are Codex.",
            "input": [
                { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "Workspace rules" }] },
                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Hello" }] },
                { "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Hi!" }] },
                { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "<turn_budget>12000</turn_budget>" }] },
                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Next" }] }
            ]
        });

        let g1 = responses_request_to_gemini_with_shadow(turn1, None, None, None).unwrap();
        let g2 = responses_request_to_gemini_with_shadow(turn2, None, None, None).unwrap();

        // Prefix (systemInstruction + first user content) must be byte-for-byte identical.
        assert_eq!(g1["systemInstruction"], g2["systemInstruction"]);
        assert_eq!(g1["contents"][0], g2["contents"][0]);
        assert_eq!(g2["contents"][2]["role"], "user");
        assert_eq!(
            g2["contents"][2]["parts"][0]["text"],
            "<turn_budget>12000</turn_budget>"
        );
    }

    #[test]
    fn keeps_parallel_function_responses_together_around_wedged_notices() {
        let png = "data:image/png;base64,iVBORw0KGgo=";
        let request = json!({
            "model": "gemini-3-pro",
            "input": [
                { "type": "message", "role": "user", "content": "look" },
                { "type": "function_call", "call_id": "call_0", "name": "view_image", "arguments": "{\"path\":\"a.png\"}" },
                { "type": "function_call", "call_id": "call_1", "name": "view_image", "arguments": "{\"path\":\"b.png\"}" },
                { "type": "function_call_output", "call_id": "call_0", "output": [{ "type": "input_image", "image_url": png }] },
                { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "<image_resize_notice>resized</image_resize_notice>" }] },
                { "type": "function_call_output", "call_id": "call_1", "output": [{ "type": "input_image", "image_url": png }] }
            ]
        });

        let contents = responses_request_to_gemini_with_shadow(request, None, None, None).unwrap()
            ["contents"]
            .clone();
        let contents = contents.as_array().unwrap();
        assert_eq!(contents.len(), 4);
        assert_eq!(contents[1]["role"], "model");
        assert_eq!(contents[1]["parts"].as_array().unwrap().len(), 2);
        let responses = contents[2]["parts"].as_array().unwrap();
        assert_eq!(responses.len(), 2);
        assert!(responses
            .iter()
            .all(|part| part.get("functionResponse").is_some()));
        assert_eq!(
            contents[3]["parts"][0]["text"],
            "<image_resize_notice>resized</image_resize_notice>"
        );
    }

    #[test]
    fn replays_text_shadow_only_when_visible_history_matches() {
        let store = GeminiShadowStore::new();
        let parts = json!([
            { "thought": true, "text": "private" },
            { "text": "original reply", "thoughtSignature": "sig" }
        ]);
        store.record_assistant_turn("p", "s", json!({ "parts": parts }), vec![]);

        let replay = |text: &str| {
            let request = json!({
                "model": "gemini-3-pro",
                "input": [
                    { "role": "user", "content": "hello" },
                    { "role": "assistant", "content": [{ "type": "output_text", "text": text }] },
                    { "role": "user", "content": "continue" }
                ]
            });
            responses_request_to_gemini_with_shadow(request, Some(&store), Some("p"), Some("s"))
                .unwrap()["contents"][1]["parts"]
                .clone()
        };
        assert_eq!(replay("original reply"), parts);
        assert_eq!(replay("edited reply"), json!([{ "text": "edited reply" }]));
    }

    #[test]
    fn replays_thought_signature_from_shadow_store_and_strips_synth_ids() {
        let store = GeminiShadowStore::new();
        let request_turn1 = json!({
            "model": "gemini-3-pro",
            "tools": [{
                "type": "function",
                "name": "read_file",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"],
                    "additionalProperties": false
                }
            }],
            "input": [{ "type": "message", "role": "user", "content": "read foo.rs" }]
        });
        let tool_ctx = build_codex_tool_context_from_request(&request_turn1);

        // Gemini response omits functionCall.id and carries thoughtSignature.
        let gemini_resp = json!({
            "responseId": "resp_abc",
            "modelVersion": "gemini-3-pro",
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{
                        "functionCall": { "name": "read_file", "args": { "path": "foo.rs" } },
                        "thoughtSignature": "sig-secret-123"
                    }]
                },
                "finishReason": "STOP"
            }],
            "usageMetadata": {
                "promptTokenCount": 200000,
                "cachedContentTokenCount": 196000,
                "candidatesTokenCount": 50,
                "thoughtsTokenCount": 120,
                "totalTokenCount": 200170
            }
        });

        let responses = gemini_response_to_responses_with_shadow(
            gemini_resp,
            &tool_ctx,
            Some(&store),
            Some("prov-1"),
            Some("codex_sess_1"),
            None,
        )
        .unwrap();

        assert_eq!(responses["usage"]["input_tokens"], 200000);
        assert_eq!(
            responses["usage"]["input_tokens_details"]["cached_tokens"],
            196000
        );
        assert_eq!(responses["usage"]["output_tokens"], 170);
        assert_eq!(
            responses["usage"]["output_tokens_details"]["reasoning_tokens"],
            120
        );

        let call_id = responses["output"][0]["call_id"].as_str().unwrap();
        assert!(is_synthesized_tool_call_id(call_id));

        // Turn 2 replays the call + output.
        let turn2 = json!({
            "model": "gemini-3-pro",
            "tools": request_turn1["tools"],
            "input": [
                { "type": "message", "role": "user", "content": "read foo.rs" },
                { "type": "function_call", "call_id": call_id, "name": "read_file", "arguments": "{\"path\":\"foo.rs\"}" },
                { "type": "function_call_output", "call_id": call_id, "output": "fn main() {}" }
            ]
        });

        let g2 = responses_request_to_gemini_with_shadow(
            turn2,
            Some(&store),
            Some("prov-1"),
            Some("codex_sess_1"),
        )
        .unwrap();

        let model_part = &g2["contents"][1]["parts"][0];
        assert_eq!(model_part["thoughtSignature"], "sig-secret-123");
        assert!(model_part["functionCall"].get("id").is_none());

        let fn_resp = &g2["contents"][2]["parts"][0]["functionResponse"];
        assert_eq!(fn_resp["name"], "read_file");
        assert!(fn_resp.get("id").is_none());
        assert_eq!(fn_resp["response"]["content"], "fn main() {}");
    }

    #[test]
    fn fills_skip_signature_placeholder_when_shadow_unavailable_on_gemini_3() {
        let turn = json!({
            "model": "gemini-3-pro",
            "input": [
                { "type": "message", "role": "user", "content": "run" },
                { "type": "function_call", "call_id": "call_1", "name": "shell", "arguments": "{\"cmd\":\"ls\"}" },
                { "type": "function_call_output", "call_id": "call_1", "output": "ok" }
            ]
        });

        let gemini = responses_request_to_gemini_with_shadow(turn, None, None, None).unwrap();
        assert_eq!(
            gemini["contents"][1]["parts"][0]["thoughtSignature"],
            GEMINI_SKIP_THOUGHT_SIGNATURE
        );
    }

    #[test]
    fn maps_reasoning_effort_to_thinking_config_per_generation() {
        let make = |model: &str, effort: &str| {
            responses_request_to_gemini_with_shadow(
                json!({
                    "model": model,
                    "reasoning": { "effort": effort },
                    "input": [{ "type": "message", "role": "user", "content": "hi" }]
                }),
                None,
                None,
                None,
            )
            .unwrap()
        };

        assert_eq!(
            make("gemini-2.5-pro", "medium")["generationConfig"]["thinkingConfig"],
            json!({ "thinkingBudget": 8192 })
        );
        assert_eq!(
            make("gemini-2.5-flash", "none")["generationConfig"]["thinkingConfig"],
            json!({ "thinkingBudget": 0 })
        );
        assert_eq!(
            make("gemini-3-pro", "medium")["generationConfig"]["thinkingConfig"],
            json!({ "thinkingLevel": "high" })
        );
        assert_eq!(
            make("gemini-4-pro", "medium")["generationConfig"]["thinkingConfig"],
            json!({ "thinkingLevel": "medium" })
        );
        assert_eq!(
            make("gemini-3-flash-preview", "none")["generationConfig"]["thinkingConfig"],
            json!({ "thinkingLevel": "minimal" })
        );
    }

    #[test]
    fn cleans_tools_and_supports_custom_tool_roundtrip() {
        let req = json!({
            "model": "gemini-3-pro",
            "tools": [
                { "type": "web_search" },
                { "type": "custom", "name": "apply_patch", "description": "Apply patch" }
            ],
            "tool_choice": { "type": "custom", "name": "apply_patch" },
            "input": [{ "type": "message", "role": "user", "content": "patch it" }]
        });
        let tool_ctx = build_codex_tool_context_from_request(&req);
        let gemini = responses_request_to_gemini_with_shadow(req, None, None, None).unwrap();

        let decls = gemini["tools"][0]["functionDeclarations"]
            .as_array()
            .unwrap();
        assert_eq!(decls.len(), 1);
        assert_eq!(decls[0]["name"], "apply_patch");
        assert_eq!(
            gemini["toolConfig"]["functionCallingConfig"],
            json!({ "mode": "ANY", "allowedFunctionNames": ["apply_patch"] })
        );

        let resp = gemini_response_to_responses_with_shadow(
            json!({
                "responseId": "r1",
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [{
                            "functionCall": {
                                "id": "c1",
                                "name": "apply_patch",
                                "args": { "input": "*** Begin Patch\n*** End Patch" }
                            }
                        }]
                    },
                    "finishReason": "STOP"
                }]
            }),
            &tool_ctx,
            None,
            None,
            None,
            Some("gemini-3-pro"),
        )
        .unwrap();

        assert_eq!(resp["output"][0]["type"], "custom_tool_call");
        assert_eq!(resp["output"][0]["name"], "apply_patch");
        assert_eq!(resp["output"][0]["input"], "*** Begin Patch\n*** End Patch");
    }

    #[test]
    fn function_declarations_limit_allows_512_and_rejects_513_without_truncation() {
        let make_tools = |count: usize| -> Vec<Value> {
            (0..count)
                .map(|i| {
                    json!({
                        "type": "function",
                        "name": format!("mcp_tool_{i}"),
                        "description": "Synthetic tool",
                        "parameters": { "type": "object", "properties": {} }
                    })
                })
                .collect()
        };

        let req_512 = json!({
            "model": "gemini-4-hydrogen",
            "tools": make_tools(GEMINI_MAX_FUNCTION_DECLARATIONS),
            "input": [{ "type": "message", "role": "user", "content": "hi" }]
        });
        let gemini_512 =
            responses_request_to_gemini_with_shadow(req_512, None, None, None).unwrap();
        assert_eq!(
            gemini_512["tools"][0]["functionDeclarations"]
                .as_array()
                .unwrap()
                .len(),
            GEMINI_MAX_FUNCTION_DECLARATIONS
        );

        let mut dedup_tools = make_tools(GEMINI_MAX_FUNCTION_DECLARATIONS);
        dedup_tools.push(dedup_tools[0].clone());
        let req_512_dup = json!({
            "model": "gemini-4-hydrogen",
            "tools": dedup_tools,
            "input": [{ "type": "message", "role": "user", "content": "hi" }]
        });
        let gemini_dup =
            responses_request_to_gemini_with_shadow(req_512_dup, None, None, None).unwrap();
        assert_eq!(
            gemini_dup["tools"][0]["functionDeclarations"]
                .as_array()
                .unwrap()
                .len(),
            GEMINI_MAX_FUNCTION_DECLARATIONS
        );

        for count in [GEMINI_MAX_FUNCTION_DECLARATIONS + 1, 600] {
            let req_over = json!({
                "model": "gemini-4-hydrogen",
                "tools": make_tools(count),
                "input": [{ "type": "message", "role": "user", "content": "hi" }]
            });
            let err =
                responses_request_to_gemini_with_shadow(req_over, None, None, None).unwrap_err();
            match err {
                ProxyError::InvalidRequest(msg) => {
                    assert!(msg.contains(&count.to_string()), "{msg}");
                    assert!(
                        msg.contains(&GEMINI_MAX_FUNCTION_DECLARATIONS.to_string()),
                        "{msg}"
                    );
                }
                other => panic!("expected ProxyError::InvalidRequest, got {other:?}"),
            }
        }

        // Top-level tools <= 512, but combined with dynamically loaded tools in
        // `tool_search_output` the deduplicated total exceeds 512.
        let mut combined_top = make_tools(510);
        combined_top.push(combined_top[0].clone()); // duplicate to check raw vs deduped count
        let req_combined = json!({
            "model": "gemini-4-hydrogen",
            "tools": combined_top,
            "input": [
                { "type": "message", "role": "user", "content": "hi" },
                {
                    "type": "tool_search_output",
                    "call_id": "call_ts_1",
                    "tools": [{
                        "type": "namespace",
                        "name": "mcp__extra",
                        "tools": (0..3).map(|i| json!({
                            "type": "function",
                            "name": format!("loaded_{i}"),
                            "parameters": { "type": "object", "properties": {} }
                        })).collect::<Vec<_>>()
                    }]
                }
            ]
        });
        let err =
            responses_request_to_gemini_with_shadow(req_combined, None, None, None).unwrap_err();
        match err {
            ProxyError::InvalidRequest(msg) => {
                assert!(msg.contains("513"), "deduped count missing: {msg}");
                assert!(msg.contains("514"), "raw count missing: {msg}");
                assert!(msg.contains("512"), "limit missing: {msg}");
            }
            other => panic!("expected ProxyError::InvalidRequest, got {other:?}"),
        }
    }
}
