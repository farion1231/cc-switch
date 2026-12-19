#[test]
fn claude_response_transform_follows_the_resolved_format() {
    use super::claude_response_needs_transform;

    // Copilot defaults to converting, but a request resolved to native Messages
    // gets an Anthropic response back and must pass through untouched.
    assert!(!claude_response_needs_transform(Some("anthropic"), true));
    assert!(claude_response_needs_transform(Some("openai_chat"), true));
    assert!(claude_response_needs_transform(
        Some("openai_responses"),
        false
    ));
    assert!(claude_response_needs_transform(None, true));
    assert!(!claude_response_needs_transform(None, false));
}

use super::{
    body_looks_like_sse, chat_sse_to_response_value, classify_body_for_diagnostics,
    codex_proxy_error_json, extract_gateway_token, responses_sse_stream_to_anthropic_message,
    responses_sse_to_response_value, rewritten_sse_response_builder,
    should_use_claude_transform_streaming, transform, upstream_body_parse_error,
    validate_claude_desktop_gateway_auth_for_db, validate_claude_desktop_gateway_token,
};
use crate::database::Database;
use crate::proxy::ProxyError;
use axum::{
    http::{header::AUTHORIZATION, HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
};
use bytes::Bytes;
use http_body_util::BodyExt;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

/// 补发了压缩条目的 SSE 比上游声明的长：留着上游的 Content-Length，客户端读到那个
/// 长度就停，补上的 compaction 条目和 response.completed 都收不到。
#[test]
fn rewritten_sse_responses_drop_stale_entity_headers() {
    use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
    let mut upstream = HeaderMap::new();
    for (name, value) in [
        (header::CONTENT_TYPE, "text/event-stream"),
        (header::CONTENT_LENGTH, "421"),
        (header::CONNECTION, "keep-alive"),
    ] {
        upstream.insert(name, HeaderValue::from_static(value));
    }
    upstream.insert("x-request-id", HeaderValue::from_static("req_1"));

    let response = rewritten_sse_response_builder(StatusCode::OK, &upstream)
        .body(axum::body::Body::empty())
        .unwrap();
    let headers = response.headers();
    assert!(headers.get(header::CONTENT_LENGTH).is_none());
    assert!(headers.get(header::CONNECTION).is_none());
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    assert_eq!(headers["x-request-id"], "req_1");
}

const TEST_GATEWAY_TOKEN: &str = "ccs-0123456789abcdef0123456789abcdef";

fn authorization_headers(value: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, HeaderValue::from_str(value).unwrap());
    headers
}

fn assert_gateway_auth_rejected(result: Result<(), ProxyError>) {
    assert!(
        matches!(result, Err(ProxyError::AuthError(message)) if message == "Claude Desktop gateway authentication failed")
    );
}

#[test]
fn claude_desktop_gateway_auth_accepts_exact_token() {
    let headers = authorization_headers(&format!("Bearer {TEST_GATEWAY_TOKEN}"));
    assert!(validate_claude_desktop_gateway_token(&headers, TEST_GATEWAY_TOKEN).is_ok());

    let mut api_key = HeaderMap::new();
    api_key.insert("x-api-key", HeaderValue::from_static(TEST_GATEWAY_TOKEN));
    assert!(validate_claude_desktop_gateway_token(&api_key, TEST_GATEWAY_TOKEN).is_ok());
    api_key.insert("x-api-key", HeaderValue::from_static("wrong-token"));
    assert_gateway_auth_rejected(validate_claude_desktop_gateway_token(
        &api_key,
        TEST_GATEWAY_TOKEN,
    ));
}

#[test]
fn claude_desktop_gateway_auth_rejects_wrong_prefix_and_length() {
    let prefix = &TEST_GATEWAY_TOKEN[..TEST_GATEWAY_TOKEN.len() / 2];
    let shorter = &TEST_GATEWAY_TOKEN[..TEST_GATEWAY_TOKEN.len() - 1];
    let longer = format!("{TEST_GATEWAY_TOKEN}0");

    for token in ["wrong-token", prefix, shorter, longer.as_str()] {
        let headers = authorization_headers(&format!("Bearer {token}"));
        assert_gateway_auth_rejected(validate_claude_desktop_gateway_token(
            &headers,
            TEST_GATEWAY_TOKEN,
        ));
    }
}

#[test]
fn claude_desktop_gateway_auth_rejects_missing_malformed_and_non_utf8_headers() {
    assert_gateway_auth_rejected(validate_claude_desktop_gateway_token(
        &HeaderMap::new(),
        TEST_GATEWAY_TOKEN,
    ));

    for value in ["", "Basic abc", "Bearer", "Bearer wrong-token"] {
        assert_gateway_auth_rejected(validate_claude_desktop_gateway_token(
            &authorization_headers(value),
            TEST_GATEWAY_TOKEN,
        ));
    }

    let mut non_utf8 = HeaderMap::new();
    non_utf8.insert(AUTHORIZATION, HeaderValue::from_bytes(b"\xff").unwrap());
    assert_gateway_auth_rejected(validate_claude_desktop_gateway_token(
        &non_utf8,
        TEST_GATEWAY_TOKEN,
    ));
}

#[test]
fn claude_desktop_gateway_auth_preserves_bearer_case_and_whitespace_behavior() {
    for value in [
        format!("bearer {TEST_GATEWAY_TOKEN}"),
        format!("Bearer   {TEST_GATEWAY_TOKEN}  "),
    ] {
        assert!(validate_claude_desktop_gateway_token(
            &authorization_headers(&value),
            TEST_GATEWAY_TOKEN
        )
        .is_ok());
    }

    assert_gateway_auth_rejected(validate_claude_desktop_gateway_token(
        &authorization_headers(&format!("BEARER {TEST_GATEWAY_TOKEN}")),
        TEST_GATEWAY_TOKEN,
    ));
}

