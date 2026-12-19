use super::*;
use crate::{
    database::Database,
    mode::stack::StackTarget,
    provider::{Provider, ProviderMeta},
    proxy::hyper_client::ProxyResponse,
};
use std::sync::Arc;

async fn context(copilot: bool) -> (ProxyState, RequestContext) {
    let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
    let mut provider = Provider::with_id(
        "native".to_string(),
        "Native Responses".to_string(),
        json!({}),
        None,
    );
    if copilot {
        provider.meta = Some(ProviderMeta {
            provider_type: Some("github_copilot".to_string()),
            ..Default::default()
        });
    }
    let ctx = RequestContext::new(
        &state,
        &json!({ "model": "gpt-test", "stream": true }),
        &axum::http::HeaderMap::new(),
        AppType::Codex,
        "Codex",
        "codex",
        Some(StackTarget {
            provider,
            upstream_model: "gpt-test".to_string(),
            original_model: "gpt-test".to_string(),
        }),
    )
    .await
    .unwrap();
    (state, ctx)
}

fn changing_message_ids() -> String {
    [
        json!({ "type": "response.created", "response": { "id": "resp_1" } }),
        json!({ "type": "response.output_item.added", "output_index": 0,
                "item": { "type": "message", "id": "copilot_added", "role": "assistant",
                    "phase": "commentary", "status": "in_progress", "content": [] } }),
        json!({ "type": "response.content_part.added", "output_index": 0,
                "content_index": 0, "item_id": "copilot_part",
                "part": { "type": "output_text", "text": "" } }),
        json!({ "type": "response.output_text.delta", "output_index": 0,
                "content_index": 0, "item_id": "copilot_delta", "delta": "Hello" }),
        json!({ "type": "response.output_text.done", "output_index": 0,
                "content_index": 0, "item_id": "copilot_text_done", "text": "Hello" }),
        json!({ "type": "response.content_part.done", "output_index": 0,
                "content_index": 0, "item_id": "copilot_part_done",
                "part": { "type": "output_text", "text": "Hello" } }),
        json!({ "type": "response.output_item.done", "output_index": 0,
                "item": { "type": "message", "id": "copilot_done", "role": "assistant",
                    "phase": "commentary", "status": "completed",
                    "content": [{ "type": "output_text", "text": "Hello" }] } }),
        json!({ "type": "response.completed", "response": {
                "id": "resp_1", "status": "completed", "model": "gpt-test",
                "output": [{ "type": "message", "id": "copilot_done", "role": "assistant",
                    "phase": "commentary", "status": "completed",
                    "content": [{ "type": "output_text", "text": "Hello" }] }],
                "usage": { "input_tokens": 3, "output_tokens": 1 } } }),
    ]
    .into_iter()
    .map(|event| {
        format!(
            "event: {}\ndata: {event}\n\n",
            event["type"].as_str().unwrap()
        )
    })
    .collect()
}

fn upstream(body: &str) -> ProxyResponse {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("content-type", "text/event-stream".parse().unwrap());
    headers.insert("content-length", body.len().to_string().parse().unwrap());
    ProxyResponse::buffered(
        StatusCode::OK,
        headers,
        Bytes::copy_from_slice(body.as_bytes()),
    )
}

async fn body_and_events(response: axum::response::Response) -> (Bytes, Vec<Value>) {
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get("content-length").is_none());
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let mut events = Vec::new();
    for block in SseBlocks::new(std::str::from_utf8(&body).unwrap()) {
        let data = block
            .lines()
            .filter_map(|line| strip_sse_field(line, "data"))
            .collect::<Vec<_>>()
            .join("\n");
        if !data.is_empty() && data.trim() != "[DONE]" {
            events.push(serde_json::from_str(&data).unwrap());
        }
    }
    (body, events)
}

