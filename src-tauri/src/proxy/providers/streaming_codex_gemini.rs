//! Gemini Native (`streamGenerateContent?alt=sse`) → OpenAI Responses SSE
//! streaming converter for Codex / Grok Build providers.
//!
//! Reuses `codex_responses_sse` for the outbound Responses SSE envelope and
//! `gemini_shadow` for `thoughtSignature` replay.

use super::codex_compaction;
use super::codex_responses_sse as sse;
use super::gemini_shadow::{GeminiShadowStore, GeminiToolCallMeta};
use super::streaming_gemini::{
    build_shadow_assistant_parts, extract_text_thought_signature, extract_visible_text,
};
use super::transform_codex_chat::{
    chat_reasoning_item_id, response_id_from_chat_id, response_message_item_id_indexed,
    response_tool_call_item_from_chat_name, response_tool_call_item_id_from_chat_name,
    CodexToolContext,
};
use super::transform_codex_gemini::{
    append_stream_tool_calls, build_responses_envelope, extract_thought_text,
    gemini_response_error, gemini_response_status, gemini_response_to_responses_with_shadow,
    gemini_usage_to_responses_usage, update_gemini_usage,
};
use crate::proxy::sse::{strip_sse_field, SseBuffer};
use bytes::Bytes;
use futures::stream::{Stream, StreamExt};
use serde_json::{json, Value};
use std::sync::Arc;

