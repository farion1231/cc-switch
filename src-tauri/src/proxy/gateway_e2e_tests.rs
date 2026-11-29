//! 统一网关的协议链路测试：真实监听本机端口，mock 上游验证四种入口与协议转换。

use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use serial_test::serial;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

use crate::database::Database;
use crate::gateway::auth::{generate_token, hash_token, token_prefix};
use crate::gateway::types::{
    AccountRoutePolicy, AccountStrategy, GatewayAccount, GatewayAgentRoute, GatewayCredentialKind,
    GatewayGroup, GatewayKey, GatewayModel, GatewayOffering, GatewayProvider, ModelRoutePolicy,
    StageMode, UpstreamProtocol,
};
use crate::proxy::server::ProxyServer;
use crate::proxy::types::ProxyConfig;
use crate::test_support::TempUserHome;

#[derive(Debug, Clone)]
struct Captured {
    path: String,
    body: Value,
}

type Capture = Arc<Mutex<Vec<Captured>>>;

const ANTHROPIC_RESPONSE: &str = r#"{"type":"message","id":"msg_1","role":"assistant","model":"upstream-x","content":[{"type":"text","text":"hello from anthropic"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":2}}"#;
const CHAT_RESPONSE: &str = r#"{"id":"chatcmpl-1","object":"chat.completion","created":1700000000,"model":"upstream-x","choices":[{"index":0,"message":{"role":"assistant","content":"hello from chat"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#;
const RESPONSES_RESPONSE: &str = r#"{"id":"resp_1","object":"response","created_at":1700000000,"status":"completed","model":"upstream-x","output":[{"id":"msg_1","type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"hello from responses","annotations":[]}]}],"usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5}}"#;
const GEMINI_RESPONSE: &str = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"hello from gemini"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":2,"totalTokenCount":5}}"#;

async fn start_upstream() -> (String, Capture) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();
    let app = Router::new()
        .route(
            "/v1/messages",
            post(move |uri: axum::http::Uri, Json(body): Json<Value>| {
                let state = state.clone();
                async move {
                    state.lock().unwrap().push(Captured {
                        path: uri.path().to_string(),
                        body,
                    });
                    axum::response::Response::builder()
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(ANTHROPIC_RESPONSE))
                        .unwrap()
                }
            }),
        )
        .route(
            "/v1/chat/completions",
            post({
                let state = captured.clone();
                move |uri: axum::http::Uri, Json(body): Json<Value>| {
                    let state = state.clone();
                    async move {
                        state.lock().unwrap().push(Captured {
                            path: uri.path().to_string(),
                            body,
                        });
                        axum::response::Response::builder()
                            .header("content-type", "application/json")
                            .body(axum::body::Body::from(CHAT_RESPONSE))
                            .unwrap()
                    }
                }
            }),
        )
        .route(
            "/v1/responses",
            post({
                let state = captured.clone();
                move |uri: axum::http::Uri, Json(body): Json<Value>| {
                    let state = state.clone();
                    async move {
                        state.lock().unwrap().push(Captured {
                            path: uri.path().to_string(),
                            body,
                        });
                        axum::response::Response::builder()
                            .header("content-type", "application/json")
                            .body(axum::body::Body::from(RESPONSES_RESPONSE))
                            .unwrap()
                    }
                }
            }),
        )
        .route(
            "/v1beta/models/{model}:generateContent",
            post({
                let state = captured.clone();
                move |uri: axum::http::Uri, Json(body): Json<Value>| {
                    let state = state.clone();
                    async move {
                        state.lock().unwrap().push(Captured {
                            path: uri.path().to_string(),
                            body,
                        });
                        axum::response::Response::builder()
                            .header("content-type", "application/json")
                            .body(axum::body::Body::from(GEMINI_RESPONSE))
                            .unwrap()
                    }
                }
            }),
        )
        .fallback(post({
            let state = captured.clone();
            move |uri: axum::http::Uri, Json(body): Json<Value>| {
                let state = state.clone();
                async move {
                    state.lock().unwrap().push(Captured {
                        path: uri.path().to_string(),
                        body,
                    });
                    axum::response::Response::builder()
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(GEMINI_RESPONSE))
                        .unwrap()
                }
            }
        }))
        .with_state(());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    (format!("http://{addr}"), captured)
}

const ANTHROPIC_SSE: &str = concat!(
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"upstream-x\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello stream\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":2}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
);

