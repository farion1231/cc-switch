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
async fn copilot_grok_rewrite_restores_late_tool_arguments() {
    let (state, mut ctx) = context(true).await;
    // The client-facing route can have a different name from the resolved model.
    ctx.outbound_model = Some("grok-4.7".to_string());
    assert!(
        super::super::providers::provider_needs_responses_namespace_flatten(
            &ctx.provider,
            ctx.outbound_model.as_deref(),
        )
    );
    let restore_map = grok_namespace_restore_map();
    let call = |id: &str, arguments: &str| {
        json!({
            "type": "function_call", "id": id, "call_id": "call_1",
            "name": "diagnostic__ping", "arguments": arguments
        })
    };
    let input: String = [
        json!({"type": "response.output_item.added", "output_index": 0,
                "item": call("start", "")}),
        json!({"type": "response.function_call_arguments.done", "output_index": 0,
                "item_id": "start", "arguments": ""}),
        json!({"type": "response.output_item.done", "output_index": 0,
                "item": call("start", "")}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 0,
                "item_id": "start", "delta": "{\"count\":2.0,\"ratio\":0.5}"}),
        json!({"type": "response.completed", "response": {
            "id": "resp_1", "status": "completed", "model": "grok-4.7",
            "output": [call("start", "{\"count\":2.0,\"ratio\":0.5}")],
            "usage": {"input_tokens": 3, "output_tokens": 1}
        }}),
    ]
    .into_iter()
    .map(|event| format!("data: {event}\n\n"))
    .collect();
    let response = handle_codex_xai_native_responses_rewrite(
        upstream(&input),
        &ctx,
        &state,
        true,
        None,
        restore_map,
        NativeResponsesRewriteOptions {
            restore_namespaces: true,
            xai_sanitize: true,
            grokbuild_compat: false,
        },
    )
    .await
    .unwrap();
    let (_, events) = body_and_events(response).await;

    assert_eq!(events.len(), 5);
    assert_eq!(events[0]["item"]["name"], "ping");
    assert_eq!(events[0]["item"]["namespace"], "diagnostic");
    assert_eq!(events[1]["type"], "response.function_call_arguments.delta");
    assert_eq!(events[1]["item_id"], "start");
    assert_eq!(events[1]["delta"], "{\"count\":2.0,\"ratio\":0.5}");
    assert_eq!(events[2]["arguments"], "{\"count\":2,\"ratio\":0.5}");
    assert_eq!(events[2]["item_id"], "start");
    for item in [&events[3]["item"], &events[4]["response"]["output"][0]] {
        assert_eq!(item["id"], "start");
        assert_eq!(item["call_id"], "call_1");
        assert_eq!(item["name"], "ping");
        assert_eq!(item["namespace"], "diagnostic");
        assert_eq!(item["arguments"], "{\"count\":2,\"ratio\":0.5}");
    }
    assert_eq!(events[4]["response"]["usage"]["input_tokens"], 3);
}

#[tokio::test]
async fn copilot_grok_rewrite_stabilizes_item_ids_before_restoring_names() {
    let (state, mut ctx) = context(true).await;
    ctx.outbound_model = Some("grok-4.7".to_string());
    let call = |id: &str, arguments: &str| {
        json!({
            "type": "function_call", "id": id, "call_id": "call_1",
            "name": "diagnostic__ping", "arguments": arguments
        })
    };
    // Copilot reissues the item ID on every lifecycle event.
    let input: String = [
        json!({"type": "response.output_item.added", "output_index": 0,
                "item": call("fc_a", "")}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 0,
                "item_id": "fc_b", "delta": "{\"count\":2.0}"}),
        json!({"type": "response.function_call_arguments.done", "output_index": 0,
                "item_id": "fc_c", "arguments": "{\"count\":2.0}"}),
        json!({"type": "response.output_item.done", "output_index": 0,
                "item": call("fc_d", "{\"count\":2.0}")}),
        json!({"type": "response.completed", "response": {
            "id": "resp_1", "status": "completed", "model": "grok-4.7",
            "output": [call("fc_e", "{\"count\":2.0}")],
            "usage": {"input_tokens": 3, "output_tokens": 1}
        }}),
    ]
    .into_iter()
    .map(|event| format!("data: {event}\n\n"))
    .collect();
    let response = handle_codex_xai_native_responses_rewrite(
        upstream(&input),
        &ctx,
        &state,
        true,
        None,
        grok_namespace_restore_map(),
        NativeResponsesRewriteOptions {
            restore_namespaces: true,
            xai_sanitize: true,
            grokbuild_compat: false,
        },
    )
    .await
    .unwrap();
    let (_, events) = body_and_events(response).await;

    assert_eq!(events.len(), 5);
    assert_eq!(events[1]["item_id"], "fc_a");
    assert_eq!(events[2]["item_id"], "fc_a");
    assert_eq!(events[2]["arguments"], "{\"count\":2}");
    for item in [
        &events[0]["item"],
        &events[3]["item"],
        &events[4]["response"]["output"][0],
    ] {
        assert_eq!(item["id"], "fc_a");
        assert_eq!(item["name"], "ping");
        assert_eq!(item["namespace"], "diagnostic");
    }
}