#[tokio::test]
async fn claude_desktop_gateway_auth_entry_uses_uniform_401_response() {
    let db = Database::memory().expect("in-memory database");
    db.set_setting("claude_desktop_gateway_token", TEST_GATEWAY_TOKEN)
        .expect("seed gateway token");

    assert!(validate_claude_desktop_gateway_auth_for_db(
        &db,
        &authorization_headers(&format!("Bearer {TEST_GATEWAY_TOKEN}"))
    )
    .is_ok());

    let mut non_utf8 = HeaderMap::new();
    non_utf8.insert(AUTHORIZATION, HeaderValue::from_bytes(b"\xff").unwrap());

    let invalid_headers = [
        HeaderMap::new(),
        authorization_headers(""),
        authorization_headers("Basic abc"),
        authorization_headers("Bearer wrong-token"),
        authorization_headers(&format!("Bearer {}", &TEST_GATEWAY_TOKEN[..4])),
        non_utf8,
    ];

    let mut expected_body = None;
    for headers in invalid_headers {
        let response = validate_claude_desktop_gateway_auth_for_db(&db, &headers)
            .expect_err("invalid authentication must fail")
            .into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let body = response
            .into_body()
            .collect()
            .await
            .expect("collect error response body")
            .to_bytes();
        let body: serde_json::Value =
            serde_json::from_slice(&body).expect("parse error response body");
        assert!(!body.to_string().contains(TEST_GATEWAY_TOKEN));
        if let Some(expected_body) = &expected_body {
            assert_eq!(&body, expected_body);
        } else {
            expected_body = Some(body);
        }
    }
}

#[test]
fn body_looks_like_sse_detects_unlabeled_sse_prefixes() {
    assert!(body_looks_like_sse("data: {\"id\":\"1\"}\n\n"));
    assert!(body_looks_like_sse("event: message\ndata: {}\n\n"));
    // SSE 规范的另两种字段行也可能打头
    assert!(body_looks_like_sse("id: 1\ndata: {}\n\n"));
    assert!(body_looks_like_sse("retry: 3000\ndata: {}\n\n"));
    // OpenRouter 会在流前发注释行
    assert!(body_looks_like_sse(
        ": OPENROUTER PROCESSING\n\ndata: {}\n\n"
    ));
    // BOM + 前导空白
    assert!(body_looks_like_sse("\u{feff}\n  data: {}\n\n"));
    // HTML 拦截页与普通文本不应误判为 SSE
    assert!(!body_looks_like_sse("<html><body>blocked</body></html>"));
    assert!(!body_looks_like_sse("Bad Gateway"));
    assert!(!body_looks_like_sse(""));
}

#[test]
fn upstream_body_parse_error_carries_field_diagnostics() {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("content-type", "text/html".parse().unwrap());
    headers.insert("content-encoding", "gzip".parse().unwrap());
    let parse_err = serde_json::from_str::<serde_json::Value>("<html>").unwrap_err();

    let err = upstream_body_parse_error(
        "Failed to parse upstream response",
        &parse_err,
        &headers,
        "<html>\nblocked</html>",
    );

    match err {
        ProxyError::TransformError(msg) => {
            assert!(msg.contains("content-type: text/html"), "{msg}");
            assert!(msg.contains("content-encoding: gzip"), "{msg}");
            assert!(msg.contains("body-bytes: 21"), "{msg}");
            assert!(msg.contains("body-kind: html"), "{msg}");
            assert!(!msg.contains("blocked"), "{msg}");
        }
        other => panic!("expected TransformError, got {other:?}"),
    }
}

#[test]
fn upstream_body_parse_error_marks_missing_headers() {
    let headers = axum::http::HeaderMap::new();
    let parse_err = serde_json::from_str::<serde_json::Value>("data:").unwrap_err();

    let err = upstream_body_parse_error("x", &parse_err, &headers, "data: oops");

    match err {
        ProxyError::TransformError(msg) => {
            assert!(msg.contains("content-type: <none>"), "{msg}");
            assert!(msg.contains("content-encoding: <none>"), "{msg}");
            assert!(msg.contains("body-kind: sse"), "{msg}");
        }
        other => panic!("expected TransformError, got {other:?}"),
    }
}

#[test]
fn body_diagnostics_classifies_without_exposing_content() {
    assert_eq!(classify_body_for_diagnostics(""), "empty");
    assert_eq!(classify_body_for_diagnostics("  <HTML>blocked"), "html");
    assert_eq!(classify_body_for_diagnostics("data: {}\n\n"), "sse");
    assert_eq!(classify_body_for_diagnostics("{\"ok\":true}"), "json-like");
    assert_eq!(
        classify_body_for_diagnostics("decoded\u{fffd}payload"),
        "binary-or-encoded"
    );
    assert_eq!(classify_body_for_diagnostics("Bad Gateway"), "text");
}

#[test]
fn chat_sse_to_response_value_collects_reasoning_alias() {
    // OpenRouter/Kimi 用 reasoning（字符串），部分网关用对象形态
    let sse = "data: {\"id\":\"c1\",\"model\":\"kimi-k2.6\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"think\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":{\"content\":\"ing\"},\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(
        response["choices"][0]["message"]["reasoning_content"],
        "thinking"
    );
    assert_eq!(response["choices"][0]["message"]["content"], "ok");
}

#[test]
fn chat_sse_to_response_value_collects_reasoning_details() {
    // MiMo/OpenRouter 等只发 reasoning_details（数组形态）的 provider，
    // 经公共提取器兜底，不能丢思考内容
    let sse = "data: {\"id\":\"c1\",\"model\":\"mimo\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_details\":[{\"type\":\"reasoning.text\",\"text\":\"think\"}]},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_details\":[{\"type\":\"reasoning.text\",\"text\":\"ing\"}],\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(
        response["choices"][0]["message"]["reasoning_content"],
        "thinking"
    );
    assert_eq!(response["choices"][0]["message"]["content"], "ok");
}

#[test]
fn responses_sse_to_response_value_edge_cases() {
    for (case, stream, id) in [
            // 错标 SSE 兜底/非规范上游：最后的 response.completed 后没有空行分隔
            ("responses_sse_to_response_value_handles_missing_trailing_blank_line", "event: response.completed\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_tail\",\"status\":\"completed\",\"model\":\"gpt-5.4\",\"output\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n", "resp_tail"),
            // 截断的残余尾块不能破坏已聚合好的完整响应（codex_oauth 路径复用本函数）
            ("responses_sse_to_response_value_ignores_truncated_trailing_block", "event: response.completed\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_ok\",\"status\":\"completed\",\"model\":\"gpt-5.4\",\"output\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\
\n\
event: response.extra\n\
data: {\"type\":\"resp", "resp_ok"),
            // C8：已拿到 response.completed 后，残余里的完整 response.failed 不得翻车
            // （codex_oauth 聚合路径复用本函数，此前该尾块被忽略=成功）
            ("responses_sse_completed_then_trailing_failed_keeps_success", "event: response.completed\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_ok\",\"status\":\"completed\",\"model\":\"gpt-5.4\",\"output\":[]}}\n\n\
event: response.failed\n\
data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"boom\"}}}\n", "resp_ok"),
        ] {

            let sse = stream;

            let response = responses_sse_to_response_value(sse).unwrap();

            assert_eq!(response["id"], id, "{case}");

        }
}