const CHAT_SSE: &str = concat!(
    "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"upstream-x\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hello stream\"},\"finish_reason\":null}]}\n\n",
    "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1700000000,\"model\":\"upstream-x\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: [DONE]\n\n",
);

async fn start_streaming_upstream() -> String {
    let app = Router::new()
        .route(
            "/v1/messages",
            post(|| async {
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(ANTHROPIC_SSE))
                    .unwrap()
            }),
        )
        .route(
            "/v1/chat/completions",
            post(|| async {
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(CHAT_SSE))
                    .unwrap()
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    format!("http://{addr}")
}

async fn setup_with_upstream(
    upstream: String,
    protocol: UpstreamProtocol,
    agent: &str,
) -> (TempUserHome, ProxyServer, String, String) {
    let home = TempUserHome::new();
    crate::settings::reload_settings().unwrap();
    let db = Arc::new(Database::memory().unwrap());
    let token = seed_gateway(&db, &upstream, protocol, agent);
    let (proxy, base) = start_proxy(db).await;
    (home, proxy, format!("{base}/gateway"), token)
}

/// 建立一套最小网关目录：一个供应商、一个模型、一个映射、一个账号、一个组。
fn seed_gateway(db: &Database, upstream: &str, protocol: UpstreamProtocol, agent: &str) -> String {
    let now = chrono::Utc::now().timestamp();
    db.gateway_upsert_provider(&GatewayProvider {
        id: "provider".into(),
        name: "Mock".into(),
        protocol,
        base_url: upstream.into(),
        headers: BTreeMap::new(),
        proxy_url: None,
        extra_body: json!({}),
        enabled: true,
        source_kind: None,
        source_ref: None,
        source_fingerprint: None,
        created_at: now,
        updated_at: now,
    })
    .unwrap();
    db.gateway_upsert_model(&GatewayModel {
        id: "model".into(),
        client_id: "coding".into(),
        display_name: "Coding".into(),
        family: None,
        context_window: Some(100_000),
        max_output_tokens: Some(8_000),
        input_modalities: vec!["text".into()],
        reasoning_levels: vec![],
        default_reasoning_level: None,
        aliases: vec![],
        enabled: true,
        created_at: now,
        updated_at: now,
    })
    .unwrap();
    db.gateway_upsert_offering(&GatewayOffering {
        id: "offering".into(),
        provider_id: "provider".into(),
        model_id: "model".into(),
        upstream_model: "upstream-x".into(),
        protocol_override: None,
        enabled: true,
        context_window_override: None,
        input_modalities_override: None,
        reasoning_levels_override: None,
        created_at: now,
        updated_at: now,
    })
    .unwrap();
    db.gateway_upsert_account(&GatewayAccount {
        id: "account".into(),
        provider_id: "provider".into(),
        label: "Account".into(),
        kind: GatewayCredentialKind::ApiKey,
        credential_key: "cred".into(),
        auth_provider: None,
        managed_account_id: None,
        enabled: true,
        weight: 1,
        priority: 0,
        draining: false,
        source_kind: None,
        source_ref: None,
        source_fingerprint: None,
        created_at: now,
        updated_at: now,
    })
    .unwrap();
    db.gateway_set_secret(
        "cred",
        GatewayCredentialKind::ApiKey,
        &json!({"api_key": "test-key"}),
    )
    .unwrap();
    db.gateway_upsert_group(&GatewayGroup {
        id: "group".into(),
        client_id: "coding".into(),
        name: "Coding".into(),
        description: None,
        default_model_id: Some("model".into()),
        role_mapping: Default::default(),
        gateway_policy: Default::default(),
        model_policy: ModelRoutePolicy::default(),
        account_policy: AccountRoutePolicy::default(),
        stage_mode: StageMode::Separate,
        auto_generated: false,
        source_model_id: None,
        enabled: true,
        created_at: now,
        updated_at: now,
    })
    .unwrap();
    db.gateway_set_group_member(&crate::gateway::types::GatewayGroupMember {
        id: "member".into(),
        group_id: "group".into(),
        offering_id: "offering".into(),
        priority: 0,
        weight: 1,
        enabled: true,
        group_model_id: None,
        account_policy_override: None,
        created_at: now,
        updated_at: now,
    })
    .unwrap();
    db.gateway_upsert_agent_route(&GatewayAgentRoute {
        agent_id: agent.into(),
        display_name: agent.into(),
        default_group_id: Some("group".into()),
        default_model_id: None,
        allowed_group_ids: vec!["group".into()],
        enabled: true,
        updated_at: now,
    })
    .unwrap();
    let token = generate_token(agent);
    db.gateway_upsert_key(&GatewayKey {
        id: format!("key-{agent}"),
        agent_id: agent.into(),
        token_hash: hash_token(&token),
        token_prefix: token_prefix(&token),
        created_at: now,
        last_used_at: None,
        revoked_at: None,
    })
    .unwrap();
    token
}

async fn start_proxy(db: Arc<Database>) -> (ProxyServer, String) {
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            enable_logging: false,
            ..ProxyConfig::default()
        },
        db,
        None,
    );
    let info = proxy.start().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    (proxy, format!("http://127.0.0.1:{}", info.port))
}

