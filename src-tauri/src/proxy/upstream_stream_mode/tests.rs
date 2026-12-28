use super::*;
use http::{HeaderMap, HeaderValue, StatusCode};

fn provider_with_mode(mode: Option<&str>) -> Provider {
    let mut provider = Provider::with_id(
        "p".to_string(),
        "P".to_string(),
        json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
        None,
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        upstream_stream_mode: mode.map(str::to_string),
        ..Default::default()
    });
    provider
}

fn events(text: &str) -> Vec<(String, Value)> {
    sse_events(text)
}

#[test]
fn mode_follows_meta_and_ignores_unknown_values() {
    assert_eq!(
        UpstreamStreamMode::for_provider(&provider_with_mode(Some("stream"))),
        Some(UpstreamStreamMode::Stream)
    );
    assert_eq!(
        UpstreamStreamMode::for_provider(&provider_with_mode(Some("nonStream"))),
        Some(UpstreamStreamMode::NonStream)
    );
    assert_eq!(
        UpstreamStreamMode::for_provider(&provider_with_mode(Some("auto"))),
        None
    );
    assert_eq!(
        UpstreamStreamMode::for_provider(&provider_with_mode(None)),
        None
    );
}

#[test]
fn only_conversation_endpoints_are_rewritten() {
    assert!(is_conversation_endpoint(
        &AppType::Claude,
        "/v1/messages?beta=true"
    ));
    assert!(!is_conversation_endpoint(
        &AppType::Claude,
        "/v1/messages/count_tokens"
    ));
    assert!(is_conversation_endpoint(
        &AppType::ClaudeDesktop,
        "/v1/messages"
    ));
    assert!(is_conversation_endpoint(&AppType::Codex, "/v1/responses"));
    assert!(is_conversation_endpoint(
        &AppType::Codex,
        "/v1/chat/completions"
    ));
    assert!(!is_conversation_endpoint(
        &AppType::Codex,
        "/v1/responses/compact"
    ));
    assert!(is_conversation_endpoint(
        &AppType::GrokBuild,
        "/v1/responses"
    ));
    assert!(is_conversation_endpoint(
        &AppType::Gemini,
        "/v1beta/models/gemini-2.5-pro:streamGenerateContent?alt=sse"
    ));
    assert!(!is_conversation_endpoint(
        &AppType::Gemini,
        "/v1beta/models/gemini-2.5-pro:countTokens"
    ));
    assert!(!is_conversation_endpoint(&AppType::Agy, "/v1/messages"));
    assert!(!is_conversation_endpoint(&AppType::Agy, "/v1/models"));
    assert!(!is_conversation_endpoint(&AppType::Agy, "/v1beta/models"));
    assert!(!is_conversation_endpoint(
        &AppType::Agy,
        "/v1beta/models/g:countTokens"
    ));
}

#[test]
fn non_stream_rewrite_sets_flag_and_drops_stream_options() {
    let mut body = json!({"model": "m", "stream": true, "stream_options": {"include_usage": true}});
    let endpoint = rewrite_request(
        UpstreamStreamMode::NonStream,
        "/v1/chat/completions",
        &mut body,
    );
    assert_eq!(endpoint, "/v1/chat/completions");
    assert_eq!(body, json!({"model": "m", "stream": false}));

    let mut body = json!({"model": "m"});
    rewrite_request(UpstreamStreamMode::Stream, "/v1/messages", &mut body);
    assert_eq!(body["stream"], true);
}

#[test]
fn gemini_rewrite_switches_method_and_alt_param() {
    let mut body = json!({"contents": []});
    assert_eq!(
        rewrite_request(
            UpstreamStreamMode::NonStream,
            "/v1beta/models/g:streamGenerateContent?alt=sse&key=k",
            &mut body,
        ),
        "/v1beta/models/g:generateContent?key=k"
    );
    assert_eq!(
        rewrite_request(
            UpstreamStreamMode::Stream,
            "/v1beta/models/g:generateContent",
            &mut body,
        ),
        "/v1beta/models/g:streamGenerateContent?alt=sse"
    );
    // Gemini CLI 的请求体里没有 stream，也不该加。
    assert_eq!(body, json!({"contents": []}));
    assert!(client_wants_streaming(
        "/v1beta/models/g:streamGenerateContent?alt=sse",
        &body
    ));
    assert!(!client_wants_streaming(
        "/v1beta/models/g:generateContent",
        &body
    ));
}

