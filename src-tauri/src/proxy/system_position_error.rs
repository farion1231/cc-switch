//! 上游拒收会话中途的 `role: "system"` 消息时，让 Claude Code 自己改用不带它的请求（#7221）。
//!
//! Claude Code 会在 `messages` 中途追加 system 消息。Qwen 系模型自带的 chat template 只允许
//! system 出现在第一条，llama.cpp / vLLM 等直接报 `System message must be at the beginning.`。
//! 中途 system 不能替用户挪到开头，那会让其他上游的前缀缓存每轮失效（#6941）。
//!
//! Claude Code 自带回落：认出「上游不收中途 system」后，把这些内容放进 user 消息重试一次，
//! 之后整个会话（到 `/clear` 或压缩为止）都这样发。它靠报错文案识别，认不出模板的这句话；
//! 网关可以在 `error.message` 里放 `capability_rejected:` 标记来告诉它
//! （<https://code.claude.com/docs/en/llm-gateway-protocol>）。这里只给报错加标记，请求不改。

use serde_json::Value;

use super::error::ProxyError;

const MARKER: &str = "capability_rejected: mid_conv_system; ";

/// chat template 的原话；比较前先转小写。
const SYSTEM_POSITION_ERROR: &str = "system message must be at the beginning";

/// Anthropic 请求的 `messages` 里有没有 system 消息（顶层 `system` 字段不算）。
pub(super) fn has_system_message(body: &Value) -> bool {
    body.get("messages")
        .and_then(Value::as_array)
        .is_some_and(|messages| {
            messages
                .iter()
                .any(|message| message.get("role").and_then(Value::as_str) == Some("system"))
        })
}

/// 请求带了中途 system（`has_system_message`）且上游报的正是位置错误时，给报错加上标记；
/// 其他错误原样返回。
pub(super) fn mark_system_position_error(
    error: ProxyError,
    has_system_message: bool,
) -> ProxyError {
    match error {
        ProxyError::UpstreamError {
            status,
            body: Some(body),
        } if has_system_message && body.to_ascii_lowercase().contains(SYSTEM_POSITION_ERROR) => {
            log::info!(
                "[Claude] 上游要求 system 消息只能在开头，已在报错里标记，由客户端改用不带中途 system 的请求重试"
            );
            ProxyError::UpstreamError {
                status,
                body: Some(mark_body(&body)),
            }
        }
        error => error,
    }
}