async fn setup(
    protocol: UpstreamProtocol,
    agent: &str,
) -> (TempUserHome, ProxyServer, String, Capture, String) {
    let home = TempUserHome::new();
    crate::settings::reload_settings().unwrap();
    let (upstream, captured) = start_upstream().await;
    let db = Arc::new(Database::memory().unwrap());
    let token = seed_gateway(&db, &upstream, protocol, agent);
    let (proxy, base) = start_proxy(db).await;
    (home, proxy, format!("{base}/gateway"), captured, token)
}

fn text_of_anthropic(body: &Value) -> String {
    body["content"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["type"] == "text"))
        .and_then(|item| item["text"].as_str())
        .unwrap_or_default()
        .to_string()
}

fn text_of_responses(body: &Value) -> String {
    body["output"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["type"] == "message"))
        .and_then(|item| item["content"].as_array())
        .and_then(|items| items.iter().find(|part| part["type"] == "output_text"))
        .and_then(|part| part["text"].as_str())
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
#[serial]
async fn claude_messages_to_anthropic_passthrough() {
    let (_home, _proxy, base, captured, token) =
        setup(UpstreamProtocol::AnthropicMessages, "claude").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body_text = response.text().await.unwrap();
    assert_eq!(status, reqwest::StatusCode::OK, "{body_text}");
    let body: Value = serde_json::from_str(&body_text).unwrap();
    assert_eq!(body["type"], "message");
    assert_eq!(text_of_anthropic(&body), "hello from anthropic");
    let captured = captured.lock().unwrap();
    assert_eq!(captured[0].path, "/v1/messages");
    assert_eq!(captured[0].body["model"], "upstream-x");
}

