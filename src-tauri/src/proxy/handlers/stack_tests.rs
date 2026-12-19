//! Stack 模型的入口：解不出来的带前缀 id 按客户端协议报错，不回落到默认路由；
//! `/v1/models` 按请求方返回各自的形状。
use super::*;
use crate::database::Database;
use std::sync::Arc;

fn proxy_state() -> ProxyState {
    ProxyState::for_test(Arc::new(Database::memory().expect("memory db")))
}

fn post(path: &str, model: &str) -> axum::extract::Request {
    axum::http::Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({ "model": model, "messages": [], "input": [] }).to_string(),
        ))
        .unwrap()
}

async fn json_of(response: axum::response::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn gemini_http_overflow_reaches_codex_as_a_failed_stream() {
    let state = proxy_state();
    let model = "ccs-gemini/gemini-3.8-flash-high";
    let provider =
        crate::provider::Provider::with_id("gemini".into(), "Gemini".into(), json!({}), None);
    let ctx = RequestContext::new(
        &state,
        &json!({}),
        &axum::http::HeaderMap::new(),
        AppType::Codex,
        "Codex",
        "codex",
        Some(crate::mode::stack::StackTarget {
            provider,
            upstream_model: "gemini-3.8-flash-high".into(),
            original_model: model.into(),
        }),
    )
    .await
    .unwrap();
    let error = ProxyError::UpstreamError {
            status: 400,
            body: Some(json!({ "error": {
                "code": 400, "status": "INVALID_ARGUMENT",
                "message": "The input token count exceeds the maximum number of tokens allowed 1048576."
            } }).to_string()),
        };
    for endpoint in ["/responses", "/v1/responses?beta=true"] {
        let response = build_codex_proxy_error_response(&ctx, endpoint, &error, true).unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let sse = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(sse.starts_with("event: response.failed\n"));
        let data = sse
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap();
        let event: Value = serde_json::from_str(data).unwrap();
        assert_eq!(event["type"], "response.failed");
        assert_eq!(event["response"]["status"], "failed");
        assert_eq!(event["response"]["model"], model);
        assert_eq!(
            event["response"]["error"]["code"],
            "context_length_exceeded"
        );
        assert_eq!(event["response"]["error"]["upstream_status"], 400);
        assert!(!sse.contains("response.completed"));
    }
    // JSON consumers and other endpoints retain HTTP errors.
    for (endpoint, stream) in [
        ("/responses", false),
        ("/responses/compact", true),
        ("/chat/completions", true),
    ] {
        let response = build_codex_proxy_error_response(&ctx, endpoint, &error, stream).unwrap();
        let (status, body) = json_of(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "context_length_exceeded");
    }
    let unrelated = ProxyError::UpstreamError {
        status: 400,
        body: Some(json!({ "error": { "code": 400, "message": "Invalid API key" } }).to_string()),
    };
    let response = build_codex_proxy_error_response(&ctx, "/responses", &unrelated, true).unwrap();
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], 400);
}

#[tokio::test]
async fn unresolvable_stacked_ids_are_rejected_in_the_clients_protocol() {
    // 名单为空、没有任何供应商：回落到默认路由的话会报「没有供应商」，而不是 400。
    let state = proxy_state();

    let response = handle_messages(
        State(state.clone()),
        post("/v1/messages", "ccs-claude-kimi--kimi-k3"),
    )
    .await
    .expect("response");
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("ccs-claude-kimi--kimi-k3"));

    for response in [
        handle_responses(
            State(state.clone()),
            post("/v1/responses", "ccs-kimi/kimi-k3"),
        )
        .await
        .expect("responses"),
        handle_responses_compact(
            State(state.clone()),
            post("/v1/responses/compact", "ccs-kimi/kimi-k3"),
        )
        .await
        .expect("compact"),
        handle_chat_completions(
            State(state.clone()),
            post("/v1/chat/completions", "ccs-kimi/kimi-k3"),
        )
        .await
        .expect("chat"),
    ] {
        let (status, body) = json_of(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["type"], "invalid_request_error");
        assert_eq!(body["error"]["code"], "model_not_found");
    }

    // 普通模型名照旧走代理路由（这里没有供应商，所以是路由那边的错误）。
    let routed = handle_messages(
        State(state.clone()),
        post("/v1/messages", "claude-sonnet-5"),
    )
    .await;
    assert!(routed.is_err());
    let routed = handle_grokbuild_responses(
        State(state),
        post("/grokbuild/v1/responses", "ccs-kimi/kimi-k3"),
    )
    .await;
    assert!(routed.is_err(), "Grok Build model ids are not decoded");
}