/// Convert a Gemini `streamGenerateContent?alt=sse` byte stream into an OpenAI
/// Responses SSE byte stream.
pub fn create_responses_sse_stream_from_gemini<E: std::error::Error + Send + 'static>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    tool_context: CodexToolContext,
    shadow_store: Option<Arc<GeminiShadowStore>>,
    provider_id: Option<String>,
    session_id: Option<String>,
    fallback_model: Option<String>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let mut sse_buf = SseBuffer::new();
        let mut response_id: Option<String> = None;
        let mut model: Option<String> = None;
        let mut started = false;

        let mut next_output_index: u32 = 0;
        let mut reasoning_slot: Option<(u32, String)> = None;
        let mut accumulated_reasoning = String::new();
        let mut message_slot: Option<(u32, String)> = None;
        let mut accumulated_text = String::new();
        let mut text_thought_signature: Option<String> = None;
        let mut tool_calls: Vec<GeminiToolCallMeta> = Vec::new();
        let mut output_items: Vec<Value> = Vec::new();

        let mut latest_usage: Option<Value> = None;
        let mut latest_finish_reason: Option<String> = None;
        let mut blocked_text: Option<String> = None;
        let mut upstream_error = None;
        let is_compaction = tool_context.is_compaction_request();

        // Flush a final JSON event even if the relay omitted its blank line at EOF.
        let stream = stream.chain(futures::stream::once(async { Ok(Bytes::from_static(b"\n\n")) }));
        tokio::pin!(stream);

        'upstream: while let Some(chunk) = stream.next().await {
            let bytes = match chunk {
                Ok(b) => b,
                Err(error) => {
                    yield Err(std::io::Error::other(error.to_string()));
                    return;
                }
            };

            if let Err(error) = sse_buf.try_push_bytes(&bytes) {
                yield Err(error);
                return;
            }

            while let Some(block) = sse_buf.next_block() {
                if block.trim().is_empty() {
                    continue;
                }
                let mut data_lines = Vec::new();
                for line in block.lines() {
                    if let Some(data) = strip_sse_field(line, "data") {
                        data_lines.push(data.to_string());
                    }
                }
                if data_lines.is_empty() {
                    continue;
                }
                let data = data_lines.join("\n");
                if data.trim() == "[DONE]" {
                    break 'upstream;
                }
                let chunk_json: Value = match serde_json::from_str(&data) {
                    Ok(v) => v,
                    Err(_) => continue,
                };

                if response_id.is_none() {
                    response_id = chunk_json
                        .get("responseId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|s| response_id_from_chat_id(Some(s)));
                }
                if model.is_none() {
                    model = chunk_json
                        .get("modelVersion")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                }

                // Gemini may emit a terminal usage-only frame with empty
                // `candidates` (where `cachedContentTokenCount` is reported);
                // always capture `usageMetadata` before inspecting candidates.
                if let Some(usage) = chunk_json.get("usageMetadata").filter(|v| v.is_object()) {
                    update_gemini_usage(&mut latest_usage, usage);
                }

                let resolved_id = response_id
                    .get_or_insert_with(|| response_id_from_chat_id(None))
                    .clone();
                let resolved_model = model
                    .clone()
                    .or_else(|| fallback_model.clone())
                    .unwrap_or_default();

                if !started {
                    started = true;
                    let initial = build_responses_envelope(
                        &resolved_id,
                        &resolved_model,
                        "in_progress",
                        None,
                        Vec::new(),
                        gemini_usage_to_responses_usage(latest_usage.as_ref()),
                    );
                    yield Ok(sse::response_created(&initial));
                    yield Ok(sse::response_in_progress(&initial));
                }

                if let Some(error) = chunk_json.get("error").filter(|error| !error.is_null()) {
                    upstream_error = Some(gemini_response_error(error));
                    break 'upstream;
                }

                if let Some(reason) = chunk_json
                    .pointer("/promptFeedback/blockReason")
                    .and_then(Value::as_str)
                {
                    blocked_text = Some(format!(
                        "Request blocked by Gemini safety filters: {reason}"
                    ));
                }

                if let Some(candidate) = chunk_json
                    .get("candidates")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                {
                    if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str)
                        .filter(|reason| !reason.is_empty() && *reason != "FINISH_REASON_UNSPECIFIED")
                    {
                        latest_finish_reason = Some(reason.to_string());
                    }

                    if let Some(parts) = candidate
                        .pointer("/content/parts")
                        .and_then(Value::as_array)
                    {
                        if let Some(sig) = extract_text_thought_signature(parts) {
                            text_thought_signature = Some(sig);
                        }
                        append_stream_tool_calls(&mut tool_calls, parts);

                        if !is_compaction {
                            let thought_delta = extract_thought_text(parts);
                            if !thought_delta.is_empty() {
                                accumulated_reasoning.push_str(&thought_delta);
                                let (idx, item_id) = match &reasoning_slot {
                                    Some(slot) => slot.clone(),
                                    None => {
                                        let idx = next_output_index;
                                        next_output_index += 1;
                                        let item_id = chat_reasoning_item_id(&resolved_id, idx);
                                        reasoning_slot = Some((idx, item_id.clone()));
                                        yield Ok(sse::reasoning_item_added(idx, &item_id));
                                        yield Ok(sse::reasoning_summary_part_added(idx, &item_id));
                                        (idx, item_id)
                                    }
                                };
                                yield Ok(sse::reasoning_summary_text_delta(
                                    idx,
                                    &item_id,
                                    &thought_delta,
                                ));
                            }
                        }

                        let text_delta = extract_visible_text(parts);
                        accumulated_text.push_str(&text_delta);
                        if !is_compaction && !text_delta.is_empty() {
                            if let Some((r_idx, r_id)) = reasoning_slot.take() {
                                let (events, item) =
                                    sse::reasoning_close(r_idx, &r_id, &accumulated_reasoning);
                                output_items.push(item);
                                for ev in events {
                                    yield Ok(ev);
                                }
                            }
                            let (idx, item_id) = match &message_slot {
                                Some(slot) => slot.clone(),
                                None => {
                                    let idx = next_output_index;
                                    next_output_index += 1;
                                    let item_id =
                                        response_message_item_id_indexed(&resolved_id, idx);
                                    message_slot = Some((idx, item_id.clone()));
                                    yield Ok(sse::message_item_added(idx, &item_id));
                                    yield Ok(sse::message_content_part_added(idx, &item_id));
                                    (idx, item_id)
                                }
                            };
                            yield Ok(sse::output_text_delta(idx, &item_id, &text_delta));
                        }
                    }
                }
            }
        }

        let resolved_id = response_id.unwrap_or_else(|| response_id_from_chat_id(None));
        let resolved_model = model
            .or(fallback_model)
            .unwrap_or_default();
        let usage = gemini_usage_to_responses_usage(latest_usage.as_ref());

        let (status, reason) = gemini_response_status(
            latest_finish_reason.as_deref(),
            blocked_text.is_some(),
        );
        if status == "failed" || upstream_error.is_some() {
            let mut response = build_responses_envelope(
                &resolved_id, &resolved_model, "failed", reason, Vec::new(), usage,
            );
            if let Some(error) = upstream_error {
                response["error"] = error;
            }
            yield Ok(sse::response_failed(&response));
            return;
        }

        if is_compaction {
            let (status, reason, output) = if status != "completed" {
                (status, reason, Vec::new())
            } else if accumulated_text.trim().is_empty() {
                ("failed", Some("empty_compaction"), Vec::new())
            } else {
                let compact_item = codex_compaction::compaction_output_item(&accumulated_text);
                yield Ok(sse::output_item_added(0, &compact_item));
                yield Ok(sse::output_item_done(0, &compact_item));
                (status, reason, vec![compact_item])
            };
            let response = build_responses_envelope(
                &resolved_id, &resolved_model, status, reason, output, usage,
            );
            yield Ok(terminal_event(&response));
            return;
        }

        if let Some((r_idx, r_id)) = reasoning_slot.take() {
            let (events, item) = sse::reasoning_close(r_idx, &r_id, &accumulated_reasoning);
            output_items.push(item);
            for ev in events {
                yield Ok(ev);
            }
        }

        if accumulated_text.is_empty() {
            if let Some(ref blocked) = blocked_text {
                let idx = next_output_index;
                next_output_index += 1;
                let item_id = response_message_item_id_indexed(&resolved_id, idx);
                yield Ok(sse::message_item_added(idx, &item_id));
                yield Ok(sse::message_content_part_added(idx, &item_id));
                yield Ok(sse::output_text_delta(idx, &item_id, blocked));
                let (events, item) = sse::message_close(idx, &item_id, blocked);
                output_items.push(item);
                for ev in events {
                    yield Ok(ev);
                }
            }
        }

        if let Some((m_idx, m_id)) = message_slot.take() {
            let (events, item) = sse::message_close(m_idx, &m_id, &accumulated_text);
            output_items.push(item);
            for ev in events {
                yield Ok(ev);
            }
        }

        if let (Some(store), Some(pid), Some(sid)) = (
            shadow_store.as_ref().filter(|_| status == "completed"),
            provider_id.as_deref(),
            session_id.as_deref(),
        ) {
            let shadow_text = if accumulated_text.is_empty() {
                blocked_text.as_deref()
            } else {
                Some(accumulated_text.as_str())
            };
            let shadow_parts = build_shadow_assistant_parts(
                shadow_text,
                text_thought_signature.as_deref(),
                &tool_calls,
            );
            if !shadow_parts.is_empty() {
                store.record_assistant_turn(
                    pid,
                    sid,
                    json!({ "parts": shadow_parts }),
                    tool_calls.clone(),
                );
            }
        }

        for tool_call in tool_calls.iter().filter(|_| status == "completed") {
            let idx = next_output_index;
            next_output_index += 1;
            let call_id = tool_call.id.clone().unwrap_or_default();
            let args_str =
                serde_json::to_string(&tool_call.args).unwrap_or_else(|_| "{}".to_string());
            let item_id =
                response_tool_call_item_id_from_chat_name(&call_id, &tool_call.name, &tool_context);
            let is_custom = tool_context.is_custom_tool_chat_name(&tool_call.name);
            let in_progress_item = response_tool_call_item_from_chat_name(
                &item_id,
                "in_progress",
                &call_id,
                &tool_call.name,
                "",
                None,
                &tool_context,
            );
            let done_item = response_tool_call_item_from_chat_name(
                &item_id,
                "completed",
                &call_id,
                &tool_call.name,
                &args_str,
                None,
                &tool_context,
            );
            yield Ok(sse::output_item_added(idx, &in_progress_item));
            if is_custom {
                let input = done_item
                    .get("input")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !input.is_empty() {
                    yield Ok(sse::custom_tool_call_input_delta(idx, &item_id, input));
                }
                yield Ok(sse::custom_tool_call_input_done(idx, &item_id, input));
            } else {
                yield Ok(sse::function_call_arguments_delta(idx, &item_id, &args_str));
                yield Ok(sse::function_call_arguments_done(idx, &item_id, &args_str));
            }
            yield Ok(sse::output_item_done(idx, &done_item));
            output_items.push(done_item);
        }

        let response = build_responses_envelope(
            &resolved_id, &resolved_model, status, reason, output_items, usage,
        );
        yield Ok(terminal_event(&response));
    }
}