fn grok_namespace_restore_map(
) -> std::collections::HashMap<String, transform_codex_responses_namespace::NamespacedName> {
    transform_codex_responses_namespace::namespace_restore_map(&json!({
        "tools": [{"type": "namespace", "name": "diagnostic", "tools": [
            {"type": "function", "name": "ping",
             "parameters": {"type": "object", "properties": {"count": {"type": "integer"}}}}
        ]}]
    }))
}

#[tokio::test]
async fn copilot_grok_nonstream_restores_names_and_preserves_usage() {
    let (state, mut ctx) = context(true).await;
    ctx.outbound_model = Some("grok-4.7".to_string());
    let input = json!({
        "model": "grok-4.7", "status": "completed",
        "output": [{"type": "function_call", "id": "upstream",
            "call_id": "call_1", "name": "diagnostic__ping", "arguments": "{\"count\":2.0}"}],
        "usage": {"input_tokens": 3, "output_tokens": 1}
    });
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("content-type", "application/json".parse().unwrap());
    headers.insert("content-length", input.to_string().len().into());
    headers.insert("x-request-id", "upstream-request".parse().unwrap());
    let response = handle_codex_xai_native_responses_rewrite(
        ProxyResponse::buffered(StatusCode::OK, headers, Bytes::from(input.to_string())),
        &ctx,
        &state,
        false,
        None,
        grok_namespace_restore_map(),
        NativeResponsesRewriteOptions {
            restore_namespaces: true,
            xai_sanitize: true,
            grokbuild_compat: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-request-id"], "upstream-request");
    assert!(response.headers().get("content-length").is_none());
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let output: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(output["output"][0]["name"], "ping");
    assert_eq!(output["output"][0]["namespace"], "diagnostic");
    assert_eq!(output["output"][0]["arguments"], "{\"count\":2}");
    assert_eq!(output["output"][0]["call_id"], "call_1");
    assert_eq!(output["usage"], input["usage"]);
}

#[tokio::test]
async fn copilot_grok_rewrite_passes_error_bodies_through() {
    let (state, ctx) = context(true).await;
    let input = Bytes::from_static(br#"{"error":{"message":"upstream rejected request"}}"#);
    let response = handle_codex_xai_native_responses_rewrite(
        ProxyResponse::buffered(
            StatusCode::UNPROCESSABLE_ENTITY,
            axum::http::HeaderMap::new(),
            input.clone(),
        ),
        &ctx,
        &state,
        false,
        None,
        grok_namespace_restore_map(),
        NativeResponsesRewriteOptions {
            restore_namespaces: true,
            xai_sanitize: true,
            grokbuild_compat: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        input
    );
}

#[test]
fn grokbuild_dispatch_uses_responses_compat_without_xai_provider_gate() {
    assert!(should_use_native_responses_compat(false, true));
    assert!(should_use_native_responses_compat(true, false));
    assert!(!should_use_native_responses_compat(false, false));
}

/// `content_type: None` answers with no Content-Type header at all.
async fn spawn_mock_responses_upstream(
    content_type: Option<&'static str>,
    body: String,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    use axum::{routing::post, Router};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/v1/responses",
        post(move || {
            let body = body.clone();
            async move {
                let mut response = axum::response::Response::new(axum::body::Body::from(body));
                if let Some(content_type) = content_type {
                    response.headers_mut().insert(
                        axum::http::header::CONTENT_TYPE,
                        axum::http::HeaderValue::from_static(content_type),
                    );
                }
                response
            }
        }),
    );
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (addr, handle)
}

async fn state_with_third_party_grokbuild_provider(
    addr: std::net::SocketAddr,
) -> (ProxyState, Provider) {
    let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
    let provider = Provider::with_id(
        "third-party-grokbuild".to_string(),
        "Third-Party GrokBuild".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-test" },
            "config": format!(
                "model_provider = \"third_party\"\n[model_providers.third_party]\nbase_url = \"http://{addr}/v1\"\nwire_api = \"responses\"\n"
            ),
        }),
        None,
    );
    state
        .db
        .save_provider(&AppType::GrokBuild, &provider)
        .expect("save grokbuild provider");
    state
        .db
        .set_current_provider(&AppType::GrokBuild, &provider.id)
        .expect("set current grokbuild provider");
    (state, provider)
}

#[tokio::test]
async fn grokbuild_third_party_streaming_fills_annotations_and_preserves_late_arguments_repair() {
    let call = |arguments: &str| {
        json!({
            "type": "function_call", "id": "fc_1", "call_id": "call_1",
            "name": "read_file", "arguments": arguments
        })
    };
    let upstream_sse: String = [
        json!({"type": "response.content_part.added", "output_index": 0, "content_index": 0,
                "item_id": "msg_1", "part": {"type": "output_text", "text": ""}}),
        json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0,
                "item_id": "msg_1", "delta": "hi"}),
        json!({"type": "response.content_part.done", "output_index": 0, "content_index": 0,
                "item_id": "msg_1", "part": {"type": "output_text", "text": "hi"}}),
        json!({"type": "response.output_item.added", "output_index": 1, "item": call("")}),
        json!({"type": "response.function_call_arguments.done", "output_index": 1,
                "item_id": "fc_1", "arguments": ""}),
        json!({"type": "response.output_item.done", "output_index": 1, "item": call("")}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 1,
                "item_id": "fc_1", "delta": "{\"count\":2.0}"}),
        json!({"type": "response.completed", "response": {
            "id": "resp_1", "status": "completed", "model": "gpt-5",
            "output": [
                {"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
                    "content": [{"type": "output_text", "text": "hi"}]},
                call("{\"count\":2.0}")
            ],
            "usage": {"input_tokens": 3, "output_tokens": 2}
        }}),
    ]
    .into_iter()
    .map(|event| format!("data: {event}\n\n"))
    .collect();

    let (addr, server) =
        spawn_mock_responses_upstream(Some("text/event-stream"), upstream_sse).await;
    let (state, provider) = state_with_third_party_grokbuild_provider(addr).await;
    assert!(
        !super::super::providers::provider_needs_responses_namespace_flatten(
            &provider,
            Some("gpt-5"),
        )
    );
    assert!(super::super::providers::provider_needs_responses_late_arguments_repair(&provider));

    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/grokbuild/v1/responses")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"model": "gpt-5", "input": "hello", "stream": true}).to_string(),
        ))
        .unwrap();
    let response = handle_grokbuild_responses(State(state), req).await.unwrap();
    let (_, events) = body_and_events(response).await;
    server.abort();

    assert_eq!(events.len(), 8);
    // Sequence numbers are filled after the reorder, so they follow emitted order.
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["sequence_number"], index, "{event}");
    }
    assert_eq!(events[0]["part"]["annotations"], json!([]));
    assert_eq!(events[2]["part"]["annotations"], json!([]));
    // Late arguments repair reorders the late delta before done and populates arguments,
    // while keeping whole floats untouched because the xAI sanitize gate is off.
    assert_eq!(events[4]["type"], "response.function_call_arguments.delta");
    assert_eq!(events[4]["delta"], "{\"count\":2.0}");
    assert_eq!(events[5]["type"], "response.function_call_arguments.done");
    assert_eq!(events[5]["arguments"], "{\"count\":2.0}");
    assert_eq!(events[6]["type"], "response.output_item.done");
    assert_eq!(events[6]["item"]["arguments"], "{\"count\":2.0}");
    assert_eq!(
        events[7]["response"]["output"][0]["content"][0]["annotations"],
        json!([])
    );
    assert_eq!(
        events[7]["response"]["output"][1]["arguments"],
        "{\"count\":2.0}"
    );
}