fn sample_anthropic_message() -> Value {
    json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "claude-x",
        "content": [
            {"type": "thinking", "thinking": "think first", "signature": "sig"},
            {"type": "text", "text": "hello"},
            {"type": "tool_use", "id": "toolu_1", "name": "read", "input": {"path": "a.txt"}},
            {"type": "redacted_thinking", "data": "opaque"}
        ],
        "stop_reason": "tool_use",
        "stop_sequence": null,
        "usage": {"input_tokens": 10, "output_tokens": 7, "cache_read_input_tokens": 3}
    })
}

#[test]
fn anthropic_message_round_trips_through_synthesized_sse() {
    let message = sample_anthropic_message();
    let sse = anthropic_message_to_sse(&message);
    let parsed = events(&sse);
    let names: Vec<&str> = parsed.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names.first(), Some(&"message_start"));
    assert_eq!(names.last(), Some(&"message_stop"));
    assert_eq!(
        names
            .iter()
            .filter(|name| **name == "content_block_start")
            .count(),
        4
    );

    let start = &parsed[0].1;
    assert_eq!(start["message"]["content"], json!([]));
    assert_eq!(start["message"]["usage"]["output_tokens"], 0);
    assert_eq!(start["message"]["usage"]["input_tokens"], 10);

    assert_eq!(anthropic_sse_to_message(&sse).unwrap(), message);
}

#[test]
fn anthropic_aggregation_rejects_truncated_and_error_streams() {
    let sse = anthropic_message_to_sse(&sample_anthropic_message());
    let truncated = sse.split("event: message_delta").next().unwrap();
    assert!(anthropic_sse_to_message(truncated).is_err());

    let error = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n";
    let err = anthropic_sse_to_message(error).unwrap_err();
    assert!(err.to_string().contains("busy"));
}

#[test]
fn chat_completion_round_trips_through_synthesized_sse() {
    let completion = json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "created": 1,
        "model": "gpt-x",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "hello",
                "reasoning_content": "because",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "read", "arguments": "{\"path\":\"a\"}"}
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 4, "total_tokens": 9}
    });
    let sse = chat_completion_to_sse(&completion);
    assert!(sse.ends_with("data: [DONE]\n\n"));

    let aggregated = crate::proxy::handlers::chat_sse_to_response_value(&sse).unwrap();
    let message = &aggregated["choices"][0]["message"];
    assert_eq!(message["content"], "hello");
    assert_eq!(message["tool_calls"][0]["id"], "call_1");
    assert_eq!(
        message["tool_calls"][0]["function"]["arguments"],
        "{\"path\":\"a\"}"
    );
    assert_eq!(aggregated["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(aggregated["usage"]["completion_tokens"], 4);
}

fn sample_response() -> Value {
    json!({
        "id": "resp_1",
        "object": "response",
        "status": "completed",
        "model": "gpt-x",
        "output": [
            {"type": "reasoning", "id": "rs_1", "summary": [{"type": "summary_text", "text": "plan"}], "encrypted_content": "enc"},
            {"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
                "content": [{"type": "output_text", "text": "hello", "annotations": []}]},
            {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "read",
                "arguments": "{\"path\":\"a\"}", "status": "completed"}
        ],
        "usage": {"input_tokens": 5, "output_tokens": 4}
    })
}

#[test]
fn responses_round_trip_through_synthesized_sse() {
    let response = sample_response();
    let sse = responses_to_sse(&response);
    let parsed = events(&sse);
    assert_eq!(parsed[0].0, "response.created");
    assert_eq!(parsed[0].1["response"]["status"], "in_progress");
    assert_eq!(parsed.last().unwrap().0, "response.completed");
    let sequence: Vec<u64> = parsed
        .iter()
        .map(|(_, data)| data["sequence_number"].as_u64().unwrap())
        .collect();
    assert_eq!(sequence, (0..parsed.len() as u64).collect::<Vec<_>>());
    assert!(parsed
        .iter()
        .any(|(name, data)| name == "response.output_text.delta" && data["delta"] == "hello"));
    assert!(parsed.iter().any(
        |(name, data)| name == "response.function_call_arguments.delta"
            && data["delta"] == "{\"path\":\"a\"}"
    ));

    assert_eq!(
        crate::proxy::handlers::responses_sse_to_response_value(&sse).unwrap(),
        response
    );
}

#[test]
fn incomplete_response_ends_with_incomplete_event() {
    let mut response = sample_response();
    response["status"] = json!("incomplete");
    let sse = responses_to_sse(&response);
    assert_eq!(events(&sse).last().unwrap().0, "response.incomplete");
}

#[test]
fn gemini_chunks_merge_text_and_keep_function_calls() {
    let chunks = [
        json!({"candidates": [{"index": 0, "content": {"role": "model", "parts": [{"text": "thinking ", "thought": true}]}}]}),
        json!({"candidates": [{"index": 0, "content": {"role": "model", "parts": [{"text": "more", "thought": true}, {"text": "Hel"}]}}]}),
        json!({"candidates": [{"index": 0, "content": {"role": "model", "parts": [{"text": "lo"}, {"functionCall": {"name": "read", "args": {"p": 1}}}]}, "finishReason": "STOP"}],
            "usageMetadata": {"promptTokenCount": 3, "candidatesTokenCount": 2}, "modelVersion": "g"}),
    ];
    let sse: String = chunks.iter().map(data_event).collect();
    let merged = gemini_sse_to_response(&sse).unwrap();
    assert_eq!(
        merged["candidates"][0]["content"]["parts"],
        json!([
            {"text": "thinking more", "thought": true},
            {"text": "Hello"},
            {"functionCall": {"name": "read", "args": {"p": 1}}}
        ])
    );
    assert_eq!(merged["candidates"][0]["finishReason"], "STOP");
    assert_eq!(merged["usageMetadata"]["candidatesTokenCount"], 2);
    assert_eq!(merged["modelVersion"], "g");

    let single = gemini_response_to_sse(&merged);
    assert_eq!(gemini_sse_to_response(&single).unwrap(), merged);
}

fn json_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(http::header::CONTENT_LENGTH, HeaderValue::from_static("1"));
    headers
}