#[tokio::test]
async fn copilot_messages_keep_the_original_id_until_completion() {
    let (state, ctx) = context(true).await;
    let response = handle_codex_late_arguments_repair(
        upstream(&changing_message_ids()),
        &ctx,
        &state,
        true,
        None,
    )
    .await
    .unwrap();
    let (_, events) = body_and_events(response).await;

    assert_eq!(events.len(), 8);
    assert_eq!(events[1]["item"]["id"], "copilot_added");
    assert_eq!(events[2]["item_id"], "copilot_added");
    assert_eq!(events[3]["item_id"], "copilot_added");
    assert_eq!(events[3]["delta"], "Hello");
    assert_eq!(events[4]["item_id"], "copilot_added");
    assert_eq!(events[5]["item_id"], "copilot_added");
    assert_eq!(events[6]["item"]["id"], "copilot_added");
    assert_eq!(events[6]["item"]["phase"], "commentary");
    assert_eq!(events[6]["item"]["content"][0]["text"], "Hello");
    assert_eq!(events[7]["response"]["output"][0]["id"], "copilot_added");
    assert_eq!(events[7]["response"]["id"], "resp_1");
    assert_eq!(events[7]["response"]["usage"]["output_tokens"], 1);
}

#[tokio::test]
async fn other_native_providers_keep_their_original_events() {
    let (state, ctx) = context(false).await;
    let input = changing_message_ids();
    let response = handle_codex_late_arguments_repair(upstream(&input), &ctx, &state, true, None)
        .await
        .unwrap();
    let (body, _) = body_and_events(response).await;

    assert_eq!(body.as_ref(), input.as_bytes());
}

#[tokio::test]
async fn copilot_auto_compaction_hook_requires_a_successful_summary_after_repair_or_conversion() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (state, ctx) = context(true).await;
    for (chat, success) in [(true, true), (true, false), (false, true), (false, false)] {
        let fired = Arc::new(AtomicBool::new(false));
        let hook = fired.clone();
        let wire = if chat {
            let finish = if success { "stop" } else { "length" };
            let event = json!({"id":"chat", "choices":[{"index":0,
                    "delta":{"content":"A summary"}, "finish_reason":finish}]});
            format!("data: {event}\n\ndata: [DONE]\n\n")
        } else {
            let status = if success { "completed" } else { "incomplete" };
            let event = json!({"type":"response.completed", "response": {
                "id":"compact", "status":status, "output":[{"type":"compaction",
                "id":"cmp_1","encrypted_content":"opaque-summary"}]
            }});
            format!("data: {event}\n\n")
        };
        let upstream = upstream(&wire).with_success_terminal_hook(Box::new(move || {
            Box::pin(async move { hook.store(true, Ordering::Relaxed) })
        }));
        let response = if chat {
            let tools = transform_codex_chat::build_codex_tool_context_from_request(
                &json!({"input":[{"type":"compaction_trigger"}]}),
            );
            handle_codex_chat_to_responses_transform(upstream, &ctx, &state, true, None, tools)
                .await
        } else {
            handle_codex_late_arguments_repair(upstream, &ctx, &state, true, None).await
        }
        .unwrap();
        let (_, events) = body_and_events(response).await;
        assert!(!events.is_empty());
        assert_eq!(
            fired.load(Ordering::Relaxed),
            success,
            "chat={chat}, success={success}"
        );
    }
}

#[tokio::test]
async fn claude_chat_auto_compaction_requires_an_unfiltered_summary() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (state, ctx) = context(true).await;
    for (finish, done) in [
        ("stop", "data: [DONE]\n\n"),
        ("content_filter", "data: [DONE]\n\n"),
        ("stop", ""),
    ] {
        let fired = Arc::new(AtomicBool::new(false));
        let flag = fired.clone();
        let chunk = json!({"id":"chat", "model":"chat-model", "choices":[{"index":0,
                "delta":{"role":"assistant", "content":"Partial summary"}, "finish_reason":finish}]});
        let stream = upstream(&format!("data: {chunk}\n\n{done}")).with_success_terminal_hook(
            Box::new(move || {
                Box::pin(async move {
                    flag.store(true, Ordering::Relaxed);
                })
            }),
        );
        let response = handle_claude_transform(
            stream,
            &ctx,
            &state,
            ClaudeResponseContext::from_request(&json!({})),
            true,
            "openai_chat",
            None,
        )
        .await
        .unwrap();
        let (_, events) = body_and_events(response).await;
        assert!(events.iter().any(|e| e["type"] == "message_stop"));
        assert_eq!(fired.load(Ordering::Relaxed), finish == "stop");
    }
}