#[tokio::test]
async fn grokbuild_third_party_nonstream_fills_annotations_without_xai_float_rewrite() {
    let upstream_json = json!({
        "id": "resp_2",
        "status": "completed",
        "model": "gpt-5",
        "output": [
            {
                "type": "message",
                "id": "msg_1",
                "role": "assistant",
                "status": "completed",
                "content": [{"type": "output_text", "text": "hello"}]
            },
            {
                "type": "function_call",
                "id": "fc_1",
                "call_id": "call_1",
                "name": "read_file",
                "arguments": "{\"count\":2.0}"
            }
        ],
        "usage": {"input_tokens": 4, "output_tokens": 2}
    });

    let (addr, server) =
        spawn_mock_responses_upstream(Some("application/json"), upstream_json.to_string()).await;
    let (state, provider) = state_with_third_party_grokbuild_provider(addr).await;
    assert!(
        !super::super::providers::provider_needs_responses_namespace_flatten(
            &provider,
            Some("gpt-5"),
        )
    );

    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/grokbuild/v1/responses")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"model": "gpt-5", "input": "hello", "stream": false}).to_string(),
        ))
        .unwrap();
    let response = handle_grokbuild_responses(State(state), req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    server.abort();

    let output: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(output["output"][0]["content"][0]["annotations"], json!([]));
    assert_eq!(output["output"][1]["arguments"], "{\"count\":2.0}");
}