fn mark_body(body: &str) -> String {
    if let Ok(mut json) = serde_json::from_str::<Value>(body) {
        if let Some(Value::String(message)) = json.pointer_mut("/error/message") {
            message.insert_str(0, MARKER);
            return json.to_string();
        }
    }
    // 没有 `error.message` 的（纯文本、`{"detail": …}` 等）：加了前缀就不再是 JSON，
    // `ProxyError::into_response` 会把整段放进 `error.message`。
    format!("{MARKER}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::provider::Provider;
    use crate::proxy::server::ProxyServer;
    use crate::proxy::types::ProxyConfig;
    use crate::test_support::TempUserHome;
    use axum::{
        extract::State,
        http::StatusCode,
        response::{IntoResponse, Response},
        routing::post,
        Json, Router,
    };
    use serde_json::json;
    use serial_test::serial;
    use std::sync::{Arc, Mutex};

    /// llama.cpp 渲染 Qwen 模板失败时的原文（#7221、#8660）。
    const LLAMA_CPP_MESSAGE: &str = "\n------------\nWhile executing CallExpression at line 106, column 32 in source:\n...first %}\u{21b5}            {{- raise_exception('System message must be at the beginnin...\n                                           ^\nError: Jinja Exception: System message must be at the beginning.";

    fn upstream_error(status: u16, body: impl Into<String>) -> ProxyError {
        ProxyError::UpstreamError {
            status,
            body: Some(body.into()),
        }
    }

    fn body_of(error: ProxyError) -> String {
        match error {
            ProxyError::UpstreamError {
                body: Some(body), ..
            } => body,
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn marks_the_error_message_and_keeps_the_other_fields() {
        let body = json!({"error": {
            "code": 400,
            "message": "System message must be at the beginning.",
            "type": "BadRequestError"
        }});
        let marked = mark_system_position_error(upstream_error(400, body.to_string()), true);

        assert_eq!(
            serde_json::from_str::<Value>(&body_of(marked)).unwrap(),
            json!({"error": {
                "code": 400,
                "message": "capability_rejected: mid_conv_system; System message must be at the beginning.",
                "type": "BadRequestError"
            }})
        );
    }

    #[test]
    fn marks_bodies_without_an_error_message() {
        for body in [
            "System message must be at the beginning.",
            r#"{"detail":"System message must be at the beginning."}"#,
        ] {
            let marked = body_of(mark_system_position_error(upstream_error(400, body), true));
            assert_eq!(marked, format!("{MARKER}{body}"));
            // 不能还是合法 JSON，否则 into_response 会直接透传、客户端看不到标记
            assert!(serde_json::from_str::<Value>(&marked).is_err());
        }
    }

    #[test]
    fn leaves_other_errors_and_requests_without_system_messages_alone() {
        let position = json!({"error": {"message": LLAMA_CPP_MESSAGE}}).to_string();
        let unrelated =
            json!({"error": {"message": "maximum context length exceeded"}}).to_string();
        for (body, has_system) in [(&position, false), (&unrelated, true)] {
            let error = mark_system_position_error(upstream_error(500, body), has_system);
            assert_eq!(&body_of(error), body);
        }
        assert!(matches!(
            mark_system_position_error(ProxyError::Timeout("t".into()), true),
            ProxyError::Timeout(_)
        ));
    }

    #[test]
    fn only_system_entries_inside_messages_count() {
        assert!(!has_system_message(&json!({
            "system": "top level",
            "messages": [{"role": "user", "content": "hi"}]
        })));
        assert!(has_system_message(&json!({
            "messages": [{"role": "user", "content": "hi"}, {"role": "system", "content": "note"}]
        })));
    }

    type Captured = Arc<Mutex<Vec<Value>>>;

    /// 套用 Qwen 模板规则的 OpenAI Chat 上游：system 不在第一条就 500。
    async fn strict_upstream(
        State(captured): State<Captured>,
        Json(body): Json<Value>,
    ) -> Response {
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let stream = body["stream"] == true;
        captured.lock().unwrap().push(body);
        if messages.iter().skip(1).any(|m| m["role"] == "system") {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": {
                    "code": 500, "message": LLAMA_CPP_MESSAGE, "type": "server_error"
                }})),
            )
                .into_response();
        }
        if stream {
            let chunk = json!({"id": "c", "model": "qwen", "choices": [
                {"index": 0, "delta": {"role": "assistant", "content": "PONG"}, "finish_reason": null}
            ]});
            let end = json!({"id": "c", "model": "qwen", "choices": [
                {"index": 0, "delta": {}, "finish_reason": "stop"}
            ], "usage": {"prompt_tokens": 1, "completion_tokens": 1}});
            return (
                [("content-type", "text/event-stream")],
                format!("data: {chunk}\n\ndata: {end}\n\ndata: [DONE]\n\n"),
            )
                .into_response();
        }
        Json(json!({
            "id": "c", "object": "chat.completion", "model": "qwen",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "PONG"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }))
        .into_response()
    }

    #[tokio::test]
    #[serial]
    async fn strict_template_rejection_reaches_the_client_marked_and_the_request_unchanged() {
        let _home = TempUserHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let captured: Captured = Arc::default();
        let app = Router::new()
            .route("/v1/chat/completions", post(strict_upstream))
            .with_state(captured.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let db = Arc::new(Database::memory().unwrap());
        let provider = Provider::with_id(
            "llama-cpp".to_string(),
            "llama.cpp".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": format!("http://{upstream}/v1"),
                    "ANTHROPIC_AUTH_TOKEN": "test-key"
                },
                "api_format": "openai_chat"
            }),
            None,
        );
        db.save_provider(&AppType::Claude, &provider).unwrap();
        db.set_current_provider(&AppType::Claude, &provider.id)
            .unwrap();
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                enable_logging: false,
                ..ProxyConfig::default()
            },
            db,
            None,
        );
        let url = format!(
            "http://127.0.0.1:{}/v1/messages",
            proxy.start().await.unwrap().port
        );
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let send = |messages: Value| {
            client
                .post(&url)
                .header("x-api-key", "test-key")
                .json(&json!({
                    "model": "claude-opus-5-5",
                    "max_tokens": 16,
                    "system": "top level",
                    "messages": messages
                }))
                .send()
        };

        let rejected = send(json!([
            {"role": "user", "content": "hi"},
            {"role": "system", "content": "note"}
        ]))
        .await
        .unwrap();
        assert_eq!(rejected.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let error: Value = rejected.json().await.unwrap();
        assert_eq!(
            error["error"]["message"],
            format!("{MARKER}{LLAMA_CPP_MESSAGE}")
        );

        // 客户端回落后的请求（中途 system 已放进 user）正常通过
        let accepted = send(json!([{"role": "user", "content": "hi\nnote"}]))
            .await
            .unwrap();
        assert_eq!(accepted.status(), StatusCode::OK);

        let captured = captured.lock().unwrap();
        assert_eq!(captured.len(), 2, "代理自己不重试");
        assert_eq!(
            captured[0]["messages"],
            json!([
                {"role": "system", "content": "top level"},
                {"role": "user", "content": "hi"},
                {"role": "system", "content": "note"}
            ]),
            "发往上游的请求不改写中途 system"
        );
    }
}