#[tokio::test]
async fn copilot_compaction_also_keeps_message_ids_stable() {
    let (state, ctx) = context(true).await;
    let response = handle_codex_native_compaction_response(
        upstream(&changing_message_ids()),
        &ctx,
        &state,
        None,
    )
    .await
    .unwrap();
    let (_, events) = body_and_events(response).await;
    let message = events
        .iter()
        .find(|event| {
            event["type"] == "response.output_item.done" && event["item"]["type"] == "message"
        })
        .unwrap();

    assert_eq!(message["item"]["id"], "copilot_added");
    assert_eq!(
        events
            .iter()
            .filter(|event| event["type"] == "response.output_item.done"
                && event["item"]["type"] == "compaction")
            .count(),
        1
    );
}

#[tokio::test]
async fn interleaved_items_keep_separate_ids_without_changing_tool_call_ids() {
    let (state, ctx) = context(true).await;
    let input: String = [
            json!({ "type": "response.output_item.added", "output_index": 0,
                "item": { "type": "message", "id": "message_start", "role": "assistant", "content": [] } }),
            json!({ "type": "response.output_item.added", "output_index": 1,
                "item": { "type": "reasoning", "id": "reasoning_start", "summary": [] } }),
            json!({ "type": "response.output_item.added", "output_index": 2,
                "item": { "type": "function_call", "id": "tool_start", "call_id": "call_1",
                    "name": "read_file", "arguments": "" } }),
            json!({ "type": "response.output_text.delta", "output_index": 0,
                "item_id": "message_delta", "content_index": 0, "delta": "Checking." }),
            json!({ "type": "response.reasoning_summary_text.delta", "output_index": 1,
                "item_id": "reasoning_delta", "summary_index": 0, "delta": "Need a file." }),
            json!({ "type": "response.function_call_arguments.delta", "output_index": 2,
                "item_id": "tool_delta", "delta": "{}" }),
            json!({ "type": "response.output_item.done", "output_index": 2,
                "item": { "type": "function_call", "id": "tool_done", "call_id": "call_1",
                    "name": "read_file", "arguments": "{}" } }),
            json!({ "type": "response.output_item.done", "output_index": 1,
                "item": { "type": "reasoning", "id": "reasoning_done",
                    "summary": [{ "type": "summary_text", "text": "Need a file." }],
                    "encrypted_content": "upstream-signed-reasoning" } }),
            json!({ "type": "response.output_item.done", "output_index": 0,
                "item": { "type": "message", "id": "message_done", "role": "assistant",
                    "content": [{ "type": "output_text", "text": "Checking." }] } }),
            json!({ "type": "response.completed", "response": { "id": "resp_1", "output": [
                { "type": "message", "id": "message_snapshot" },
                { "type": "reasoning", "id": "reasoning_snapshot", "encrypted_content": "upstream-signed-reasoning" },
                { "type": "function_call", "id": "tool_snapshot", "call_id": "call_1", "arguments": "{}" }
            ] } }),
        ]
        .into_iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect();
    let response = handle_codex_late_arguments_repair(upstream(&input), &ctx, &state, true, None)
        .await
        .unwrap();
    let (_, events) = body_and_events(response).await;

    assert_eq!(events.len(), 10);
    assert_eq!(events[3]["item_id"], "message_start");
    assert_eq!(events[4]["item_id"], "reasoning_start");
    assert_eq!(events[5]["item_id"], "tool_start");
    assert_eq!(events[6]["item"]["id"], "tool_start");
    assert_eq!(events[6]["item"]["call_id"], "call_1");
    assert_eq!(events[6]["item"]["arguments"], "{}");
    assert_eq!(events[7]["item"]["id"], "reasoning_start");
    assert_eq!(
        events[7]["item"]["encrypted_content"],
        "upstream-signed-reasoning"
    );
    assert_eq!(events[8]["item"]["id"], "message_start");
    assert_eq!(events[9]["response"]["output"][0]["id"], "message_start");
    assert_eq!(events[9]["response"]["output"][1]["id"], "reasoning_start");
    assert_eq!(events[9]["response"]["output"][2]["id"], "tool_start");
    assert_eq!(events[9]["response"]["output"][2]["call_id"], "call_1");
}