#[test]
fn chat_sse_to_response_value_skips_azure_placeholder_envelope() {
    // Azure content-filter 前置块带 ""/0 占位，不能冻结 envelope 字段
    let sse = "data: {\"id\":\"\",\"model\":\"\",\"created\":0,\"object\":\"\",\"choices\":[],\"prompt_filter_results\":[]}\n\n\
data: {\"id\":\"chatcmpl-real\",\"model\":\"gpt-5.4\",\"created\":42,\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["id"], "chatcmpl-real");
    assert_eq!(response["model"], "gpt-5.4");
    assert_eq!(response["created"], 42);
}

#[test]
fn chat_sse_to_response_value_tolerates_null_error_field() {
    // one-api 系网关每个 chunk 都带 "error": null，不能误判为上游错误
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"error\":null,\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["choices"][0]["message"]["content"], "hi");
}

#[test]
fn chat_sse_to_response_value_first_finish_reason_wins() {
    // kimi-k2.6 等会在 tool_use 后再发带 finish_reason 的尾块，
    // 尾块 "stop" 不能覆盖先到的 "tool_calls"（对齐 streaming.rs first-wins）
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"f\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["choices"][0]["finish_reason"], "tool_calls");
}

#[test]
fn chat_sse_to_response_value_unwraps_message_shaped_fake_stream() {
    // 假流式中转把完整 chat.completion 包成单个 SSE 事件（message 而非 delta）
    let sse = "data: {\"id\":\"c1\",\"object\":\"chat.completion\",\"model\":\"m\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"content\":\"full answer\"},\"finish_reason\":\"stop\"}]}\n\n\
data: [DONE]\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["choices"][0]["message"]["content"], "full answer");
    assert_eq!(response["choices"][0]["finish_reason"], "stop");
}

#[test]
fn chat_sse_to_response_value_message_snapshot_overrides_deltas() {
    // 混合形态：先发增量再发完整 message 快照时，快照覆盖增量（防双计）
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"par\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"content\":\"full\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["choices"][0]["message"]["content"], "full");
}

#[test]
fn chat_sse_to_response_value_backfills_sparse_tool_call_ids() {
    // index 空洞的空壳被丢弃；缺 id 的按原始 index 回填 tool_call_{idx}
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"name\":\"f2\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    let tool_calls = response["choices"][0]["message"]["tool_calls"]
        .as_array()
        .unwrap();
    assert_eq!(tool_calls.len(), 1, "index 0 的空壳应被丢弃");
    assert_eq!(tool_calls[0]["id"], "tool_call_1");
    assert_eq!(tool_calls[0]["function"]["name"], "f2");
}

#[test]
fn chat_sse_to_response_value_strips_bom_before_parsing() {
    // 嗅探器接受 BOM，块解析也必须剥掉它，否则首个 data 行静默丢失
    let sse = "\u{feff}data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["choices"][0]["message"]["content"], "hi");
}

#[test]
fn chat_sse_to_response_value_aggregates_text_finish_reason_and_usage() {
    let sse = "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":123,\"model\":\"gpt-5.4\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hel\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2,\"total_tokens\":12}}\n\n\
data: [DONE]\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["id"], "chatcmpl-1");
    assert_eq!(response["object"], "chat.completion");
    assert_eq!(response["model"], "gpt-5.4");
    assert_eq!(response["choices"][0]["message"]["role"], "assistant");
    assert_eq!(response["choices"][0]["message"]["content"], "Hello");
    assert_eq!(response["choices"][0]["finish_reason"], "stop");
    assert_eq!(response["usage"]["prompt_tokens"], 10);
}

#[test]
fn chat_sse_to_response_value_merges_tool_call_argument_fragments() {
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"city\\\":\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"SF\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: [DONE]\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    let tool_call = &response["choices"][0]["message"]["tool_calls"][0];
    assert_eq!(tool_call["id"], "call_1");
    assert_eq!(tool_call["function"]["name"], "get_weather");
    assert_eq!(tool_call["function"]["arguments"], "{\"city\":\"SF\"}");
    assert_eq!(response["choices"][0]["finish_reason"], "tool_calls");
}

#[test]
fn chat_sse_to_response_value_collects_reasoning_content() {
    let sse = "data: {\"id\":\"c1\",\"model\":\"deepseek-r2\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"think\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"ing\",\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(
        response["choices"][0]["message"]["reasoning_content"],
        "thinking"
    );
    assert_eq!(response["choices"][0]["message"]["content"], "ok");
}

#[test]
fn chat_sse_to_response_value_handles_missing_trailing_blank_line() {
    // 非规范上游/半截流：最后一个事件后没有空行分隔
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["choices"][0]["message"]["content"], "hi");
}

#[test]
fn chat_sse_to_response_value_handles_crlf_delimiters() {
    // 真实 HTTP SSE 按规范使用 \r\n\r\n 分隔事件
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\r\n\
\r\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\r\n\
\r\n\
data: [DONE]\r\n\
\r\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["choices"][0]["message"]["content"], "hi");
    assert_eq!(response["choices"][0]["finish_reason"], "stop");
}

#[test]
fn chat_sse_to_response_value_propagates_upstream_error_event() {
    let sse = "data: {\"error\":{\"message\":\"rate limited by gateway\",\"code\":429}}\n\n";

    let err = chat_sse_to_response_value(sse).unwrap_err();
    match err {
        ProxyError::TransformError(msg) => assert!(msg.contains("rate limited by gateway")),
        other => panic!("expected TransformError, got {other:?}"),
    }
}

#[test]
fn chat_sse_to_response_value_rejects_truncated_stream() {
    // 只有内容增量、无 finish_reason 也无 [DONE]：close-delimited 截断不可
    // 在字节层检测，必须按截断报错而非静默返回半截内容
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"par\"},\"finish_reason\":null}]}\n\n";

    let err = chat_sse_to_response_value(sse).unwrap_err();
    match err {
        ProxyError::TransformError(msg) => assert!(msg.contains("truncated")),
        other => panic!("expected TransformError, got {other:?}"),
    }
}

#[test]
fn chat_sse_to_response_value_accepts_done_marker_without_finish_reason() {
    // 非规范上游可能不发 finish_reason 但正常收尾 [DONE]：视为完成
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n\
data: [DONE]\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();

    assert_eq!(response["choices"][0]["message"]["content"], "hi");
    assert_eq!(
        response["choices"][0]["finish_reason"],
        serde_json::Value::Null
    );
}