#[tokio::test]
async fn stacked_requests_go_to_one_provider_without_failover_timeouts() {
    let state = proxy_state();
    // 应用开了故障转移、配了很短的超时，队列里还有别家。
    let mut config = state
        .db
        .get_proxy_config_for_app(&AppType::Claude)
        .await
        .unwrap();
    config.auto_failover_enabled = true;
    config.max_retries = 3;
    config.non_streaming_timeout = 1;
    config.streaming_first_byte_timeout = 1;
    config.streaming_idle_timeout = 1;
    state.db.update_proxy_config_for_app(config).await.unwrap();
    let kimi = crate::provider::Provider::with_id(
        "kimi".to_string(),
        "Kimi".to_string(),
        json!({ "env": { "ANTHROPIC_MODEL": "kimi-k3" } }),
        None,
    );
    let target = crate::mode::stack::StackTarget {
        provider: kimi,
        upstream_model: "kimi-k3".to_string(),
        original_model: "ccs-claude-kimi--kimi-k3".to_string(),
    };
    let body = json!({ "model": "kimi-k3", "messages": [] });

    let ctx = RequestContext::new(
        &state,
        &body,
        &axum::http::HeaderMap::new(),
        AppType::Claude,
        "Claude",
        "claude",
        Some(target),
    )
    .await
    .expect("context");

    assert!(ctx.is_stack);
    assert_eq!(
        ctx.get_providers()
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>(),
        vec!["kimi"]
    );
    assert_eq!(ctx.request_model, "ccs-claude-kimi--kimi-k3");
    assert!(!ctx.app_config.auto_failover_enabled);
    let streaming = ctx.streaming_timeout_config();
    assert_eq!(
        (streaming.first_byte_timeout, streaming.idle_timeout),
        (0, 0)
    );
}

#[test]
fn claude_model_discovery_is_told_apart_from_the_codex_catalog_probe() {
    let uri = |text: &str| text.parse::<axum::http::Uri>().unwrap();
    let mut anthropic = axum::http::HeaderMap::new();
    anthropic.insert("anthropic-version", "2023-06-01".parse().unwrap());
    let none = axum::http::HeaderMap::new();

    assert!(is_claude_model_discovery(
        &uri("/v1/models?limit=1000"),
        &anthropic
    ));
    assert!(is_claude_model_discovery(&uri("/v1/models"), &anthropic));
    assert!(is_claude_model_discovery(
        &uri("/v1/models?limit=1000"),
        &none
    ));
    assert!(!is_claude_model_discovery(
        &uri("/v1/models?client_version=0.158.0"),
        &none
    ));
    assert!(!is_claude_model_discovery(&uri("/v1/models"), &none));
}

#[tokio::test]
async fn claude_model_discovery_lists_nothing_outside_proxy_mode() {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("anthropic-version", "2023-06-01".parse().unwrap());
    let response = handle_models(
        State(proxy_state()),
        "/v1/models?limit=1000".parse().unwrap(),
        headers,
    )
    .await
    .expect("models");
    let (_, body) = json_of(response).await;
    assert_eq!(body, json!({ "data": [], "has_more": false }));
}