#[tokio::test]
async fn fragmented_utf8_and_unterminated_final_events_keep_stable_ids() {
    let (state, ctx) = context(true).await;
    let input = concat!(
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"start\",\"role\":\"assistant\",\"content\":[]}}\r\n\r\n",
            "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"item_id\":\"delta\",\"delta\":\"你好\"}\r\n\r\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"done\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"你好\"}]}}"
        );
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("content-type", "text/event-stream".parse().unwrap());
    let chunks: Vec<_> = input
        .as_bytes()
        .chunks(1)
        .map(|chunk| Ok::<_, std::io::Error>(Bytes::copy_from_slice(chunk)))
        .collect();
    let response = handle_codex_late_arguments_repair(
        ProxyResponse::streamed(StatusCode::OK, headers, futures::stream::iter(chunks)),
        &ctx,
        &state,
        true,
        None,
    )
    .await
    .unwrap();
    let (_, events) = body_and_events(response).await;

    assert_eq!(events.len(), 3);
    assert_eq!(events[1]["item_id"], "start");
    assert_eq!(events[1]["delta"], "你好");
    assert_eq!(events[2]["item"]["id"], "start");
    assert_eq!(events[2]["item"]["content"][0]["text"], "你好");
}

#[tokio::test]
async fn copilot_stable_ids_and_sse_metadata_are_preserved() {
    let (state, ctx) = context(true).await;
    let input = concat!(
            ": keepalive\n\n",
            "id: upstream-event-1\nretry: 1000\nevent: response.output_item.added\n",
            "data: { \"type\": \"response.output_item.added\", \"output_index\": 0, \"item\": { \"type\": \"message\", \"id\": \"stable\" } }\n\n",
            "event: response.output_item.done\n",
            "data: { \"type\": \"response.output_item.done\", \"output_index\": 0, \"item\": { \"type\": \"message\", \"id\": \"stable\" } }\n\n",
            "data: [DONE]\n\n"
        );
    let response = handle_codex_late_arguments_repair(upstream(input), &ctx, &state, true, None)
        .await
        .unwrap();
    let body = response.into_body().collect().await.unwrap().to_bytes();

    assert_eq!(body.as_ref(), input.as_bytes());
}

#[tokio::test]
async fn copilot_text_is_streamed_before_the_item_finishes() {
    let (state, ctx) = context(true).await;
    let added = "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"start\"}}\n\n";
    let delta = "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"item_id\":\"delta\",\"delta\":\"Hello\"}\n\n";
    let stream = futures::stream::iter([
        Ok::<_, std::io::Error>(Bytes::from_static(added.as_bytes())),
        Ok(Bytes::from_static(delta.as_bytes())),
    ])
    .chain(futures::stream::pending());
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("content-type", "text/event-stream".parse().unwrap());
    let response = handle_codex_late_arguments_repair(
        ProxyResponse::streamed(StatusCode::OK, headers, stream),
        &ctx,
        &state,
        true,
        None,
    )
    .await
    .unwrap();
    let mut body = response.into_body();

    for expected in ["response.output_item.added", "response.output_text.delta"] {
        let frame = tokio::time::timeout(std::time::Duration::from_secs(1), body.frame())
            .await
            .expect("must not wait for the completed item")
            .unwrap()
            .unwrap()
            .into_data()
            .unwrap();
        let text = std::str::from_utf8(&frame).unwrap();
        let data = text
            .lines()
            .find_map(|line| strip_sse_field(line, "data"))
            .unwrap();
        let event: Value = serde_json::from_str(data).unwrap();
        assert_eq!(event["type"], expected);
    }
}

#[tokio::test]
async fn copilot_stream_errors_are_not_converted_to_completion() {
    let (state, ctx) = context(true).await;
    let added = "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"start\"}}\n\n";
    let stream = futures::stream::iter([
        Ok(Bytes::from_static(added.as_bytes())),
        Err(std::io::Error::other("upstream disconnected")),
    ]);
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("content-type", "text/event-stream".parse().unwrap());
    let response = handle_codex_late_arguments_repair(
        ProxyResponse::streamed(StatusCode::OK, headers, stream),
        &ctx,
        &state,
        true,
        None,
    )
    .await
    .unwrap();
    let mut body = response.into_body();

    assert!(body.frame().await.unwrap().is_ok());
    let error = body.frame().await.unwrap().unwrap_err();
    assert!(error.to_string().contains("upstream disconnected"));
    assert!(body.frame().await.is_none());
}