async fn grokbuild_request(stream: bool) -> axum::http::Request<axum::body::Body> {
    axum::http::Request::builder()
        .method("POST")
        .uri("/grokbuild/v1/responses")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"model": "gpt-5", "input": "hello", "stream": stream}).to_string(),
        ))
        .unwrap()
}

fn sse_body(events: impl IntoIterator<Item = Value>) -> String {
    events
        .into_iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect()
}

/// #8387: an upstream node that drops `arguments` and `sequence_number`.
/// Late-arguments repair still recovers what the deltas carry; only what
/// nothing can recover falls back to an empty string.
#[tokio::test]
async fn grokbuild_third_party_streaming_fills_missing_arguments_and_sequence_numbers() {
    let call = |id: &str, name: &str| json!({"type": "function_call", "id": id, "call_id": format!("call_{id}"), "name": name});
    let upstream_sse = sse_body([
        json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress"}}),
        json!({"type": "response.output_item.added", "output_index": 0, "item": call("fc_1", "shell")}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 0,
                "item_id": "fc_1", "delta": "{\"cmd\":\"ls\"}"}),
        json!({"type": "response.function_call_arguments.done", "output_index": 0, "item_id": "fc_1"}),
        json!({"type": "response.output_item.done", "output_index": 0, "item": call("fc_1", "shell")}),
        json!({"type": "response.output_item.added", "output_index": 1, "sequence_number": 40,
                "item": call("fc_2", "noop")}),
        json!({"type": "response.output_item.done", "output_index": 1, "item": call("fc_2", "noop")}),
        json!({"type": "response.completed", "response": {
            "id": "resp_1", "status": "completed", "model": "gpt-5",
            "output": [call("fc_1", "shell"), call("fc_2", "noop")],
            "usage": {"input_tokens": 3, "output_tokens": 2}
        }}),
    ]);

    let (addr, server) =
        spawn_mock_responses_upstream(Some("text/event-stream"), upstream_sse).await;
    let (state, _) = state_with_third_party_grokbuild_provider(addr).await;
    let response = handle_grokbuild_responses(State(state), grokbuild_request(true).await)
        .await
        .unwrap();
    let (_, events) = body_and_events(response).await;
    server.abort();

    let types: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        [
            "response.created",
            "response.output_item.added",
            "response.function_call_arguments.delta",
            "response.function_call_arguments.done",
            "response.output_item.done",
            "response.output_item.added",
            "response.output_item.done",
            "response.completed",
        ]
    );
    // fc_1: repaired from its delta before the empty-string fallback runs.
    assert_eq!(events[1]["item"]["arguments"], "");
    assert_eq!(events[3]["arguments"], "{\"cmd\":\"ls\"}");
    assert_eq!(events[4]["item"]["arguments"], "{\"cmd\":\"ls\"}");
    // fc_2: nothing to recover from, so the required field becomes "".
    assert_eq!(events[5]["item"]["arguments"], "");
    assert_eq!(events[6]["item"]["arguments"], "");
    // `response.completed` carries no arguments for either call; fill both.
    assert_eq!(events[7]["response"]["output"][0]["arguments"], "");
    assert_eq!(events[7]["response"]["output"][1]["arguments"], "");
    // The upstream's own number is kept and later fills continue after it.
    let sequence: Vec<Value> = events
        .iter()
        .map(|e| e["sequence_number"].clone())
        .collect();
    assert_eq!(
        sequence,
        [0, 1, 2, 3, 4, 40, 41, 42].map(|n| json!(n)).to_vec()
    );
}