#[test]
fn chat_sse_to_response_value_rejects_stream_without_chunks() {
    let err = chat_sse_to_response_value(": keepalive\n\ndata: [DONE]\n\n").unwrap_err();
    match err {
        ProxyError::TransformError(msg) => {
            assert!(msg.contains("No chat completion choices"))
        }
        other => panic!("expected TransformError, got {other:?}"),
    }
}

#[test]
fn chat_sse_to_response_value_rejects_choiceless_stream_despite_done() {
    // metadata/usage-only chunk + [DONE]、全程无 choice payload：
    // 不能凭 [DONE] 包装成空内容假成功（saw_choice 必须以 choice 为证据）
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":0,\"total_tokens\":1}}\n\n\
data: [DONE]\n\n";

    let err = chat_sse_to_response_value(sse).unwrap_err();
    match err {
        ProxyError::TransformError(msg) => {
            assert!(msg.contains("No chat completion choices"), "{msg}")
        }
        other => panic!("expected TransformError, got {other:?}"),
    }
}

#[test]
fn chat_sse_to_response_value_huge_tool_call_index_does_not_oom() {
    // C1：上游可控的巨大 index 不得 densify 数组（旧实现会 OOM 整个进程）；
    // BTreeMap 只占一个槽，且原始 index 用于回填合成 id
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":4000000000,\"function\":{\"name\":\"f\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();
    let tool_calls = response["choices"][0]["message"]["tool_calls"]
        .as_array()
        .unwrap();
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(tool_calls[0]["id"], "tool_call_4000000000");
    assert_eq!(tool_calls[0]["function"]["name"], "f");
}

#[test]
fn chat_sse_to_response_value_empty_delta_falls_back_to_message_snapshot() {
    // C3：同一 choice 同时带空 delta:{} 与完整 message 快照——不能因 delta 键
    // 存在就短路到空 delta、丢掉 message 内容（finish_reason 还会击穿守卫）
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"message\":{\"role\":\"assistant\",\"content\":\"full answer\"},\"finish_reason\":\"stop\"}]}\n\n\
data: [DONE]\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();
    assert_eq!(response["choices"][0]["message"]["content"], "full answer");
    assert_eq!(response["choices"][0]["finish_reason"], "stop");
}

#[test]
fn chat_sse_to_response_value_empty_delta_scaffold_does_not_wipe_real_content() {
    // C3 反向陷阱：每个 chunk 都带真内容 delta + 空 message 壳时，不能让空
    // message 触发 clear 抹掉累计内容（delta 非空则优先 delta，不走快照覆盖）
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"message\":{},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\" there\"},\"message\":{},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();
    assert_eq!(response["choices"][0]["message"]["content"], "hi there");
}