#[tokio::test]
async fn identical_text_in_distinct_message_items_is_not_deduplicated() {
    let (state, ctx) = context(true).await;
    let input: String = [
        json!({ "type": "response.output_item.added", "output_index": 0,
                "item": { "type": "message", "id": "commentary_start", "phase": "commentary" } }),
        json!({ "type": "response.output_text.delta", "output_index": 0,
                "item_id": "commentary_delta", "delta": "Hello" }),
        json!({ "type": "response.output_item.done", "output_index": 0,
                "item": { "type": "message", "id": "commentary_done", "phase": "commentary",
                    "content": [{ "type": "output_text", "text": "Hello" }] } }),
        json!({ "type": "response.output_item.added", "output_index": 1,
                "item": { "type": "message", "id": "final_start", "phase": "final_answer" } }),
        json!({ "type": "response.output_text.delta", "output_index": 1,
                "item_id": "final_delta", "delta": "Hello" }),
        json!({ "type": "response.output_item.done", "output_index": 1,
                "item": { "type": "message", "id": "final_done", "phase": "final_answer",
                    "content": [{ "type": "output_text", "text": "Hello" }] } }),
    ]
    .into_iter()
    .map(|event| format!("data: {event}\n\n"))
    .collect();
    let response = handle_codex_late_arguments_repair(upstream(&input), &ctx, &state, true, None)
        .await
        .unwrap();
    let (_, events) = body_and_events(response).await;

    assert_eq!(events.len(), 6);
    assert_eq!(events[2]["item"]["id"], "commentary_start");
    assert_eq!(events[2]["item"]["phase"], "commentary");
    assert_eq!(events[2]["item"]["content"][0]["text"], "Hello");
    assert_eq!(events[5]["item"]["id"], "final_start");
    assert_eq!(events[5]["item"]["phase"], "final_answer");
    assert_eq!(events[5]["item"]["content"][0]["text"], "Hello");
}

#[tokio::test]
async fn changed_tool_ids_are_stabilized_before_late_arguments_are_repaired() {
    let (state, ctx) = context(true).await;
    let input: String = [
        json!({ "type": "response.output_item.added", "output_index": 0,
                "item": { "type": "function_call", "id": "tool_start", "call_id": "call_1",
                    "name": "read_file", "arguments": "" } }),
        json!({ "type": "response.function_call_arguments.done", "output_index": 0,
                "item_id": "arguments_done", "arguments": "" }),
        json!({ "type": "response.output_item.done", "output_index": 0,
                "item": { "type": "function_call", "id": "tool_done", "call_id": "call_1",
                    "name": "read_file", "arguments": "" } }),
        json!({ "type": "response.function_call_arguments.delta", "output_index": 0,
                "item_id": "arguments_delta", "delta": "{\"path\":\"README.md\"}" }),
        json!({ "type": "response.completed", "response": { "id": "resp_1", "output": [] } }),
    ]
    .into_iter()
    .map(|event| format!("data: {event}\n\n"))
    .collect();
    let response = handle_codex_late_arguments_repair(upstream(&input), &ctx, &state, true, None)
        .await
        .unwrap();
    let (_, events) = body_and_events(response).await;

    assert_eq!(events.len(), 5);
    assert_eq!(events[1]["type"], "response.function_call_arguments.delta");
    assert_eq!(events[1]["item_id"], "tool_start");
    assert_eq!(events[2]["type"], "response.function_call_arguments.done");
    assert_eq!(events[2]["item_id"], "tool_start");
    assert_eq!(events[2]["arguments"], "{\"path\":\"README.md\"}");
    assert_eq!(events[3]["item"]["id"], "tool_start");
    assert_eq!(events[3]["item"]["call_id"], "call_1");
    assert_eq!(events[3]["item"]["arguments"], "{\"path\":\"README.md\"}");
}

#[tokio::test]
async fn rewritten_events_preserve_sse_metadata_and_sequence_numbers() {
    let (state, ctx) = context(true).await;
    let input = concat!(
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"start\"}}\n\n",
            "id: upstream-event-2\nretry: 1000\n: heartbeat\nevent: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"sequence_number\":7,\n",
            "data: \"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"done\"}}\n\n"
        );
    let response = handle_codex_late_arguments_repair(upstream(input), &ctx, &state, true, None)
        .await
        .unwrap();
    let (body, events) = body_and_events(response).await;
    let text = std::str::from_utf8(&body).unwrap();

    assert!(text.contains("id: upstream-event-2\nretry: 1000\n: heartbeat\n"));
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["item"]["id"], "start");
    assert_eq!(events[1]["sequence_number"], 7);
}