#[tokio::test]
#[serial]
async fn legacy_claude_entry_uses_gateway_when_gateway_mode_is_active() {
    let home = TempUserHome::new();
    crate::settings::reload_settings().unwrap();
    let (upstream, captured) = start_upstream().await;
    let db = Arc::new(Database::memory().unwrap());
    let token = seed_gateway(
        &db,
        &upstream,
        UpstreamProtocol::AnthropicMessages,
        "claude",
    );
    crate::gateway::local_store::write_local_tokens(
        &crate::gateway::local_store::GatewayLocalFile {
            agents: BTreeMap::from([("claude".to_string(), token.clone())]),
        },
    )
    .unwrap();
    let (proxy, base) = start_proxy(db).await;

    crate::mode::state::update(&crate::live::engine::DeviceStore::for_device(), |live| {
        let entry = live
            .apps
            .entry("claude".to_string())
            .or_insert_with(Default::default);
        entry.set_mode_state(crate::mode::state::ModeState {
            mode: Some(crate::mode::state::Mode::Gateway),
            attached: true,
            ..Default::default()
        });
    })
    .unwrap();

    let response = reqwest::Client::new()
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", "PROXY_MANAGED")
        .json(&json!({
            "model": "upstream-x",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body_text = response.text().await.unwrap();
    assert_eq!(status, reqwest::StatusCode::OK, "{body_text}");
    let body: Value = serde_json::from_str(&body_text).unwrap();
    assert_eq!(body["type"], "message");
    let captured = captured.lock().unwrap();
    assert_eq!(captured[0].body["model"], "upstream-x");
    drop(proxy);
    drop(home);
}

#[tokio::test]
#[serial]
async fn claude_messages_to_openai_chat_is_transformed() {
    let (_home, _proxy, base, captured, token) =
        setup(UpstreamProtocol::OpenAiChat, "claude").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["type"], "message");
    assert_eq!(text_of_anthropic(&body), "hello from chat");
    let captured = captured.lock().unwrap();
    assert!(
        captured[0].path.ends_with("/chat/completions"),
        "{}",
        captured[0].path
    );
    assert_eq!(captured[0].body["model"], "upstream-x");
}

#[tokio::test]
#[serial]
async fn claude_messages_to_openai_responses_is_transformed() {
    let (_home, _proxy, base, captured, token) =
        setup(UpstreamProtocol::OpenAiResponses, "claude").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["type"], "message");
    assert_eq!(text_of_anthropic(&body), "hello from responses");
    let captured = captured.lock().unwrap();
    assert!(
        captured[0].path.ends_with("/responses"),
        "{}",
        captured[0].path
    );
    assert_eq!(captured[0].body["model"], "upstream-x");
}

#[tokio::test]
#[serial]
async fn codex_responses_to_openai_responses_passthrough() {
    let (_home, _proxy, base, captured, token) =
        setup(UpstreamProtocol::OpenAiResponses, "codex").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/responses"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "input": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["object"], "response");
    assert_eq!(text_of_responses(&body), "hello from responses");
    let captured = captured.lock().unwrap();
    assert!(
        captured[0].path.ends_with("/responses"),
        "{}",
        captured[0].path
    );
    assert_eq!(captured[0].body["model"], "upstream-x");
}

#[tokio::test]
#[serial]
async fn codex_responses_to_openai_chat_is_transformed() {
    let (_home, _proxy, base, captured, token) = setup(UpstreamProtocol::OpenAiChat, "codex").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/responses"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "input": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["object"], "response");
    assert_eq!(text_of_responses(&body), "hello from chat");
    let captured = captured.lock().unwrap();
    assert!(
        captured[0].path.ends_with("/chat/completions"),
        "{}",
        captured[0].path
    );
}

#[tokio::test]
#[serial]
async fn codex_responses_to_anthropic_is_transformed() {
    let (_home, _proxy, base, captured, token) =
        setup(UpstreamProtocol::AnthropicMessages, "codex").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/responses"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "input": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["object"], "response");
    assert_eq!(text_of_responses(&body), "hello from anthropic");
    let captured = captured.lock().unwrap();
    assert_eq!(captured[0].path, "/v1/messages");
}

#[tokio::test]
#[serial]
async fn openai_chat_entry_passes_through_chat_upstream() {
    let (_home, _proxy, base, captured, token) = setup(UpstreamProtocol::OpenAiChat, "codex").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/chat/completions"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["choices"][0]["message"]["content"], "hello from chat");
    let captured = captured.lock().unwrap();
    assert!(
        captured[0].path.ends_with("/chat/completions"),
        "{}",
        captured[0].path
    );
    assert_eq!(captured[0].body["model"], "upstream-x");
}

#[tokio::test]
#[serial]
async fn gemini_entry_passes_through_gemini_upstream() {
    let (_home, _proxy, base, captured, token) =
        setup(UpstreamProtocol::GeminiNative, "gemini").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1beta/models/coding:generateContent"))
        .header("x-goog-api-key", token)
        .json(&json!({
            "contents": [{"role": "user", "parts": [{"text": "hi"}]}]
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body_text = response.text().await.unwrap();
    assert_eq!(status, reqwest::StatusCode::OK, "{body_text}");
    let body: Value = serde_json::from_str(&body_text).unwrap();
    assert_eq!(
        body["candidates"][0]["content"]["parts"][0]["text"],
        "hello from gemini"
    );
    let captured = captured.lock().unwrap();
    assert!(
        captured[0].path.contains(":generateContent"),
        "{}",
        captured[0].path
    );
    assert_eq!(captured[0].body["model"], "upstream-x");
}

#[tokio::test]
#[serial]
async fn claude_messages_streaming_to_chat_upstream_yields_anthropic_sse() {
    let upstream = start_streaming_upstream().await;
    let (_home, _proxy, base, token) =
        setup_with_upstream(upstream, UpstreamProtocol::OpenAiChat, "claude").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "max_tokens": 32,
            "stream": true,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    assert_eq!(status, reqwest::StatusCode::OK, "{text}");
    assert!(text.contains("content_block_delta"), "{text}");
    assert!(text.contains("hello stream"), "{text}");
    assert!(
        !text.contains("[DONE]"),
        "OpenAI 结束标记不应泄漏到 Claude 流: {text}"
    );
}

#[tokio::test]
#[serial]
async fn claude_messages_streaming_to_anthropic_upstream_passes_sse() {
    let upstream = start_streaming_upstream().await;
    let (_home, _proxy, base, token) =
        setup_with_upstream(upstream, UpstreamProtocol::AnthropicMessages, "claude").await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "max_tokens": 32,
            "stream": true,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    assert_eq!(status, reqwest::StatusCode::OK, "{text}");
    assert!(text.contains("message_start"), "{text}");
    assert!(text.contains("hello stream"), "{text}");
}

async fn seed_failover_accounts(
    first_body: &'static str,
) -> (TempUserHome, ProxyServer, String, String, Arc<AtomicUsize>) {
    let home = TempUserHome::new();
    crate::settings::reload_settings().unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let counter = attempts.clone();
    let app = Router::new().route(
        "/v1/messages",
        post(move || {
            let counter = counter.clone();
            async move {
                let attempt = counter.fetch_add(1, Ordering::SeqCst);
                if attempt == 0 {
                    axum::response::Response::builder()
                        .status(400)
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(first_body))
                        .unwrap()
                } else {
                    axum::response::Response::builder()
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(ANTHROPIC_RESPONSE))
                        .unwrap()
                }
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let db = Arc::new(Database::memory().unwrap());
    let token = seed_gateway(
        &db,
        &format!("http://{addr}"),
        UpstreamProtocol::AnthropicMessages,
        "claude",
    );
    db.gateway_upsert_account(&GatewayAccount {
        id: "account-2".into(),
        provider_id: "provider".into(),
        label: "Second account".into(),
        kind: GatewayCredentialKind::ApiKey,
        credential_key: "cred-2".into(),
        auth_provider: None,
        managed_account_id: None,
        enabled: true,
        weight: 1,
        priority: 1,
        draining: false,
        source_kind: None,
        source_ref: None,
        source_fingerprint: None,
        created_at: chrono::Utc::now().timestamp(),
        updated_at: chrono::Utc::now().timestamp(),
    })
    .unwrap();
    db.gateway_set_secret(
        "cred-2",
        GatewayCredentialKind::ApiKey,
        &json!({"api_key": "test-key-2"}),
    )
    .unwrap();
    let mut group = db.gateway_list_groups().unwrap().remove(0);
    group.account_policy.strategy = AccountStrategy::Order;
    db.gateway_upsert_group(&group).unwrap();
    let (proxy, base) = start_proxy(db).await;
    (home, proxy, base, token, attempts)
}

fn messages_request(base: &str, token: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("{base}/gateway/v1/messages"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}]
        }))
}

#[tokio::test]
#[serial]
async fn coding_plan_400_fails_over_to_the_next_account() {
    let (_home, _proxy, base, token, attempts) = seed_failover_accounts(
        r#"{"error":{"message":"Your account lacks a valid CodingPlanEnterprise subscription, the plan has expired, or no seat is allocated."}}"#,
    )
    .await;
    let response = messages_request(&base, &token).send().await.unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(body["type"], "message");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
#[serial]
async fn generic_400_does_not_try_the_next_account() {
    let (_home, _proxy, base, token, attempts) = seed_failover_accounts(
        r#"{"error":{"message":"invalid request body","type":"invalid_request_error"}}"#,
    )
    .await;
    let response = messages_request(&base, &token).send().await.unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{body}");
    assert!(body.get("error").is_some(), "{body}");
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
#[serial]
async fn upstream_400_error_is_returned_as_an_error_envelope() {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            axum::response::Response::builder()
                .status(400)
                .header("content-type", "application/json")
                .body(axum::body::Body::from(
                    r#"{"error":{"message":"bad request from upstream","type":"invalid_request_error"}}"#,
                ))
                .unwrap()
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let (_home, _proxy, base, token) = setup_with_upstream(
        format!("http://{addr}"),
        UpstreamProtocol::OpenAiChat,
        "claude",
    )
    .await;
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", token)
        .json(&json!({
            "model": "coding",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert!(!status.is_success(), "{status}: {body}");
    assert!(body.get("error").is_some(), "{body}");
}