fn terminal_event(response: &Value) -> Bytes {
    match response.get("status").and_then(Value::as_str) {
        Some("incomplete") => sse::response_incomplete(response),
        Some("failed") => sse::response_failed(response),
        _ => sse::response_completed(response),
    }
}

/// Convert a non-streaming Gemini JSON response into synthetic Responses SSE
/// events (used when the client requested `stream: true` but the relay
/// responded with `application/json`).
pub fn responses_sse_events_from_gemini_response(
    gemini_response: Value,
    tool_context: &CodexToolContext,
    shadow_store: Option<&GeminiShadowStore>,
    provider_id: Option<&str>,
    session_id: Option<&str>,
    fallback_model: Option<&str>,
) -> Result<Vec<Bytes>, crate::proxy::error::ProxyError> {
    let responses = gemini_response_to_responses_with_shadow(
        gemini_response,
        tool_context,
        shadow_store,
        provider_id,
        session_id,
        fallback_model,
    )?;

    let response_id = responses
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("resp_ccswitch");
    let model = responses.get("model").and_then(Value::as_str).unwrap_or("");
    let usage = responses.get("usage").cloned().unwrap_or_else(|| json!({}));

    let mut events = Vec::new();
    let initial =
        build_responses_envelope(response_id, model, "in_progress", None, Vec::new(), usage);
    events.push(sse::response_created(&initial));
    events.push(sse::response_in_progress(&initial));

    if let Some(output) = responses.get("output").and_then(Value::as_array) {
        for (idx, item) in output.iter().enumerate() {
            let output_index = idx as u32;
            let item_id = item.get("id").and_then(Value::as_str).unwrap_or("");
            match item.get("type").and_then(Value::as_str) {
                Some("message") => {
                    let text = item
                        .pointer("/content/0/text")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    events.push(sse::message_item_added(output_index, item_id));
                    events.push(sse::message_content_part_added(output_index, item_id));
                    if !text.is_empty() {
                        events.push(sse::output_text_delta(output_index, item_id, text));
                    }
                    let (close_events, _) = sse::message_close(output_index, item_id, text);
                    events.extend(close_events);
                }
                Some("reasoning") => {
                    let text = item
                        .pointer("/summary/0/text")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    events.push(sse::reasoning_item_added(output_index, item_id));
                    events.push(sse::reasoning_summary_part_added(output_index, item_id));
                    if !text.is_empty() {
                        events.push(sse::reasoning_summary_text_delta(
                            output_index,
                            item_id,
                            text,
                        ));
                    }
                    let (close_events, _) = sse::reasoning_close(output_index, item_id, text);
                    events.extend(close_events);
                }
                Some("custom_tool_call") => {
                    let input = item.get("input").and_then(Value::as_str).unwrap_or("");
                    let mut added = item.clone();
                    added["status"] = json!("in_progress");
                    added["input"] = json!("");
                    events.push(sse::output_item_added(output_index, &added));
                    if !input.is_empty() {
                        events.push(sse::custom_tool_call_input_delta(
                            output_index,
                            item_id,
                            input,
                        ));
                    }
                    events.push(sse::custom_tool_call_input_done(
                        output_index,
                        item_id,
                        input,
                    ));
                    events.push(sse::output_item_done(output_index, item));
                }
                Some("function_call") => {
                    let arguments = item
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}");
                    let mut added = item.clone();
                    added["status"] = json!("in_progress");
                    added["arguments"] = json!("");
                    events.push(sse::output_item_added(output_index, &added));
                    events.push(sse::function_call_arguments_delta(
                        output_index,
                        item_id,
                        arguments,
                    ));
                    events.push(sse::function_call_arguments_done(
                        output_index,
                        item_id,
                        arguments,
                    ));
                    events.push(sse::output_item_done(output_index, item));
                }
                _ => {
                    events.push(sse::output_item_added(output_index, item));
                    events.push(sse::output_item_done(output_index, item));
                }
            }
        }
    }

    events.push(terminal_event(&responses));
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::providers::transform_codex_chat::build_codex_tool_context_from_request;

    async fn collect_sse_events(
        chunks: Vec<&'static str>,
        tool_context: CodexToolContext,
        shadow_store: Option<Arc<GeminiShadowStore>>,
    ) -> Vec<Value> {
        let stream = futures::stream::iter(
            chunks
                .into_iter()
                .map(|c| Ok::<Bytes, std::io::Error>(Bytes::from_static(c.as_bytes()))),
        );
        let out = create_responses_sse_stream_from_gemini(
            stream,
            tool_context,
            shadow_store,
            Some("prov-1".to_string()),
            Some("codex_sess_1".to_string()),
            Some("gemini-4-pro".to_string()),
        );
        let bytes: Vec<Bytes> = out.map(|r| r.unwrap()).collect().await;
        let joined =
            String::from_utf8(bytes.into_iter().flat_map(|b| b.to_vec()).collect()).unwrap();
        let mut events = Vec::new();
        for block in joined.split("\n\n") {
            for line in block.lines() {
                if let Some(data) = line.strip_prefix("data: ") {
                    events.push(serde_json::from_str::<Value>(data).unwrap());
                }
            }
        }
        events
    }

    #[tokio::test]
    async fn relay_usage_handles_string_counters_and_partial_gemini_trailers() {
        let chunks = vec![
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"ok\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":\"8652\",\"cachedContentTokenCount\":\"8558\",\"thoughtsTokenCount\":\"4\",\"totalTokenCount\":8656}}\n\n",
            "data: {\"candidates\":[],\"usageMetadata\":{\"totalTokenCount\":\"8659\"}}",
        ];
        let ctx = CodexToolContext::default();
        let events = collect_sse_events(chunks.clone(), ctx.clone(), None).await;
        let buffered =
            super::super::transform_codex_gemini::gemini_sse_to_response_value(&chunks.concat())
                .unwrap();
        let buffered =
            gemini_response_to_responses_with_shadow(buffered, &ctx, None, None, None, None)
                .unwrap();
        for usage in [
            &events.last().unwrap()["response"]["usage"],
            &buffered["usage"],
        ] {
            assert_eq!(usage["input_tokens"], 8652);
            assert_eq!(usage["input_tokens_details"]["cached_tokens"], 8558);
            assert_eq!(usage["output_tokens"], 7);
            assert_eq!(usage["output_tokens_details"]["reasoning_tokens"], 4);
            assert_eq!(usage["total_tokens"], 8659);
        }
    }

    #[test]
    fn relay_usage_handles_mixed_gemini_counts_without_a_total() {
        let usage = gemini_usage_to_responses_usage(Some(&json!({
            "promptTokenCount": " 42 ", "cachedContentTokenCount": "20",
            "candidatesTokenCount": 3, "thoughtsTokenCount": "5"
        })));
        assert_eq!(usage["input_tokens"], 42);
        assert_eq!(usage["input_tokens_details"]["cached_tokens"], 20);
        assert_eq!(usage["output_tokens"], 8);
        assert_eq!(usage["total_tokens"], 50);
    }

    #[test]
    fn relay_usage_preserves_explicit_zero_and_rejects_invalid_values() {
        let mut latest = Some(json!({"promptTokenCount": 42, "cachedContentTokenCount": 20}));
        update_gemini_usage(
            &mut latest,
            &json!({"cachedContentTokenCount": "0", "promptTokenCount": -1}),
        );
        let usage = gemini_usage_to_responses_usage(latest.as_ref());
        assert_eq!(usage["input_tokens"], 42);
        assert_eq!(usage["input_tokens_details"]["cached_tokens"], 0);
    }

    #[tokio::test]
    async fn keeps_native_text_deltas_and_idless_parallel_calls_in_separate_frames() {
        let chunks = vec![
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"foo\"}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"foobar\"}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"read_file\",\"args\":{\"path\":\"a.txt\"}},\"thoughtSignature\":\"sig-a\"}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"read_file\",\"args\":{\"path\":\"b.txt\"}}}]},\"finishReason\":\"STOP\"}]}",
        ];
        let store = Arc::new(GeminiShadowStore::new());
        let context = CodexToolContext::default();
        let events = collect_sse_events(chunks.clone(), context.clone(), Some(store.clone())).await;
        let streamed = &events.last().unwrap()["response"]["output"];
        let buffered =
            super::super::transform_codex_gemini::gemini_sse_to_response_value(&chunks.concat())
                .unwrap();
        let buffered =
            gemini_response_to_responses_with_shadow(buffered, &context, None, None, None, None)
                .unwrap();
        for output in [streamed, &buffered["output"]] {
            assert_eq!(output[0]["content"][0]["text"], "foofoobar");
            assert_eq!(output[1]["arguments"], r#"{"path":"a.txt"}"#);
            assert_eq!(output[2]["arguments"], r#"{"path":"b.txt"}"#);
            assert_ne!(output[1]["call_id"], output[2]["call_id"]);
        }
        let calls = store.latest_tool_calls("prov-1", "codex_sess_1").unwrap();
        assert_eq!(calls[0].thought_signature.as_deref(), Some("sig-a"));
        assert_eq!(calls[1].thought_signature, None);
    }

    #[tokio::test]
    async fn never_publishes_tools_or_records_shadow_without_a_successful_terminal() {
        let cases = [
            ("", "response.failed", "stream_truncated"),
            (
                "data: {\"candidates\":[{\"finishReason\":\"MALFORMED_FUNCTION_CALL\"}]}\n\n",
                "response.failed",
                "MALFORMED_FUNCTION_CALL",
            ),
            (
                "data: {\"candidates\":[{\"finishReason\":\"CONTINUATION\"}]}\n\n",
                "response.incomplete",
                "max_output_tokens",
            ),
            (
                "event: error\ndata: {\"error\":{\"code\":503,\"message\":\"upstream unavailable\"}}\n\n",
                "response.failed",
                "503",
            ),
        ];

        for (last, event_type, reason) in cases {
            let calls = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"read_file\",\"args\":{\"path\":\"a.txt\"}}}]}}]}\n\n";
            let store = Arc::new(GeminiShadowStore::new());
            let events = collect_sse_events(
                vec![calls, last],
                CodexToolContext::default(),
                Some(store.clone()),
            )
            .await;
            let terminal = events.last().unwrap();
            assert_eq!(terminal["type"], event_type);
            let buffered = super::super::transform_codex_gemini::gemini_sse_to_response_value(
                &format!("{calls}{last}"),
            )
            .unwrap();
            let buffered = gemini_response_to_responses_with_shadow(
                buffered,
                &CodexToolContext::default(),
                None,
                None,
                None,
                None,
            )
            .unwrap();
            for response in [&terminal["response"], &buffered] {
                if event_type == "response.failed" {
                    assert_eq!(response["error"]["code"], reason);
                } else {
                    assert_eq!(response["incomplete_details"]["reason"], reason);
                }
                assert_eq!(response["output"], json!([]));
            }
            assert!(store.latest_tool_calls("prov-1", "codex_sess_1").is_none());
        }
    }

    #[tokio::test]
    async fn streams_text_thought_tool_call_and_terminal_usage_cached_tokens() {
        let store = Arc::new(GeminiShadowStore::new());
        let tool_ctx = build_codex_tool_context_from_request(&json!({
            "tools": [{
                "type": "function",
                "name": "read_file",
                "parameters": { "type": "object", "properties": { "path": { "type": "string" } } }
            }]
        }));

        let chunks = vec![
            "data: {\"responseId\":\"g1\",\"modelVersion\":\"gemini-4-pro\",\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"thought\":true,\"text\":\"Thinking...\"}]}}],\"usageMetadata\":{\"promptTokenCount\":120000,\"totalTokenCount\":120001}}\n\n",
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Checking file.\"}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"functionCall\":{\"name\":\"read_file\",\"args\":{\"path\":\"Cargo.toml\"}},\"thoughtSignature\":\"sig-stream-1\"}]},\"finishReason\":\"STOP\"}]}\n\n",
            // Usage-only terminal frame with cachedContentTokenCount (#9464)
            "data: {\"candidates\":[],\"usageMetadata\":{\"promptTokenCount\":210000,\"cachedContentTokenCount\":205800,\"candidatesTokenCount\":40,\"thoughtsTokenCount\":60,\"totalTokenCount\":210100}}\n\n",
        ];

        let events = collect_sse_events(chunks, tool_ctx, Some(store.clone())).await;

        assert!(events.iter().any(|e| {
            e["type"] == "response.reasoning_summary_text.delta" && e["delta"] == "Thinking..."
        }));
        assert!(events
            .iter()
            .any(|e| e["type"] == "response.output_text.delta" && e["delta"] == "Checking file."));
        // Thought text must never leak into output_text
        assert!(!events.iter().any(|e| {
            e["type"] == "response.output_text.delta"
                && e["delta"].as_str().unwrap_or("").contains("Thinking")
        }));

        let completed = events
            .iter()
            .find(|e| e["type"] == "response.completed")
            .unwrap();
        assert_eq!(completed["response"]["usage"]["input_tokens"], 210000);
        assert_eq!(
            completed["response"]["usage"]["input_tokens_details"]["cached_tokens"],
            205800
        );
        assert_eq!(completed["response"]["usage"]["output_tokens"], 100);
        assert_eq!(
            completed["response"]["usage"]["output_tokens_details"]["reasoning_tokens"],
            60
        );

        let recorded = store.latest_tool_calls("prov-1", "codex_sess_1").unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0].thought_signature.as_deref(),
            Some("sig-stream-1")
        );
    }
}