/// #6820 follow-up: a streaming upstream without Content-Type is still
/// SSE. It used to be buffered as JSON, fail to parse and reach Grok CLI
/// with no compatibility fields filled.
#[tokio::test]
async fn grokbuild_third_party_streaming_without_content_type_is_still_rewritten() {
    let upstream_sse = sse_body([
        json!({"type": "response.content_part.added", "output_index": 0, "content_index": 0,
                "item_id": "msg_1", "part": {"type": "output_text", "text": ""}}),
        json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0,
                "item_id": "msg_1", "delta": "hi"}),
        json!({"type": "response.completed", "response": {
            "id": "resp_1", "status": "completed", "model": "gpt-5",
            "output": [{"type": "message", "id": "msg_1", "role": "assistant",
                "status": "completed", "content": [{"type": "output_text", "text": "hi"}]}],
            "usage": {"input_tokens": 3, "output_tokens": 2}
        }}),
    ]);

    let (addr, server) = spawn_mock_responses_upstream(None, upstream_sse).await;
    let (state, _) = state_with_third_party_grokbuild_provider(addr).await;
    let response = handle_grokbuild_responses(State(state), grokbuild_request(true).await)
        .await
        .unwrap();
    let (_, events) = body_and_events(response).await;
    server.abort();

    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["part"]["annotations"], json!([]));
    assert_eq!(
        events[2]["response"]["output"][0]["content"][0]["annotations"],
        json!([])
    );
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["sequence_number"], index, "{event}");
    }
}

#[tokio::test]
async fn grokbuild_third_party_nonstream_fills_missing_function_call_arguments() {
    let upstream_json = json!({
        "id": "resp_3",
        "status": "completed",
        "model": "gpt-5",
        "output": [
            {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "noop"},
            {"type": "function_call", "id": "fc_2", "call_id": "call_2", "name": "shell",
                "arguments": "{\"cmd\":\"ls\"}"}
        ],
        "usage": {"input_tokens": 4, "output_tokens": 2}
    });

    let (addr, server) =
        spawn_mock_responses_upstream(Some("application/json"), upstream_json.to_string()).await;
    let (state, _) = state_with_third_party_grokbuild_provider(addr).await;
    let response = handle_grokbuild_responses(State(state), grokbuild_request(false).await)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    server.abort();

    let output: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(output["output"][0]["arguments"], "");
    assert_eq!(output["output"][1]["arguments"], "{\"cmd\":\"ls\"}");
    // Non-stream bodies are not SSE events and get no sequence number.
    assert!(output.get("sequence_number").is_none());
}