#[test]
fn chat_sse_to_response_value_object_form_tool_arguments_preserved() {
    // C16：message 快照里 arguments 作对象回传时序列化保留，不能丢成空输入
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"tool_calls\":[{\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":{\"city\":\"SF\"}}}]},\"finish_reason\":\"tool_calls\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();
    let args = response["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"]
        .as_str()
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(args).unwrap();
    assert_eq!(parsed["city"], "SF");
}

#[test]
fn chat_sse_to_response_value_collects_refusal() {
    // C15：delta.refusal 字符串并入可见内容，避免拒绝响应变空消息假成功
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"refusal\":\"I can't help with that.\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();
    assert_eq!(
        response["choices"][0]["message"]["content"],
        "I can't help with that."
    );
}

#[test]
fn chat_sse_to_response_value_maps_legacy_function_call() {
    // C17：legacy function_call → 单个 tool_call，避免 finish_reason
    // function_call 映射成 tool_use 却零工具块卡死 agent
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"content\":null,\"function_call\":{\"name\":\"get_weather\",\"arguments\":\"{\\\"city\\\":\\\"SF\\\"}\"}},\"finish_reason\":\"function_call\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();
    let tc = &response["choices"][0]["message"]["tool_calls"][0];
    assert_eq!(tc["function"]["name"], "get_weather");
    assert_eq!(tc["function"]["arguments"], "{\"city\":\"SF\"}");
}

#[test]
fn chat_sse_to_response_value_event_error_fails_even_after_complete_choice() {
    // C18：event:error（data 无 error 键）即便跟在完整 choice 后也判失败，
    // 不能伪装成成功
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":\"stop\"}]}\n\n\
event: error\n\
data: {\"message\":\"insufficient_user_quota\",\"code\":429}\n\n";

    let err = chat_sse_to_response_value(sse).unwrap_err();
    match err {
        ProxyError::TransformError(msg) => {
            assert!(msg.contains("insufficient_user_quota"), "{msg}")
        }
        other => panic!("expected TransformError, got {other:?}"),
    }
}

#[test]
fn chat_sse_to_response_value_tolerates_empty_error_placeholder() {
    // C12：error 为空对象 / 空消息等占位形状不得误杀成功流
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"error\":{},\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();
    assert_eq!(response["choices"][0]["message"]["content"], "hi");
}

#[test]
fn chat_sse_to_response_value_tolerates_truncated_residual_after_complete() {
    // C2：完整 finish_reason 块后尾块被掐断（半截 JSON），不能误杀已完整的聚合
    let sse = "data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"usage\":{\"prompt_to";

    let response = chat_sse_to_response_value(sse).unwrap();
    assert_eq!(response["choices"][0]["message"]["content"], "hi");
}

#[test]
fn chat_sse_to_response_value_float_zero_does_not_freeze_envelope() {
    // C14：浮点 0.0 占位的 created 不得冻结 envelope，真值应能覆盖
    let sse = "data: {\"id\":\"\",\"model\":\"\",\"created\":0.0,\"choices\":[]}\n\n\
data: {\"id\":\"chatcmpl-real\",\"model\":\"m\",\"created\":42,\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();
    assert_eq!(response["created"], 42);
    assert_eq!(response["id"], "chatcmpl-real");
}

#[test]
fn chat_sse_to_response_value_synthesizes_id_when_absent() {
    // C9：上游无 id 时合成非空唯一 id，避免下游 dedup 退化成常量碰撞覆盖
    let sse = "data: {\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

    let r1 = chat_sse_to_response_value(sse).unwrap();
    let r2 = chat_sse_to_response_value(sse).unwrap();
    let id1 = r1["id"].as_str().unwrap();
    let id2 = r2["id"].as_str().unwrap();
    assert!(!id1.is_empty());
    assert_ne!(id1, id2, "两次无 id 聚合应产出不同 id 以避免 dedup 碰撞");
}

#[test]
fn chat_sse_to_response_value_accepts_indented_data_lines() {
    // C4：行首缩进的 data 行（嗅探器宽容接受）也应能被聚合，不静默丢失
    let sse = "  data: {\"id\":\"c1\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";

    let response = chat_sse_to_response_value(sse).unwrap();
    assert_eq!(response["choices"][0]["message"]["content"], "hi");
}

#[test]
fn aggregated_chat_sse_round_trips_through_openai_to_anthropic() {
    // 全链路：错标 Content-Type 的 SSE 体 → 聚合 → 既有非流转换器 → Anthropic JSON
    let sse = "data: {\"id\":\"chatcmpl-9\",\"created\":1,\"model\":\"gpt-5.4\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n\
data: {\"id\":\"chatcmpl-9\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":1,\"total_tokens\":5}}\n\n\
data: [DONE]\n\n";

    let aggregated = chat_sse_to_response_value(sse).unwrap();
    let anthropic = transform::openai_to_anthropic(aggregated).unwrap();

    assert_eq!(anthropic["model"], "gpt-5.4");
    assert_eq!(anthropic["content"][0]["type"], "text");
    assert_eq!(anthropic["content"][0]["text"], "Hi");
    assert_eq!(anthropic["stop_reason"], "end_turn");
}

#[tokio::test]
async fn reasoning_only_chat_error_records_nonstreaming_usage_once() {
    use crate::mode::stack::StackTarget;
    use crate::provider::Provider;
    use crate::proxy::{
        handler_context::RequestContext, hyper_client::ProxyResponse, server::ProxyState,
    };
    use serde_json::json;

    let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
    state.config.write().await.enable_logging = true;
    let ctx = RequestContext::new(
        &state,
        &json!({"model": "gpt-test"}),
        &HeaderMap::new(),
        crate::app_config::AppType::Codex,
        "Codex",
        "codex",
        Some(StackTarget {
            provider: Provider::with_id("test".into(), "Test".into(), json!({}), None),
            upstream_model: "gpt-test".into(),
            original_model: "gpt-test".into(),
        }),
    )
    .await
    .unwrap();
    let chat = json!({"data":{
        "id":"chatcmpl_123", "model":"gpt-test",
        "choices":[{"message":{"role":"assistant","reasoning_content":"thinking","content":"\n"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":32,"completion_tokens":12,"prompt_tokens_details":{"cached_tokens":8}}
    }});
    let upstream = ProxyResponse::buffered(
        StatusCode::OK,
        HeaderMap::new(),
        Bytes::from(chat.to_string()),
    );
    let error = super::handle_codex_chat_to_responses_transform(
        upstream,
        &ctx,
        &state,
        false,
        None,
        Default::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, ProxyError::TransformError(_)));
    let totals: (u32, u32, u32, u32) = state.db.conn.lock().unwrap().query_row(
            "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens) FROM proxy_request_logs",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).unwrap();
    assert_eq!(totals, (1, 32, 12, 8));
}

#[tokio::test]
async fn claude_model_validation_receives_json_when_upstream_forces_sse() {
    use crate::app_config::AppType;
    use crate::mode::stack::StackTarget;
    use crate::provider::Provider;
    use crate::proxy::{
        handler_context::RequestContext, hyper_client::ProxyResponse, server::ProxyState,
    };
    use serde_json::{json, Value};

    let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
    state.config.write().await.enable_logging = false;
    let model = "test-model";
    let request = json!({"model": model, "stream": false, "max_tokens": 1,
                "messages": [{"role": "user", "content": "Hi"}]});
    let provider = Provider::with_id(
        "validation-test".into(),
        "Test Provider".into(),
        json!({}),
        None,
    );
    let ctx = RequestContext::new(
        &state,
        &request,
        &HeaderMap::new(),
        AppType::Claude,
        "Claude",
        "claude",
        Some(StackTarget {
            provider,
            upstream_model: model.into(),
            original_model: model.into(),
        }),
    )
    .await
    .unwrap();
    let chat_sse = concat!(
                "data: {\"id\":\"chatcmpl-validation\",\"model\":\"test-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hi\"},\"finish_reason\":null}]}\n\n",
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":1}}\n\n",
                "data: [DONE]\n\n"
            );
    let responses_sse = concat!(
                "event: response.completed\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp-validation\",\"model\":\"test-model\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\"}]}],\"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}\n\n"
            );

    // Some gateways aggregate Responses SSE into JSON but retain the SSE header.
    let responses_json = r#"{"id":"resp-validation","model":"test-model","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Hi"}]}],"usage":{"input_tokens":7,"output_tokens":1}}"#;

    let incomplete_sse = concat!(
            "event: response.incomplete\n",
            "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp-validation\",\"model\":\"test-model\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"output\":[],\"usage\":{\"input_tokens\":7,\"output_tokens\":16}}}\n\n"
        );

    for (api_format, sse, expected_text, output_tokens, stop_reason) in [
        ("openai_chat", chat_sse, Some("Hi"), 1, "max_tokens"),
        (
            "openai_responses",
            responses_json,
            Some("Hi"),
            1,
            "end_turn",
        ),
        ("openai_responses", responses_sse, Some("Hi"), 1, "end_turn"),
        (
            "openai_responses",
            responses_sse
                .strip_prefix("event: response.completed\n")
                .unwrap(),
            Some("Hi"),
            1,
            "end_turn",
        ),
        ("openai_responses", incomplete_sse, None, 16, "max_tokens"),
        (
            "openai_responses",
            incomplete_sse
                .strip_prefix("event: response.incomplete\n")
                .unwrap(),
            None,
            16,
            "max_tokens",
        ),
    ] {
        for content_type in ["text/event-stream", "application/json"] {
            let mut headers = HeaderMap::new();
            headers.insert("content-type", HeaderValue::from_static(content_type));
            headers.insert(
                "content-length",
                HeaderValue::from_str(&sse.len().to_string()).unwrap(),
            );
            headers.insert("x-request-id", HeaderValue::from_static("validation-test"));
            let upstream = ProxyResponse::buffered(
                StatusCode::OK,
                headers,
                Bytes::from_static(sse.as_bytes()),
            );
            let response = super::handle_claude_transform(
                upstream,
                &ctx,
                &state,
                super::ClaudeResponseContext::from_request(&request),
                false,
                api_format,
                None,
            )
            .await
            .unwrap();

            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers()["content-type"],
                "application/json",
                "{api_format}: {content_type}"
            );
            assert!(response.headers().get("content-length").is_none());
            assert_eq!(response.headers()["x-request-id"], "validation-test");
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["type"], "message");
            assert_eq!(body["model"], model);
            if let Some(text) = expected_text {
                assert_eq!(body["content"][0]["text"], text);
            } else {
                assert_eq!(body["content"], json!([]));
            }
            assert_eq!(body["stop_reason"], stop_reason);
            assert_eq!(body["usage"]["input_tokens"], 7);
            assert_eq!(body["usage"]["output_tokens"], output_tokens);
        }
    }
}

#[tokio::test]
async fn non_streaming_responses_rejects_failed_json_and_unterminated_sse() {
    use crate::app_config::AppType;
    use crate::mode::stack::StackTarget;
    use crate::provider::Provider;
    use crate::proxy::{
        handler_context::RequestContext, hyper_client::ProxyResponse, server::ProxyState,
    };
    use serde_json::json;

    let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
    state.config.write().await.enable_logging = false;
    let request = json!({
        "model": "test-model", "stream": false, "max_tokens": 16,
        "messages": [{"role": "user", "content": "Hi"}]
    });
    let ctx = RequestContext::new(
        &state,
        &request,
        &HeaderMap::new(),
        AppType::Claude,
        "Claude",
        "claude",
        Some(StackTarget {
            provider: Provider::with_id(
                "responses-error-test".into(),
                "Test Provider".into(),
                json!({}),
                None,
            ),
            upstream_model: "test-model".into(),
            original_model: "test-model".into(),
        }),
    )
    .await
    .unwrap();

    for (body, expected_error) in [
            (
                r#"{"id":"resp-failed","status":"failed","output":[],"error":{"message":"synthetic JSON failure"}}"#,
                "synthetic JSON failure",
            ),
            (
                r#"{"id":"resp-cancelled","status":"cancelled","output":[],"error":{"message":"synthetic cancellation"}}"#,
                "synthetic cancellation",
            ),
            (
                r#"{"error":{"message":"synthetic error envelope"}}"#,
                "synthetic error envelope",
            ),
            (
                "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"partial\"}]}}\n\n",
                "No response.completed or response.incomplete event",
            ),
            (
                "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"synthetic SSE failure\"}}}\n\n",
                "synthetic SSE failure",
            ),
        ] {
            for content_type in ["application/json", "text/event-stream"] {
                let mut headers = HeaderMap::new();
                headers.insert("content-type", HeaderValue::from_static(content_type));
                let upstream = ProxyResponse::buffered(
                    StatusCode::OK,
                    headers,
                    Bytes::from_static(body.as_bytes()),
                );
                let error = super::handle_claude_transform(
                    upstream,
                    &ctx,
                    &state,
                    super::ClaudeResponseContext::from_request(&request),
                    false,
                    "openai_responses",
                    None,
                )
                .await
                .unwrap_err();

                match error {
                    ProxyError::TransformError(message) => assert!(
                        message.contains(expected_error),
                        "{content_type}: expected {expected_error:?}, got {message:?}"
                    ),
                    other => panic!("expected TransformError, got {other:?}"),
                }
            }
        }
}

#[test]
fn non_streaming_responses_request_aggregates_forced_sse() {
    assert!(!should_use_claude_transform_streaming(
        false,
        true,
        "openai_responses",
    ));
}

#[tokio::test]
async fn forced_web_search_selection_survives_response_context_extraction() {
    use crate::app_config::AppType;
    use crate::mode::stack::StackTarget;
    use crate::provider::Provider;
    use crate::proxy::{
        handler_context::RequestContext, hyper_client::ProxyResponse, server::ProxyState,
    };
    use serde_json::{json, Value};

    let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
    state.config.write().await.enable_logging = false;
    let request = json!({
        "model": "test-model", "messages": [{"role": "user", "content": "Search twice"}],
        "tools": [
            {"type": "web_search_20250305", "name": "first_search", "max_uses": 1},
            {"type": "web_search_20250305", "name": "chosen_search", "max_uses": 3},
            {"name": "lookup", "input_schema": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}}
        ],
        "tool_choice": {"type": "tool", "name": "chosen_search"}
    });
    let ctx = RequestContext::new(
        &state,
        &request,
        &HeaderMap::new(),
        AppType::Claude,
        "Claude",
        "claude",
        Some(StackTarget {
            provider: Provider::with_id("search-test".into(), "Test".into(), json!({}), None),
            upstream_model: "test-model".into(),
            original_model: "test-model".into(),
        }),
    )
    .await
    .unwrap();
    let output: Vec<Value> = (0..2)
        .map(|index| {
            json!({
                "id": format!("ws_{index}"), "type": "web_search_call", "status": "completed",
                "action": {"type": "search", "query": format!("query {index}")}
            })
        })
        .collect();
    let upstream_body = json!({"id": "resp_search", "model": "test-model", "status": "completed",
            "output": output, "usage": {"input_tokens": 5, "output_tokens": 2}});
    let mut events = vec![
        json!({"type": "response.created", "response": {"id": "resp_search", "model": "test-model"}}),
    ];
    for (index, item) in output.iter().enumerate() {
        let mut pending = item.clone();
        pending["status"] = json!("in_progress");
        events.push(
            json!({"type": "response.output_item.added", "output_index": index, "item": pending}),
        );
        events.push(
            json!({"type": "response.output_item.done", "output_index": index, "item": item}),
        );
    }
    events.push(json!({"type": "response.completed", "response": upstream_body}));
    let sse = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect::<String>();

    for (stream, upstream_sse) in [(false, false), (false, true), (true, true)] {
        let context = super::ClaudeResponseContext::from_request(&request);
        assert_eq!(
            context.hosted_web_search_name.as_deref(),
            Some("chosen_search")
        );
        assert_eq!(context.hosted_web_search_max_uses, Some(3));
        assert!(context
            .tool_schema_hints
            .as_ref()
            .unwrap()
            .contains_key("lookup"));
        let mut headers = HeaderMap::new();
        headers.insert(
            "content-type",
            HeaderValue::from_static(if upstream_sse {
                "text/event-stream"
            } else {
                "application/json"
            }),
        );
        let upstream = ProxyResponse::buffered(
            StatusCode::OK,
            headers,
            Bytes::from(if upstream_sse {
                sse.clone()
            } else {
                upstream_body.to_string()
            }),
        );
        let response = super::handle_claude_transform(
            upstream,
            &ctx,
            &state,
            context,
            stream,
            "openai_responses",
            None,
        )
        .await
        .unwrap();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let blocks = if stream {
            std::str::from_utf8(&bytes)
                .unwrap()
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .filter_map(|data| serde_json::from_str::<Value>(data).ok())
                .filter_map(|event| event.get("content_block").cloned())
                .collect::<Vec<_>>()
        } else {
            serde_json::from_slice::<Value>(&bytes).unwrap()["content"]
                .as_array()
                .unwrap()
                .clone()
        };
        let names = blocks
            .iter()
            .filter(|block| block["type"] == "server_tool_use")
            .map(|block| block["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec!["chosen_search", "chosen_search"],
            "stream={stream}, upstream_sse={upstream_sse}"
        );
        assert!(!std::str::from_utf8(&bytes)
            .unwrap()
            .contains("max_uses_exceeded"));
    }
}

#[tokio::test]
async fn non_streaming_codex_web_search_limit_stops_polling_upstream() {
    let chunks = vec![
            concat!(
                "event: response.created\n",
                "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_limit\",\"model\":\"gpt-5.6\"}}\n\n",
                "event: response.output_item.added\n",
                "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_allowed\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n"
            ),
            concat!(
                "event: response.output_item.added\n",
                "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"ws_over_limit\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n"
            ),
            concat!(
                "event: response.output_text.delta\n",
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"must never be polled\"}\n\n",
                "event: response.completed\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_limit\",\"status\":\"completed\"}}\n\n"
            ),
        ];
    let polls = Arc::new(AtomicUsize::new(0));
    let upstream_polls = Arc::clone(&polls);
    let upstream = futures::stream::unfold(
        (chunks.into_iter(), upstream_polls),
        |(mut chunks, polls)| async move {
            chunks.next().map(|chunk| {
                polls.fetch_add(1, Ordering::SeqCst);
                (
                    Ok::<_, std::io::Error>(Bytes::from_static(chunk.as_bytes())),
                    (chunks, polls),
                )
            })
        },
    );

    let message = responses_sse_stream_to_anthropic_message(
        upstream,
        Some("web_search".to_string()),
        Some(1),
        std::time::Duration::ZERO,
    )
    .await
    .unwrap();

    assert_eq!(polls.load(Ordering::SeqCst), 2);
    assert_eq!(message["stop_reason"], "end_turn");
    assert_eq!(
        message["usage"]["server_tool_use"]["web_search_requests"],
        1
    );
    let content = message["content"].as_array().unwrap();
    assert_eq!(content.len(), 4);
    assert_eq!(content[0]["type"], "server_tool_use");
    assert_eq!(content[1]["content"]["error_code"], "unavailable");
    assert_eq!(content[2]["type"], "server_tool_use");
    assert_eq!(content[3]["content"]["error_code"], "max_uses_exceeded");
}

#[test]
fn non_streaming_chat_request_aggregates_forced_sse() {
    assert!(!should_use_claude_transform_streaming(
        false,
        true,
        "openai_chat",
    ));
}

#[test]
fn non_streaming_response_stays_non_streaming_for_regular_openai_responses() {
    assert!(!should_use_claude_transform_streaming(
        false,
        false,
        "openai_responses",
    ));
}

#[test]
fn requested_streaming_keeps_streaming_for_chat_and_responses() {
    for api_format in ["openai_chat", "openai_responses"] {
        for upstream_is_sse in [false, true] {
            assert!(should_use_claude_transform_streaming(
                true,
                upstream_is_sse,
                api_format
            ));
        }
    }
    // Gemini has no non-streaming SSE aggregator; preserve its fallback.
    assert!(should_use_claude_transform_streaming(
        false,
        true,
        "gemini_native"
    ));
}

#[test]
fn responses_sse_to_response_value_collects_output_items() {
    let sse = r#"event: response.output_item.done
data: {"type":"response.output_item.done","item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hello"}]}}