async fn body_text(response: ProxyResponse) -> String {
    let bytes = response
        .bytes_with_limit(MAX_RESPONSE_BODY_BYTES)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn streaming_client_gets_sse_from_json_upstream() {
    let response = ProxyResponse::buffered(
        StatusCode::OK,
        json_headers(),
        Bytes::from(sample_anthropic_message().to_string()),
    );
    let restored = restore_client_shape(response, true, UpstreamWire::AnthropicMessages, None)
        .await
        .unwrap();
    assert!(restored.is_sse());
    assert!(restored
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .is_none());
    let text = body_text(restored).await;
    assert_eq!(
        anthropic_sse_to_message(&text).unwrap(),
        sample_anthropic_message()
    );
}

#[tokio::test]
async fn non_streaming_client_gets_json_from_sse_upstream_even_without_header() {
    let sse = responses_to_sse(&sample_response());
    // 有的网关回 SSE 却不标 Content-Type。
    let response = ProxyResponse::buffered(StatusCode::OK, HeaderMap::new(), Bytes::from(sse));
    let restored = restore_client_shape(response, false, UpstreamWire::OpenAiResponses, None)
        .await
        .unwrap();
    assert!(restored.is_json());
    let value: Value = serde_json::from_str(&body_text(restored).await).unwrap();
    assert_eq!(value, sample_response());
}

#[tokio::test]
async fn gzip_json_is_decoded_before_synthesis() {
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;

    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(sample_anthropic_message().to_string().as_bytes())
        .unwrap();
    let mut headers = json_headers();
    headers.insert(
        http::header::CONTENT_ENCODING,
        HeaderValue::from_static("gzip"),
    );
    let response = ProxyResponse::buffered(
        StatusCode::OK,
        headers,
        Bytes::from(encoder.finish().unwrap()),
    );
    let restored = restore_client_shape(response, true, UpstreamWire::AnthropicMessages, None)
        .await
        .unwrap();
    assert!(restored
        .headers()
        .get(http::header::CONTENT_ENCODING)
        .is_none());
    assert!(anthropic_sse_to_message(&body_text(restored).await).is_ok());
}

#[tokio::test]
async fn unparseable_body_is_handed_back_unchanged() {
    let response = ProxyResponse::buffered(
        StatusCode::OK,
        json_headers(),
        Bytes::from_static(b"<html>oops</html>"),
    );
    let restored = restore_client_shape(response, true, UpstreamWire::OpenAiChat, None)
        .await
        .unwrap();
    assert!(restored.is_json());
    assert_eq!(body_text(restored).await, "<html>oops</html>");
}

#[tokio::test]
async fn sse_that_fails_to_aggregate_is_an_error() {
    let response = ProxyResponse::buffered(
        StatusCode::OK,
        HeaderMap::new(),
        Bytes::from_static(
            b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{}}\n\n",
        ),
    );
    assert!(
        restore_client_shape(response, false, UpstreamWire::AnthropicMessages, None)
            .await
            .is_err()
    );
}