#[tokio::test]
async fn read_request_body_limited_rejects_oversized_body_with_413() {
    let ok = read_request_body_limited(axum::body::Body::from(vec![b'a'; 1024]), 1024)
        .await
        .expect("body within limit succeeds");
    assert_eq!(ok.len(), 1024);

    let err = read_request_body_limited(axum::body::Body::from(vec![b'a'; 1025]), 1024)
        .await
        .expect_err("body exceeding limit must be rejected");
    assert!(matches!(err, ProxyError::RequestBodyTooLarge(1024)));
    assert_eq!(err.into_response().status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[test]
fn decode_codex_request_body_rejects_decompression_bomb_with_413() {
    use std::io::Write;

    let mut enc = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
    enc.write_all(&vec![b'0'; 2 * 1024 * 1024]).unwrap();
    let compressed = enc.finish().unwrap();
    assert!(compressed.len() < 4096, "bomb payload should stay tiny");

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::CONTENT_ENCODING,
        axum::http::HeaderValue::from_static("zstd"),
    );

    let err =
        decode_codex_request_body_with_limit(&mut headers, Bytes::from(compressed), 64 * 1024)
            .expect_err("decompression bomb must be rejected");
    assert!(matches!(err, ProxyError::RequestBodyTooLarge(65536)));
    assert_eq!(err.into_response().status(), StatusCode::PAYLOAD_TOO_LARGE);
}

/// 客户端发来的请求体不是合法 JSON 属于请求错误（400），不是代理内部错误（500）：
/// 5xx 会让 Claude Code / Codex 反复重试，还会被当成代理故障记录。
#[tokio::test]
async fn malformed_json_request_body_is_rejected_with_400() {
    fn malformed(path: &str) -> axum::extract::Request {
        axum::http::Request::builder()
            .method("POST")
            .uri(path)
            .header("content-type", "application/json")
            .body(axum::body::Body::from("{\"model\":"))
            .unwrap()
    }
    let state = proxy_state();
    let results = [
        (
            "messages",
            handle_messages(State(state.clone()), malformed("/v1/messages")).await,
        ),
        (
            "responses",
            handle_responses(State(state.clone()), malformed("/v1/responses")).await,
        ),
        (
            "chat",
            handle_chat_completions(State(state.clone()), malformed("/v1/chat/completions")).await,
        ),
        (
            "gemini",
            handle_gemini(
                State(state.clone()),
                "/v1beta/models/gemini-x:generateContent".parse().unwrap(),
                malformed("/v1beta/models/gemini-x:generateContent"),
            )
            .await,
        ),
        (
            "agy",
            handle_agy(
                State(state),
                "/agy/v1beta/models/gemini-x:generateContent"
                    .parse()
                    .unwrap(),
                malformed("/agy/v1beta/models/gemini-x:generateContent"),
            )
            .await,
        ),
    ];
    for (name, result) in results {
        let err = result.expect_err(name);
        assert!(
            matches!(err, ProxyError::InvalidRequest(_)),
            "{name}: expected InvalidRequest, got {err:?}"
        );
        assert_eq!(
            err.into_response().status(),
            StatusCode::BAD_REQUEST,
            "{name}"
        );
    }
}

#[test]
fn codex_gemini_usage_keeps_billing_when_generation_timing_is_unavailable() {
    let event = |output_type, reasoning_tokens| {
        json!({
            "type": "response.completed",
            "response": {
                "status": "completed",
                "output": [{ "type": output_type }],
                "usage": {
                    "input_tokens": 120000,
                    "input_tokens_details": { "cached_tokens": 100000 },
                    "output_tokens": 250,
                    "output_tokens_details": { "reasoning_tokens": reasoning_tokens }
                }
            }
        })
    };
    let plain_text = [event("message", 0)];
    let hidden_thinking = [event("message", 230)];
    let tool_only = [event("function_call", 0)];
    assert_eq!(
        CodexStreamTiming::Gemini.first_token_ms(&plain_text, Some(250)),
        Some(250)
    );
    assert_eq!(
        CodexStreamTiming::BufferedGemini.first_token_ms(&plain_text, Some(250)),
        None
    );
    for events in [hidden_thinking, tool_only] {
        assert_eq!(
            CodexStreamTiming::Gemini.first_token_ms(&events, Some(250)),
            None
        );
        let usage = TokenUsage::from_codex_stream_events_auto(&events).unwrap();
        assert_eq!(usage.input_tokens, 120000);
        assert_eq!(usage.cache_read_tokens, 100000);
        assert_eq!(usage.output_tokens, 250);
    }
}

/// Real end-to-end HTTP test across `handle_codex_responses` -> `RequestForwarder`
/// -> local TCP mock Gemini Native server:
/// - verifies `/v1beta/models/{model}:streamGenerateContent?alt=sse` URL & `x-goog-api-key`
/// - verifies Codex client fingerprint headers are stripped
/// - verifies multi-turn streaming tool call + `thoughtSignature` shadow replay
/// - verifies mid-conversation `developer` message stays in place (prefix-cache byte stability)
/// - verifies `usageMetadata.cachedContentTokenCount` -> `usage.input_tokens_details.cached_tokens`
#[tokio::test]
async fn e2e_codex_gemini_native_streaming_replay_and_buffered_responses() {
    use axum::{extract::State as AxumState, routing::post, Router};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Recorded {
        requests: Arc<Mutex<Vec<(String, axum::http::HeaderMap, Value)>>>,
    }

    let recorded = Recorded::default();
    let app = Router::new()
            .route(
                "/v1beta/models/:model_action",
                post(
                    |AxumState(rec): AxumState<Recorded>,
                     uri: axum::http::Uri,
                     headers: axum::http::HeaderMap,
                     Json(body): Json<Value>| async move {
                        let turn_idx = {
                            let mut guard = rec.requests.lock().unwrap();
                            guard.push((uri.to_string(), headers, body));
                            guard.len()
                        };
                        // Some relays return JSON even when streaming was requested.
                        if turn_idx == 2 {
                            return Json(json!({
                                "candidates": [{ "content": { "parts": [{ "text": "All done." }] }, "finishReason": "STOP" }],
                                "usageMetadata": { "promptTokenCount": 205000, "cachedContentTokenCount": 201000,
                                    "candidatesTokenCount": 15, "thoughtsTokenCount": 10, "totalTokenCount": 205025 }
                            })).into_response();
                        }
                        if turn_idx == 5 {
                            return Json(json!({
                                "responseId": "failed-compact",
                                "candidates": [],
                                "usageMetadata": { "promptTokenCount": 123, "thoughtsTokenCount": 7 }
                            })).into_response();
                        }
                        let sse = if turn_idx == 1 {
                            concat!(
                                "data: {\"responseId\":\"gem_1\",\"modelVersion\":\"gemini-4-pro\",\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"thought\":true,\"text\":\"Plan\"}]}}]}\n\n",
                                "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"functionCall\":{\"name\":\"read_file\",\"args\":{\"path\":\"README.md\"}},\"thoughtSignature\":\"sig-turn-1\"}]},\"finishReason\":\"STOP\"}]}\n\n",
                                "data: {\"candidates\":[],\"usageMetadata\":{\"promptTokenCount\":120000,\"cachedContentTokenCount\":0,\"candidatesTokenCount\":25,\"thoughtsTokenCount\":40,\"totalTokenCount\":120065}}\n\n"
                            )
                        } else {
                            concat!(
                                "data: {\"responseId\":\"gem_2\",\"modelVersion\":\"gemini-4-pro\",\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"All done.\"}]},\"finishReason\":\"STOP\"}]}\n\n",
                                "data: {\"candidates\":[],\"usageMetadata\":{\"promptTokenCount\":205000,\"cachedContentTokenCount\":201000,\"candidatesTokenCount\":15,\"thoughtsTokenCount\":10,\"totalTokenCount\":205025}}\n\n"
                            )
                        };
                        (
                            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                            sse,
                        ).into_response()
                    },
                ),
            )
            .with_state(recorded.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let state = proxy_state();
    let mut provider = crate::provider::Provider::with_id(
        "codex-gemini-native-e2e".to_string(),
        "Gemini Native Relay".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "gem-relay-secret-key" },
            "config": format!(
                "model_provider = \"custom\"\nmodel = \"gemini-4-pro\"\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"http://{addr}\"\nwire_api = \"responses\"\n"
            )
        }),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("gemini_native".to_string()),
        ..Default::default()
    });
    state.db.save_provider(&AppType::Codex, &provider).unwrap();
    state
        .db
        .set_current_provider(&AppType::Codex, &provider.id)
        .unwrap();
    let mut proxy_cfg = state
        .db
        .get_proxy_config_for_app(&AppType::Codex)
        .await
        .unwrap();
    proxy_cfg.enabled = true;
    state
        .db
        .update_proxy_config_for_app(proxy_cfg)
        .await
        .unwrap();

    let parse_sse = |body: Bytes| -> Vec<Value> {
        let mut events = Vec::new();
        for block in SseBlocks::new(std::str::from_utf8(&body).unwrap()) {
            let data = block
                .lines()
                .filter_map(|line| strip_sse_field(line, "data"))
                .collect::<Vec<_>>()
                .join("\n");
            if !data.is_empty() && data.trim() != "[DONE]" {
                let event: Value = serde_json::from_str(&data).unwrap();
                assert_eq!(event["sequence_number"], events.len());
                events.push(event);
            }
        }
        events
    };

    let session_id = "01950000-0000-7000-8000-000000000001";
    let make_req = |path: &str, body: Value| {
        axum::http::Request::builder()
            .method(axum::http::Method::POST)
            .uri(path)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .header("authorization", "Bearer PROXY_MANAGED")
            .header("session_id", session_id)
            .header("originator", "codex_cli_rs")
            .header("x-codex-turn", "1")
            .body(axum::body::Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap()
    };

    // Turn 1: streaming tool call
    let turn1_body = json!({
        "model": "gpt-5.4",
        "stream": true,
        "instructions": "You are Codex.",
        "reasoning": { "effort": "medium" },
        "tools": [{
            "type": "function",
            "name": "read_file",
            "parameters": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }
        }],
        "input": [
            { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "Repo rules" }] },
            { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Read README" }] }
        ]
    });
    let resp1 = handle_responses(State(state.clone()), make_req("/v1/responses", turn1_body))
        .await
        .expect("turn 1 response");
    assert_eq!(resp1.status(), StatusCode::OK);
    let events1 = parse_sse(resp1.into_body().collect().await.unwrap().to_bytes());
    let completed1 = events1
        .iter()
        .find(|e| e["type"] == "response.completed")
        .expect("turn 1 completed event");
    let fn_call = completed1["response"]["output"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call")
        .expect("function_call item");
    let call_id = fn_call["call_id"].as_str().unwrap().to_string();
    assert_eq!(fn_call["name"], "read_file");

    // Turn 2: replays function_call + output + mid-conversation developer turn
    let turn2_body = json!({
        "model": "gpt-5.4",
        "stream": true,
        "instructions": "You are Codex.",
        "reasoning": { "effort": "medium" },
        "tools": [{
            "type": "function",
            "name": "read_file",
            "parameters": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }
        }],
        "input": [
            { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "Repo rules" }] },
            { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Read README" }] },
            { "type": "function_call", "call_id": call_id, "name": "read_file", "arguments": "{\"path\":\"README.md\"}" },
            { "type": "function_call_output", "call_id": call_id, "output": "# CC Switch" },
            { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "<turn_budget>5000</turn_budget>" }] }
        ]
    });
    let resp2 = handle_responses(State(state.clone()), make_req("/v1/responses", turn2_body))
        .await
        .expect("turn 2 response");
    assert_eq!(resp2.status(), StatusCode::OK);
    let events2 = parse_sse(resp2.into_body().collect().await.unwrap().to_bytes());
    let completed2 = events2
        .iter()
        .find(|e| e["type"] == "response.completed")
        .expect("turn 2 completed event");
    assert_eq!(completed2["response"]["usage"]["input_tokens"], 205000);
    assert_eq!(
        completed2["response"]["usage"]["input_tokens_details"]["cached_tokens"],
        201000
    );
    assert_eq!(completed2["response"]["usage"]["output_tokens"], 25);
    assert_eq!(
        completed2["response"]["usage"]["output_tokens_details"]["reasoning_tokens"],
        10
    );

    let captured = recorded.requests.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    // Model was substituted from provider config ("gemini-4-pro") into the URL.
    assert_eq!(
        captured[0].0,
        "/v1beta/models/gemini-4-pro:streamGenerateContent?alt=sse"
    );
    // Auth header uses x-goog-api-key and Codex fingerprint headers are stripped.
    assert_eq!(
        captured[0].1.get("x-goog-api-key").unwrap(),
        "gem-relay-secret-key"
    );
    assert!(captured[0].1.get("originator").is_none());
    assert!(captured[0].1.get("x-codex-turn").is_none());
    assert_eq!(
        captured[0].2["generationConfig"]["thinkingConfig"],
        json!({ "thinkingLevel": "medium" })
    );
    // Prefix-cache stability: systemInstruction and contents[0] are identical across turns.
    assert_eq!(
        captured[0].2["systemInstruction"],
        captured[1].2["systemInstruction"]
    );
    assert_eq!(captured[0].2["contents"][0], captured[1].2["contents"][0]);
    // thoughtSignature from turn 1 was replayed on turn 2's functionCall part.
    assert_eq!(
        captured[1].2["contents"][1]["parts"][0]["thoughtSignature"],
        "sig-turn-1"
    );
    // Mid-conversation developer turn stayed in place after functionResponse.
    assert_eq!(captured[1].2["contents"][3]["role"], "user");
    assert_eq!(
        captured[1].2["contents"][3]["parts"][0]["text"],
        "<turn_budget>5000</turn_budget>"
    );

    let response = handle_responses(
        State(state.clone()),
        make_req(
            "/v1/responses",
            json!({ "model": "gpt-5.4", "input": "Say hello" }),
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        response.headers()[axum::http::header::CONTENT_TYPE],
        "application/json"
    );
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let response: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(response["output"][0]["content"][0]["text"], "All done.");
    assert_eq!(
        response["usage"]["input_tokens_details"]["cached_tokens"],
        201000
    );

    let compact = handle_responses_compact(
        State(state.clone()),
        make_req(
            "/v1/responses/compact",
            json!({
                "model": "gpt-5.4",
                "input": "Work in progress",
                "tools": [{ "type": "function", "name": "read_file" }]
            }),
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        compact.headers()[axum::http::header::CONTENT_TYPE],
        "application/json"
    );
    let bytes = compact.into_body().collect().await.unwrap().to_bytes();
    let compact: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(compact["object"], "response.compaction");
    assert_eq!(compact["output"].as_array().unwrap().len(), 1);
    assert_eq!(compact["output"][0]["type"], "compaction");
    assert_eq!(
        crate::proxy::providers::codex_compaction::decode_compaction_summary(
            compact["output"][0]["encrypted_content"].as_str().unwrap()
        )
        .as_deref(),
        Some("All done.")
    );

    state.config.write().await.enable_logging = true;
    let failed = handle_responses_compact(
        State(state.clone()),
        make_req(
            "/v1/responses/compact",
            json!({ "model": "gpt-5.4", "input": "More work" }),
        ),
    )
    .await;
    assert!(matches!(failed, Err(ProxyError::TransformError(_))));
    let billed: u32 = state.db.conn.lock().unwrap().query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE input_tokens = 123 AND output_tokens = 7",
            [], |row| row.get(0),
        ).unwrap();
    assert_eq!(billed, 1);

    let captured = recorded.requests.lock().unwrap();
    assert_eq!(captured[2].0, "/v1beta/models/gemini-4-pro:generateContent");
    assert_eq!(captured[3].0, "/v1beta/models/gemini-4-pro:generateContent");
    assert_eq!(
        captured[3].2["toolConfig"]["functionCallingConfig"]["mode"],
        "NONE"
    );
    assert_eq!(
        captured[3].2["contents"][1]["parts"][0]["text"],
        crate::proxy::providers::codex_compaction::COMPACT_PROMPT
    );

    server_task.abort();
}