event: response.completed
data: {"type":"response.completed","response":{"id":"resp_1","status":"completed","model":"gpt-5.4","output":[],"usage":{"input_tokens":10,"output_tokens":2}}}

"#;

    let response = responses_sse_to_response_value(sse).unwrap();

    assert_eq!(response["id"], "resp_1");
    assert_eq!(response["output"][0]["type"], "message");
    assert_eq!(response["output"][0]["content"][0]["text"], "hello");
}

#[test]
fn responses_sse_to_response_value_handles_crlf_delimiters() {
    // SseBlocks 支持 LF/CRLF 任意组合形成的四种事件分隔符；
    // 此处覆盖 \r\n\r\n，避免 CRLF 上游响应触发 TransformError。
    let sse = "event: response.output_item.done\r\n\
data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"hi\"}]}}\r\n\
\r\n\
event: response.completed\r\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_crlf\",\"status\":\"completed\",\"model\":\"gpt-5.4\",\"output\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\r\n\
\r\n";

    let response = responses_sse_to_response_value(sse).unwrap();

    assert_eq!(response["id"], "resp_crlf");
    assert_eq!(response["output"][0]["type"], "message");
    assert_eq!(response["output"][0]["content"][0]["text"], "hi");
}

#[test]
fn responses_sse_to_response_value_returns_err_on_response_failed() {
    let sse = "event: response.failed\n\
data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"upstream blew up\"}}}\n\n";

    let err = responses_sse_to_response_value(sse).unwrap_err();
    match err {
        ProxyError::TransformError(msg) => assert!(msg.contains("upstream blew up")),
        other => panic!("expected TransformError, got {other:?}"),
    }
}

#[test]
fn responses_sse_to_response_value_errors_when_no_terminal_event() {
    let sse = "event: response.output_item.done\n\
data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\"}}\n\n";

    assert!(responses_sse_to_response_value(sse).is_err());
}

#[test]
fn responses_sse_to_response_value_accepts_incomplete_terminal_event() {
    let sse = concat!(
            "event: response.incomplete\n",
            "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_incomplete\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"output\":[],\"usage\":{\"input_tokens\":7,\"output_tokens\":16}}}\n"
        );

    let response = responses_sse_to_response_value(sse).unwrap();
    assert_eq!(response["id"], "resp_incomplete");
    assert_eq!(response["status"], "incomplete");
    assert_eq!(
        response["incomplete_details"]["reason"],
        "max_output_tokens"
    );
    assert_eq!(response["usage"]["input_tokens"], 7);
    assert_eq!(response["usage"]["output_tokens"], 16);
}

#[test]
fn responses_sse_to_response_value_uses_payload_type_without_event_names() {
    let sse = concat!(
            "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\"}]}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_data_only\",\"status\":\"completed\",\"output\":[]}}\n\n"
        );

    let response = responses_sse_to_response_value(sse).unwrap();
    assert_eq!(response["id"], "resp_data_only");
    assert_eq!(response["output"][0]["content"][0]["text"], "Hi");
}

#[test]
fn responses_sse_to_response_value_preserves_data_only_failure() {
    let sse = "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"upstream failed\"}}}\n\n";

    let err = responses_sse_to_response_value(sse).unwrap_err();
    assert!(matches!(err, ProxyError::TransformError(message) if message == "upstream failed"));
}

#[test]
fn responses_sse_to_response_value_prefers_explicit_event_name() {
    let sse = concat!(
            "event: response.failed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"error\":{\"message\":\"upstream failed\"}}}\n\n"
        );

    let err = responses_sse_to_response_value(sse).unwrap_err();
    assert!(matches!(err, ProxyError::TransformError(message) if message == "upstream failed"));
}

#[test]
fn codex_proxy_forward_error_includes_context_and_cause() {
    let error = ProxyError::ForwardFailed("连接失败: dns lookup failed".to_string());
    let body = codex_proxy_error_json("DeepSeek", "deepseek-chat", "/responses", &error);

    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("CC Switch local proxy failed"));
    assert!(message.contains("DeepSeek"));
    assert!(message.contains("deepseek-chat"));
    assert!(message.contains("/responses"));
    assert!(message.contains("dns lookup failed"));
    assert_eq!(body["error"]["code"], "cc_switch_forward_failed");
    assert_eq!(body["error"]["provider"], "DeepSeek");
    assert_eq!(body["error"]["model"], "deepseek-chat");
}

#[test]
fn codex_proxy_upstream_error_normalizes_nonstandard_body() {
    let error = ProxyError::UpstreamError {
        status: 502,
        body: Some(
            r#"{"base_resp":{"status_code":2013,"status_msg":"upstream gateway failed"}}"#
                .to_string(),
        ),
    };
    let body = codex_proxy_error_json("MiniMax", "abab6.5s", "/responses", &error);

    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("upstream_status: HTTP 502"));
    assert!(message.contains("upstream gateway failed"));
    assert_eq!(body["error"]["code"], 2013);
    assert_eq!(body["error"]["upstream_status"], 502);
}

#[test]
fn codex_proxy_413_points_to_upstream_not_local_proxy() {
    // 模拟上游渠道商 nginx 因 client_max_body_size 返回的 413 HTML 页面
    // （见 issue #666：长上下文 / 大图 / 大日志撞上游体积上限）
    let error = ProxyError::UpstreamError {
        status: 413,
        body: Some(
            "<html>\r\n<head><title>413 Request Entity Too Large</title></head>\r\n\
                 <body>\r\n<center><h1>413 Request Entity Too Large</h1></center>\r\n\
                 <hr><center>nginx/1.29.6</center>\r\n</body>\r\n</html>"
                .to_string(),
        ),
    };
    let body = codex_proxy_error_json("HCAI", "gpt-5.5", "/responses", &error);

    let message = body["error"]["message"].as_str().unwrap();
    // 不再误导成「本地代理失败」
    assert!(!message.contains("CC Switch local proxy failed"));
    // 明确指向上游 + 体积超限 + 可操作指引
    assert!(message.contains("413"));
    assert!(message.to_lowercase().contains("upstream"));
    assert!(message.contains("/compact"));
    // 关键：不把整段 nginx HTML 回显给用户
    assert!(!message.contains("<html>"));
    assert!(!message.contains("nginx/1.29.6"));
    // 结构化字段仍然保留，便于程序化消费 / UI 呈现
    assert_eq!(body["error"]["upstream_status"], 413);
    assert_eq!(body["error"]["provider"], "HCAI");
    assert_eq!(body["error"]["model"], "gpt-5.5");
    assert_eq!(body["error"]["endpoint"], "/responses");
}

#[test]
fn extract_gateway_token_accepts_authorization_bearer() {
    let mut h = axum::http::HeaderMap::new();
    h.insert(
        axum::http::header::AUTHORIZATION,
        "Bearer ccs-test-token-123".parse().unwrap(),
    );
    assert_eq!(
        extract_gateway_token(&h).as_deref(),
        Some("ccs-test-token-123")
    );
}

#[test]
fn extract_gateway_token_accepts_lowercase_bearer() {
    let mut h = axum::http::HeaderMap::new();
    h.insert(
        axum::http::header::AUTHORIZATION,
        "bearer ccs-test-token-123".parse().unwrap(),
    );
    assert_eq!(
        extract_gateway_token(&h).as_deref(),
        Some("ccs-test-token-123")
    );
}

#[test]
fn extract_gateway_token_accepts_authorization_without_prefix() {
    // Lenient parsing: if the client doesn't include the Bearer prefix,
    // treat the whole value as the token.
    let mut h = axum::http::HeaderMap::new();
    h.insert(
        axum::http::header::AUTHORIZATION,
        "ccs-test-token-123".parse().unwrap(),
    );
    assert_eq!(
        extract_gateway_token(&h).as_deref(),
        Some("ccs-test-token-123")
    );
}

#[test]
fn extract_gateway_token_accepts_x_api_key() {
    // This is what the Claude desktop app actually sends.
    let mut h = axum::http::HeaderMap::new();
    h.insert("x-api-key", "ccs-test-token-123".parse().unwrap());
    assert_eq!(
        extract_gateway_token(&h).as_deref(),
        Some("ccs-test-token-123")
    );
}

#[test]
fn extract_gateway_token_prefers_authorization_over_x_api_key() {
    // If both are present, Authorization wins. The desktop app only
    // sends one or the other; a client that sends both is checked
    // against Authorization only, and x-api-key is ignored.
    let mut h = axum::http::HeaderMap::new();
    h.insert(
        axum::http::header::AUTHORIZATION,
        "Bearer ccs-from-auth".parse().unwrap(),
    );
    h.insert("x-api-key", "ccs-from-x-api-key".parse().unwrap());
    assert_eq!(extract_gateway_token(&h).as_deref(), Some("ccs-from-auth"));
}

#[test]
fn extract_gateway_token_trims_whitespace() {
    let mut h = axum::http::HeaderMap::new();
    h.insert("x-api-key", "  ccs-test-token-123  ".parse().unwrap());
    assert_eq!(
        extract_gateway_token(&h).as_deref(),
        Some("ccs-test-token-123")
    );
}

#[test]
fn extract_gateway_token_returns_none_when_no_auth_header() {
    let h = axum::http::HeaderMap::new();
    assert_eq!(extract_gateway_token(&h), None);
}
