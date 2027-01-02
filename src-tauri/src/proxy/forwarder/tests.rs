use super::*;
use crate::database::Database;
use crate::provider::LocalProxyRequestOverrides;
use axum::http::header::{HeaderValue, ACCEPT};
use axum::http::HeaderMap;
use bytes::Bytes;
use http::StatusCode;
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;

#[test]
fn thinking_rectifiers_allow_openrouter_but_signature_gate_unchanged() {
    use crate::proxy::providers::ProviderType;
    // OpenRouter 走 Anthropic Messages 透传：budget/disabled 整流放行，
    // 签名整流维持原门控（不放行 OpenRouter）。
    assert!(thinking_rectifiers_allowed(Some(ProviderType::OpenRouter)));
    assert!(!uses_anthropic_rectifiers(Some(ProviderType::OpenRouter)));
    for ty in [
        ProviderType::Claude,
        ProviderType::ClaudeAuth,
        ProviderType::GitHubCopilot,
    ] {
        assert!(thinking_rectifiers_allowed(Some(ty)), "{ty:?}");
        assert!(uses_anthropic_rectifiers(Some(ty)), "{ty:?}");
    }
    for ty in [
        ProviderType::Gemini,
        ProviderType::GeminiCli,
        ProviderType::CodexOAuth,
        ProviderType::XaiOAuth,
    ] {
        assert!(!thinking_rectifiers_allowed(Some(ty)), "{ty:?}");
    }
    assert!(!thinking_rectifiers_allowed(None));
}

#[test]
fn opencode_upstream_host_matching() {
    // With or without a port, and subdomains, count as OpenCode; other
    // upstreams must not (they would otherwise gain a stray header).
    for host in ["opencode.ai", "opencode.ai:443", "zen.opencode.ai"] {
        assert!(
            is_opencode_upstream(Some(host)),
            "{host} should be recognised as OpenCode"
        );
    }
    for host in [
        "api.anthropic.com",
        "notopencode.ai",
        "example.com",
        "127.0.0.1:15721",
    ] {
        assert!(
            !is_opencode_upstream(Some(host)),
            "{host} must not be recognised as OpenCode"
        );
    }
    assert!(!is_opencode_upstream(None));
}

fn opencode_classifier_body() -> Value {
    json!({
        "model": "deepseek-v4.1-flash", "max_tokens": 2112,
        "stop_sequences": ["</block>"],
        "system": [
            {"type": "text", "text": "Review the next tool call."},
            {"type": "text", "text": "Return <block>yes</block> or <block>no</block>."}
        ],
        "messages": [{"role": "user", "content": "Review this tool call"}]
    })
}

#[test]
fn opencode_classifier_disables_thinking_and_allows_rectifier_replay() {
    let fwd = test_forwarder(Duration::ZERO, Duration::ZERO);
    let original = opencode_classifier_body();
    let provider = provider_with_settings(json!({"env": {
        "ANTHROPIC_BASE_URL": "https://opencode.ai/inference/go/anthropic"
    }}));
    let attempt = Attempt {
        app_type: &AppType::Claude,
        method: &http::Method::POST,
        provider: &provider,
        provider_proxy: None,
        endpoint: "/v1/messages?beta=true",
        headers: &HeaderMap::new(),
        extensions: &Extensions::new(),
        adapter: &ClaudeAdapter::new(),
    };
    let mut wire = wire_body(original.clone());
    let mut body = wire.next().unwrap();
    fwd.prepare_provider_body(&mut body, &attempt);
    let mut expected = original.clone();
    expected["thinking"] = json!({"type": "disabled"});
    assert_eq!(body, expected);

    let mut retry = RetryBody::new(&fwd, &wire, &attempt);
    let replay = retry.get().unwrap();
    assert!(rectify_thinking_disabled(replay).applied);
    assert_eq!(*replay, original);

    for settings in [
        json!({"base_url": "https://api.anthropic.com"}),
        json!({"base_url": "https://opencode.ai/zen/go", "api_format": "openai_chat"}),
    ] {
        let other = Attempt {
            provider: &provider_with_settings(settings),
            ..attempt
        };
        let mut body = wire.next().unwrap();
        fwd.prepare_provider_body(&mut body, &other);
        assert_eq!(body, original);
    }
}

#[test]
fn opencode_classifier_respects_request_shape_and_upstream_model() {
    let provider = provider_with_settings(json!({"env": {
        "ANTHROPIC_BASE_URL": "https://opencode.ai/zen/go",
        "ANTHROPIC_MODEL": "claude-sonnet-5.6"
    }}));
    let attempt = Attempt {
        app_type: &AppType::Claude,
        method: &http::Method::POST,
        provider: &provider,
        provider_proxy: None,
        endpoint: "/v1/messages",
        headers: &HeaderMap::new(),
        extensions: &Extensions::new(),
        adapter: &ClaudeAdapter::new(),
    };
    let body = json!({
        "model": "glm-5.3", "max_tokens": 2112, "stop_sequences": ["</block>"],
        "system": "Return <block>yes</block> or <block>no</block>.",
        "stream": false, "tools": [], "thinking": null
    });
    // Only the stacked route keeps GLM instead of mapping it to Sonnet 5.6.
    assert!(!should_disable_classifier_thinking(&attempt, &body, false));
    assert!(should_disable_classifier_thinking(&attempt, &body, true));
    for (field, value) in [
        ("stream", json!(true)),
        ("tools", json!([{"name": "Agent"}])),
        (
            "thinking",
            json!({"type": "enabled", "budget_tokens": 1024}),
        ),
        ("thinking", json!({"type": "adaptive"})),
        ("thinking", json!({"type": "disabled"})),
        ("stop_sequences", json!(["</other>"])),
        ("stop_sequences", json!(["other", "</block>"])),
        ("max_tokens", json!(2048)),
        ("max_tokens", json!(10240)),
        ("output_config", json!({"effort": "high"})),
        ("reasoning_effort", json!("high")),
        ("system", json!("Proofread <block>no</block>.")),
        ("model", json!("claude-fable-5")),
    ] {
        let mut other = body.clone();
        other[field] = value;
        assert!(
            !should_disable_classifier_thinking(&attempt, &other, true),
            "{other}"
        );
    }
}

#[test]
fn command_code_upstream_host_matching() {
    for host in [
        "commandcode.ai",
        "api.commandcode.ai",
        "API.commandcode.ai:443",
    ] {
        assert!(is_command_code_upstream(Some(host)), "{host}");
    }
    for host in [
        "notcommandcode.ai",
        "commandcode.ai.example.com",
        "opencode.ai",
    ] {
        assert!(!is_command_code_upstream(Some(host)), "{host}");
    }
    assert!(!is_command_code_upstream(None));
}

#[test]
fn command_code_session_only_fills_a_missing_id() {
    let session = || Some("ccsw-1".to_string());

    // Claude Desktop's availability probe sends no session id at all.
    let mut bare = HeaderMap::new();
    fill_command_code_session(&mut bare, session());
    assert_eq!(bare["commandcode-session-id"], "ccsw-1");

    // A recognised header goes out unchanged, with nothing added beside it.
    for name in COMMAND_CODE_SESSION_HEADERS {
        let mut headers = HeaderMap::new();
        headers.insert(*name, HeaderValue::from_static("client"));
        let before = headers.clone();
        fill_command_code_session(&mut headers, session());
        assert_eq!(headers, before, "{name}");
    }

    // Command Code treats an empty value as missing and does not know this name.
    let mut unusable = HeaderMap::new();
    unusable.insert("session-id", HeaderValue::from_static(" "));
    unusable.insert("x-conversation-id", HeaderValue::from_static("client"));
    fill_command_code_session(&mut unusable, session());
    assert_eq!(unusable["commandcode-session-id"], "ccsw-1");

    // Other upstreams resolve no session, so nothing is added.
    let mut other = HeaderMap::new();
    fill_command_code_session(&mut other, None);
    assert!(other.is_empty());
}

#[test]
fn conversation_fingerprint_is_stable_per_conversation() {
    let turn1 = json!({
        "system": "You are an assistant.",
        "messages": [{"role": "user", "content": "first question"}]
    });
    // Later turns of the same conversation append messages; system and the
    // first user message stay put.
    let turn2 = json!({
        "system": "You are an assistant.",
        "messages": [
            {"role": "user", "content": "first question"},
            {"role": "assistant", "content": "answer"},
            {"role": "user", "content": "follow-up"}
        ]
    });
    let other = json!({
        "system": "You are an assistant.",
        "messages": [{"role": "user", "content": "another conversation"}]
    });

    let a = conversation_fingerprint(&turn1).expect("fingerprint");
    let b = conversation_fingerprint(&turn2).expect("fingerprint");
    let c = conversation_fingerprint(&other).expect("fingerprint");
    assert_eq!(a, b, "one conversation must keep a single session id");
    assert_ne!(a, c, "different conversations must not share a session id");
    assert!(
        a.starts_with("ccsw-"),
        "prefix keeps the origin recognisable: {a}"
    );
}

#[test]
fn conversation_fingerprint_requires_conversation_content() {
    assert!(conversation_fingerprint(&json!({"model": "x"})).is_none());
}

#[test]
fn conversation_fingerprint_ignores_cache_control() {
    // Clients move `cache_control` between messages as a conversation grows
    // (Claude Code puts it on the first user message, then on the last one);
    // the session id must not change with it.
    let first = json!({
        "system": "You are an assistant.",
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "hello", "cache_control": {"type": "ephemeral"}}
            ]
        }]
    });
    let later = json!({
        "system": "You are an assistant.",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hello"}]},
            {"role": "assistant", "content": "hi"},
            {"role": "user", "content": [
                {"type": "text", "text": "again", "cache_control": {"type": "ephemeral"}}
            ]}
        ]
    });
    assert_eq!(
        conversation_fingerprint(&first),
        conversation_fingerprint(&later),
        "cache_control placement must not change the session id"
    );
}

#[test]
fn gateway_session_precedence() {
    // native client header > client-provided id > fingerprint > generated id
    assert_eq!(
        pick_gateway_session(Some("native"), Some("client"), Some("fp"), "gen").as_deref(),
        Some("native")
    );
    assert_eq!(
        pick_gateway_session(None, Some("client"), Some("fp"), "gen").as_deref(),
        Some("client")
    );
    assert_eq!(
        pick_gateway_session(None, None, Some("fp"), "gen").as_deref(),
        Some("fp")
    );
    assert_eq!(
        pick_gateway_session(None, None, None, "gen").as_deref(),
        Some("gen")
    );
    // Blank candidates are skipped, and nothing is sent when all are blank.
    assert_eq!(
        pick_gateway_session(Some("   "), None, None, "gen").as_deref(),
        Some("gen")
    );
    assert_eq!(pick_gateway_session(None, None, None, "  "), None);
}

#[test]
fn native_session_header_recognises_real_client_headers() {
    // Claude Code and Codex each send one of these; unknown headers do not count.
    for name in [
        "x-claude-code-session-id",
        "session-id",
        "session_id",
        "x-session-id",
    ] {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::HeaderName::from_static(name),
            http::HeaderValue::from_static("abc123"),
        );
        assert_eq!(native_session_header(&headers), Some("abc123"), "{name}");
    }

    let mut blank = http::HeaderMap::new();
    blank.insert(
        http::HeaderName::from_static("session_id"),
        http::HeaderValue::from_static("  "),
    );
    assert_eq!(native_session_header(&blank), None);

    let mut other = http::HeaderMap::new();
    other.insert(
        http::HeaderName::from_static("x-request-id"),
        http::HeaderValue::from_static("ignored"),
    );
    assert_eq!(native_session_header(&other), None);
    assert_eq!(native_session_header(&http::HeaderMap::new()), None);
}

fn test_provider_with_type(provider_type: Option<&str>) -> Provider {
    Provider {
        id: "provider-1".to_string(),
        name: "Provider 1".to_string(),
        settings_config: json!({}),
        website_url: None,
        category: None,
        created_at: None,
        sort_index: None,
        notes: None,
        meta: provider_type.map(|value| crate::provider::ProviderMeta {
            provider_type: Some(value.to_string()),
            ..Default::default()
        }),
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    }
}

fn test_forwarder(
    non_streaming_timeout: Duration,
    streaming_first_byte_timeout: Duration,
) -> RequestForwarder {
    let db = Arc::new(Database::memory().expect("memory db"));

    RequestForwarder {
        router: Arc::new(ProviderRouter::new(db.clone())),
        status: Arc::new(RwLock::new(ProxyStatus::default())),
        current_providers: Arc::new(RwLock::new(HashMap::new())),
        gemini_shadow: Arc::new(GeminiShadowStore::new()),
        codex_chat_history: Arc::new(CodexChatHistoryStore::default()),
        claude_reasoning_replay_cache: Arc::new(ClaudeReasoningReplayCache::default()),
        claude_reasoning_replay_attempt: std::sync::Mutex::new(None),
        failover_manager: Arc::new(FailoverSwitchManager::new()),
        app_handle: None,
        current_provider_id_at_start: String::new(),
        route_revision: None,
        session_id: String::new(),
        session_client_provided: false,
        rectifier_config: RectifierConfig::default(),
        optimizer_config: OptimizerConfig::default(),
        copilot_optimizer_config: CopilotOptimizerConfig::default(),
        non_streaming_timeout,
        streaming_first_byte_timeout,
        max_attempts: 1,
        stack_request: false,
        failover_chain: false,
        last_outbound_model: std::sync::Mutex::new(None),
        privacy_filter: PrivacyFilterConfig::default(),
        test_copilot_auth: None,
        test_codex_oauth: None,
        copilot_auto_sessions: Arc::new(
            super::super::copilot_auto_session::AutoSessionManager::default(),
        ),
    }
}

// Like system_proxy_quit below, use 0.0.0.0 to exercise remote routing with a local server.
#[cfg(unix)]
#[tokio::test]
#[serial_test::serial]
async fn copilot_catalog_uses_provider_proxy_for_fixed_and_auto_models() {
    use crate::proxy::http_client::{self, test_support::SystemProxyEnv};
    use axum::{extract::Request, Json};

    let _ = rustls::crypto::ring::default_provider().install_default();
    let _env = SystemProxyEnv::enter();
    http_client::apply_proxy(None).unwrap();

    for model in ["gpt-example", "copilot-fusion-auto"] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        let origin = proxy.replacen("127.0.0.1", "0.0.0.0", 1);
        let requests = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let seen = requests.clone();
        let app = axum::Router::new().fallback(move |request: Request| {
            let seen = seen.clone();
            async move {
                let path = request.uri().path();
                // HTTP proxies receive an absolute URI, direct requests just the path.
                seen.lock().await.push((path.to_owned(), request.uri().authority().is_some()));
                let expires_at = chrono::Utc::now().timestamp() + 3600;
                Json(match path {
                    "/copilot_internal/v2/token" => json!({"token":"test-token","expires_at":expires_at}),
                    "/models" => json!({"data":[{
                        "id":"gpt-example","name":"Example","vendor":"OpenAI",
                        "supported_endpoints":["/responses"], "model_picker_enabled":true,
                        "billing":{"auto_discount":0}
                    }]}),
                    "/auto" => json!({"selected_model":"gpt-example","session_token":"test-session","expires_at":expires_at}),
                    _ => json!({"status":"completed","output":[]}),
                })
            }
        });
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let tmp = tempfile::tempdir().unwrap();
        let auth = CopilotAuthManager::with_mock_server(tmp.path().to_path_buf(), &origin).await;
        let mut forwarder = test_forwarder(Duration::from_secs(5), Duration::from_secs(5));
        forwarder.test_copilot_auth = Some(Arc::new(RwLock::new(auth)));
        let mut provider = test_provider_with_type(Some("github_copilot"));
        provider.meta.as_mut().unwrap().proxy_url = Some(proxy);
        forwarder
            .current_provider_id_at_start
            .clone_from(&provider.id);
        let body = wire_body(json!({"model":model, "input":"Hello", "stream":false}));
        forwarder
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                "/v1/responses",
                body,
                HeaderMap::new(),
                Extensions::new(),
                &[provider],
            )
            .await
            .unwrap_or_else(|failure| panic!("{model}: {}", failure.error));
        let seen = requests.lock().await;
        assert!(seen.contains(&("/copilot_internal/v2/token".into(), false)));
        assert!(
            seen.contains(&("/models".into(), true)),
            "{model}: {seen:?}"
        );
        assert!(
            seen.contains(&("/responses".into(), true)),
            "{model}: {seen:?}"
        );
        if model == "copilot-fusion-auto" {
            assert!(seen.contains(&("/auto".into(), true)), "{seen:?}");
        }
        assert!(
            seen.iter()
                .all(|(path, via_proxy)| *via_proxy == (path != "/copilot_internal/v2/token")),
            "{seen:?}"
        );
        server.abort();
    }
}

#[tokio::test]
async fn copilot_auto_forwarding_pairs_model_and_session_and_recovers_from_401s() {
    use crate::proxy::response_processor::create_logged_passthrough_stream_with_terminal_hook;
    use axum::{body::to_bytes, extract::Request, response::IntoResponse, Json};
    use std::sync::atomic::{AtomicUsize, Ordering};

    // nextest starts a fresh process, so the app's Rustls setup has not run.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let tokens = Arc::new(AtomicUsize::new(0));
    let server = tokio::spawn({
        let requests = requests.clone();
        let tokens = tokens.clone();
        async move {
            let app = axum::Router::new().fallback(move |request: Request| {
                let requests = requests.clone();
                let tokens = tokens.clone();
                async move {
                    let (parts, body) = request.into_parts();
                    let path = parts.uri.path();
                    let body: Value = serde_json::from_slice(&to_bytes(body, 64 * 1024).await.unwrap())
                        .unwrap_or(Value::Null);
                    let bearer = parts.headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                    let session = parts.headers.get("copilot-session-token").and_then(|v| v.to_str().ok());
                    let expires_at = chrono::Utc::now().timestamp() + 3600;
                    requests.lock().await.push((path.to_owned(), parts.headers.clone(), body.clone()));
                    match path {
                        "/copilot_internal/v2/token" => {
                            let n = tokens.fetch_add(1, Ordering::Relaxed) + 1;
                            Json(json!({"token": format!("bearer-{n}"), "expires_at": expires_at})).into_response()
                        }
                        "/models" if bearer == "Bearer bearer-1" && parts.headers["x-github-api-version"] == "2026-08-01" =>
                            StatusCode::UNAUTHORIZED.into_response(),
                        "/models" => {
                            let auto_contract = parts.headers["x-github-api-version"] == "2026-08-01";
                            let mut models = vec![json!({
                                "id": "claude-haiku-4.5", "name": "Haiku", "vendor": "Anthropic",
                                "supported_endpoints": ["/v1/messages"], "model_picker_enabled": true,
                                "capabilities": { "limits": { "max_context_window_tokens": 200000 } }
                            })];
                            if auto_contract {
                                models.push(json!({"id":"kimi-k3", "name":"Kimi K3", "vendor":"Moonshot", "supported_endpoints":["/v1/messages"]}));
                                models.push(json!({"id":"embed", "name":"Embeddings", "vendor":"Example", "supported_endpoints":["/embeddings"]}));
                                models.push(json!({
                                    "id": "claude-haiku-4.6", "name": "Hidden", "vendor": "Anthropic",
                                    "supported_endpoints": ["/v1/messages"], "model_picker_enabled": false,
                                    "billing": { "auto_discount": 0 }
                                }));
                            }
                            Json(json!({"data": models})).into_response()
                        }
                        "/auto" if bearer == "Bearer bearer-2" && body["prompt"] != "unsupported" => StatusCode::UNAUTHORIZED.into_response(),
                        "/auto" => {
                            let count = requests.lock().await.iter().filter(|(path, _, _)| path == "/auto").count();
                            let selected = match body["prompt"].as_str() {
                                Some("unsupported") => "embed",
                                Some("after") => "kimi-k3",
                                _ => "claude-haiku-4.6",
                            };
                            Json(json!({"selected_model": selected, "session_token": format!("session-{count}"), "expires_at": expires_at})).into_response()
                        }
                        "/v1/messages" if session == Some("session-3") && body["messages"][0]["content"] == "retry" =>
                            StatusCode::UNAUTHORIZED.into_response(),
                        "/v1/messages" if body["stream"] == true => {
                            let text = body["messages"][0]["content"].as_str().filter(|text| *text != "empty").unwrap_or("");
                            let events = [
                                json!({"type": "message_start", "message": {"model": body["model"]}}),
                                json!({"type": "content_block_delta", "delta": {"type": "text_delta", "text": text}}),
                                json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
                                json!({"type": "message_stop"})
                            ].map(|event| format!("data: {event}\n\n")).concat();
                            ([("content-type", "text/event-stream")], events).into_response()
                        }
                        "/v1/messages" => Json(json!({"type": "message", "content": []})).into_response(),
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                }
            });
            axum::serve(listener, app).await.unwrap();
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let auth = CopilotAuthManager::with_mock_server(tmp.path().to_path_buf(), &base).await;
    let mut forwarder = test_forwarder(Duration::from_secs(5), Duration::from_secs(5));
    forwarder.test_copilot_auth = Some(Arc::new(RwLock::new(auth)));
    forwarder.session_id = "client-session".into();
    forwarder.session_client_provided = true;
    forwarder.copilot_optimizer_config.enabled = true;
    forwarder.copilot_optimizer_config.warmup_downgrade = true;
    forwarder.copilot_optimizer_config.warmup_model = "claude-haiku-4.5".into();
    let mut provider = test_provider_with_type(Some("github_copilot"));
    provider.settings_config = json!({"env": {
        "ANTHROPIC_BASE_URL": base,
        "ANTHROPIC_MODEL": "copilot-fusion-auto"
    }});
    forwarder
        .current_provider_id_at_start
        .clone_from(&provider.id);

    for (text, warmup, stream, expected_model) in [
        (".", true, false, "claude-haiku-4.5"),
        ("unsupported", false, false, "embed"),
        ("ordinary", false, false, "claude-haiku-4.6"),
        ("retry", false, false, "claude-haiku-4.6"),
        ("empty", false, true, "claude-haiku-4.6"),
        ("summary", false, true, "claude-haiku-4.6"),
        ("after", false, false, "kimi-k3"),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert("session-token", HeaderValue::from_static("client-alias"));
        headers.insert(
            "copilot-session-token",
            HeaderValue::from_static("client-canonical"),
        );
        if warmup || text == "ordinary" {
            headers.insert(
                "anthropic-beta",
                HeaderValue::from_static("claude-code-20250219"),
            );
        }
        let mut body = json!({"model": "claude-haiku-4-5", "max_tokens": if warmup { 1 } else { 128 }, "stream": stream,
            "messages": [{"role": "user", "content": text}]});
        if text == "ordinary" {
            body["tools"] = json!([]);
        }
        if stream {
            body["system"] =
                json!("You are a helpful AI assistant tasked with summarizing conversations");
        }
        let body = wire_body(body);
        let replay_count = body.replay_count.clone();
        let result = forwarder
            .forward_with_retry(
                &AppType::Claude,
                http::Method::POST,
                "/v1/messages",
                body,
                headers,
                Extensions::new(),
                std::slice::from_ref(&provider),
            )
            .await;
        if text == "unsupported" {
            assert!(
                matches!(result, Err(failure) if matches!(failure.error, ProxyError::ConfigError(ref msg) if msg.contains("embed")))
            );
            continue;
        }
        let result = result.unwrap_or_else(|failure| panic!("{text}: {}", failure.error));
        assert_eq!(
            replay_count.load(Ordering::Relaxed),
            usize::from(matches!(text, "ordinary" | "retry")),
            "{text}"
        );
        assert_eq!(
            result.outbound_model.as_deref(),
            Some(expected_model),
            "{text}"
        );
        if stream {
            let (response, hook) = result.response.take_success_terminal_hook();
            assert!(hook.is_some());
            let chunks: Vec<_> = create_logged_passthrough_stream_with_terminal_hook(
                response.bytes_stream(),
                "test",
                None,
                crate::proxy::handler_context::StreamingTimeoutConfig {
                    first_byte_timeout: 5,
                    idle_timeout: 5,
                },
                None,
                hook,
            )
            .collect()
            .await;
            assert!(chunks.into_iter().all(|chunk| chunk.is_ok()));
        }
    }

    let mut plain = provider.clone();
    plain.meta = None;
    plain.settings_config["env"]["ANTHROPIC_MODEL"] = json!("plain-model");
    let mut headers = HeaderMap::new();
    headers.insert("session-token", HeaderValue::from_static("hyphen"));
    headers.insert("session_token", HeaderValue::from_static("underscore"));
    forwarder
        .forward_with_retry(
            &AppType::Claude,
            http::Method::POST,
            "/v1/messages",
            wire_body(
                json!({"model":"plain-model", "messages":[{"role":"user","content":"plain"}]}),
            ),
            headers,
            Extensions::new(),
            &[plain],
        )
        .await
        .unwrap_or_else(|failure| panic!("plain provider: {}", failure.error));

    let requests = requests.lock().await;
    let sent: Vec<_> = requests
        .iter()
        .filter(|(p, _, _)| p == "/v1/messages")
        .map(|(_, headers, _)| {
            headers
                .get("copilot-session-token")
                .map(|v| v.to_str().unwrap())
        })
        .collect();
    assert_eq!(
        sent,
        [
            None,
            Some("session-3"),
            Some("session-3"),
            Some("session-4"),
            Some("session-4"),
            Some("session-4"),
            Some("session-5"),
            None,
        ]
    );
    let (_, headers, _) = requests.last().unwrap();
    assert_eq!(headers["session-token"], "hyphen");
    assert_eq!(headers["session_token"], "underscore");
    assert_eq!(tokens.load(Ordering::Relaxed), 4);
    let paths: Vec<_> = requests.iter().map(|(path, _, _)| path.as_str()).collect();
    assert_eq!(
        &paths[..3],
        ["/copilot_internal/v2/token", "/models", "/v1/messages"]
    );
    assert_eq!(paths.iter().filter(|&&path| path == "/auto").count(), 5);
    assert!(!is_copilot_auto_messages_endpoint(
        "/v1/messages/count_tokens"
    ));
    server.abort();
}

/// 流式请求在 hyper 路径上必须用 `streaming_first_byte_timeout` 等响应头，
/// 不能沿用非流式超时：否则 Claude 供应商会卡到 10 分钟才触发故障转移。
#[tokio::test]
async fn streaming_header_wait_uses_first_byte_timeout_on_hyper_path() {
    // 应用启动时会安装 rustls provider；测试进程里手动装一次，hyper-util 客户端
    // 才能构建 TLS connector（http:// 目标本身不走 TLS）。
    let _ = rustls::crypto::ring::default_provider().install_default();
    // 接受连接、读完请求后一直不写响应头，直到客户端超时断开。
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            // 不写响应头，并且保持连接超过非流式超时，确保「拿不到响应头」时只能由
            // 首包超时结束，而不是服务端主动断开。连接可能被客户端连接池保活，
            // 读不到 EOF，所以有界等待后退出。
            std::thread::sleep(Duration::from_secs(15));
        }
    });

    let forwarder = test_forwarder(Duration::from_secs(10), Duration::from_millis(300));
    let started = std::time::Instant::now();
    let error = tokio::time::timeout(
        Duration::from_secs(12),
        forwarder.send_upstream(
            &format!("http://{addr}/v1/messages"),
            "stalled upstream",
            &http::Method::POST,
            http::HeaderMap::new(),
            &http::Extensions::new(),
            b"{}".to_vec(),
            true, // streaming
            true, // preserve_exact_header_case → hyper path
            None,
            None,
        ),
    )
    .await
    .expect("send_upstream must not hang")
    .err()
    .expect("stalled upstream must time out");
    assert!(
        matches!(error, ProxyError::Timeout(_)),
        "expected timeout, got {error:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "streaming header wait should use the 300ms first-byte timeout, took {:?}",
        started.elapsed()
    );
    // 不 join：服务端连接可能仍被客户端连接池保活，有界等待结束后线程自行退出。
    drop(server);
}

#[test]
fn codex_failover_model_mapping_skips_standalone_endpoints() {
    let mut forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    assert!(!forwarder.maps_codex_failover_model(&AppType::Codex, "/responses"));

    forwarder.failover_chain = true;
    for endpoint in ["/responses", "/responses/compact", "/chat/completions"] {
        assert!(
            forwarder.maps_codex_failover_model(&AppType::Codex, endpoint),
            "{endpoint}"
        );
    }
    for endpoint in [
        "/images/generations",
        "/images/edits",
        "/images/generations?client_version=0.145.0",
        "/alpha/search",
    ] {
        assert!(
            !forwarder.maps_codex_failover_model(&AppType::Codex, endpoint),
            "{endpoint}"
        );
    }
    assert!(!forwarder.maps_codex_failover_model(&AppType::GrokBuild, "/responses"));
}

/// Copilot 清洗会把孤儿 tool_result 降级成用户文本。按 forward() 用的同一组函数、同一顺序：
/// 客户端那一遍（子开关关闭，工具结果保留）→ 清洗 / 合并并再过滤 → 确定性请求 ID
/// （对已过滤正文算 SHA-256）。只差在被遮盖口令上的两个请求，ID 相同，正文里也没有口令。
#[test]
fn copilot_orphan_tool_results_are_redacted_before_the_request_id() {
    let fwd = test_forwarder(Duration::ZERO, Duration::ZERO).privacy_filter(PrivacyFilterConfig {
        enabled: true,
        filter_tool_results: false,
        ..Default::default()
    });
    let id = |password: &str| {
        let mut body = json!({
            "metadata": { "session_id": "known-session" },
            "messages": [
                { "role": "assistant", "content": [{ "type": "text", "text": "previous turn" }] },
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "missing",
                      "content": format!("password = {password}") }
                ]}
            ]
        });
        fwd.apply_privacy_filter(&AppType::Claude, &mut body, "client");
        // 子开关关闭：客户端那一遍不碰工具结果
        assert!(body.to_string().contains(password), "{body}");
        let body = fwd.copilot_rewrite_tool_results(&AppType::Claude, body);
        assert!(!body.to_string().contains(password), "{body}");
        super::super::copilot_optimizer::deterministic_request_id(&body, "known-session")
    };
    assert_eq!(id("4937"), id("4938"));
}

#[tokio::test]
async fn copilot_success_bookkeeping_preserves_actual_upstream_format() {
    for format in [
        Some(CodexUpstreamFormat::NativeResponses),
        Some(CodexUpstreamFormat::ChatCompletions),
        Some(CodexUpstreamFormat::Anthropic),
        None,
    ] {
        let mut forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
        let mut provider = test_provider_with_type(Some("github_copilot"));
        provider.meta.as_mut().unwrap().api_format = Some("openai_chat".to_string());
        forwarder.current_provider_id_at_start = provider.id.clone();
        forwarder.status.write().await.total_requests = 1;
        let response =
            ProxyResponse::buffered(StatusCode::OK, HeaderMap::new(), Bytes::from_static(b"{}"));

        let result = forwarder
            .finish_success(
                &provider,
                &AppType::Codex,
                false,
                (response, None, Some("resolved-model".to_string())),
                format,
            )
            .await;

        assert_eq!(result.codex_upstream_format, format);
        assert_eq!(result.outbound_model.as_deref(), Some("resolved-model"));
        assert_eq!(result.provider.id, provider.id);
        assert_eq!(result.response.status(), StatusCode::OK);
        let status = forwarder.status.read().await;
        assert_eq!(status.success_requests, 1);
        assert_eq!(status.failover_count, 0);
    }
}

#[test]
fn single_provider_retryable_log_uses_single_provider_code() {
    let error = ProxyError::UpstreamError {
        status: 429,
        body: Some(r#"{"error":{"message":"rate limit exceeded"}}"#.to_string()),
    };

    let (code, message) = build_retryable_failure_log("PackyCode-response", 1, 1, &error);

    assert_eq!(code, log_fwd::SINGLE_PROVIDER_FAILED);
    assert!(message.contains("Provider PackyCode-response 请求失败"));
    assert!(message.contains("上游 HTTP 429"));
    // 上游错误消息保留(截断)，用于诊断失败原因。
    assert!(message.contains("rate limit exceeded"));
    assert!(!message.contains("切换下一个"));
}

#[test]
fn multi_provider_retryable_log_keeps_failover_wording() {
    let error = ProxyError::Timeout("upstream timed out after 30s".to_string());

    let (code, message) = build_retryable_failure_log("primary", 1, 3, &error);

    assert_eq!(code, log_fwd::PROVIDER_FAILED_RETRY);
    assert!(message.contains("继续尝试下一个 (1/3)"));
    assert!(message.contains("请求超时"));
}

#[test]
fn single_provider_has_no_terminal_all_failed_log() {
    assert!(build_terminal_failure_log(1, 1, None).is_none());
}

#[test]
fn multi_provider_terminal_log_contains_last_error_summary() {
    let error = ProxyError::ForwardFailed("connection reset by peer".to_string());

    let (code, message) =
        build_terminal_failure_log(2, 2, Some(&error)).expect("expected terminal log");

    assert_eq!(code, log_fwd::ALL_PROVIDERS_FAILED);
    assert!(message.contains("已尝试 2/2 个 Provider，均失败"));
    assert!(message.contains("connection reset by peer"));
}

#[test]
fn summarize_text_for_log_collapses_whitespace_and_truncates() {
    let summary = summarize_text_for_log("line1\n\n line2   line3", 12);

    assert_eq!(summary, "line1 line2...");
}

#[test]
fn canonical_json_sorts_object_keys_for_cache_trace_hashes() {
    let left = json!({
        "tools": [
            {
                "parameters": {
                    "properties": {
                        "b": {"type": "string"},
                        "a": {"type": "number"}
                    },
                    "type": "object"
                },
                "name": "lookup"
            }
        ]
    });
    let right = json!({
        "tools": [
            {
                "name": "lookup",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "a": {"type": "number"},
                        "b": {"type": "string"}
                    }
                }
            }
        ]
    });

    assert_eq!(
        crate::proxy::json_canonical::canonical_json_string(&left),
        crate::proxy::json_canonical::canonical_json_string(&right)
    );
    assert_eq!(
        short_value_hash(Some(&left)),
        short_value_hash(Some(&right))
    );
}

#[test]
fn prepare_upstream_request_body_filters_private_fields_and_canonicalizes_order() {
    let body = json!({
        "z": 1,
        "_internal": "drop",
        "tools": [
            {
                "name": "lookup",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "_id": {
                            "_private_note": "drop",
                            "type": "string"
                        },
                        "b": {"type": "number"},
                        "a": {"type": "string"}
                    }
                }
            }
        ],
        "a": 2
    });

    let prepared = prepare_upstream_request_body(body);

    assert!(prepared.get("_internal").is_none());
    assert!(prepared["tools"][0]["parameters"]["properties"]
        .get("_id")
        .is_some());
    assert!(prepared["tools"][0]["parameters"]["properties"]["_id"]
        .get("_private_note")
        .is_none());
    assert_eq!(
        serde_json::to_string(&prepared).unwrap(),
        r#"{"a":2,"tools":[{"name":"lookup","parameters":{"properties":{"_id":{"type":"string"},"a":{"type":"string"},"b":{"type":"number"}},"type":"object"}}],"z":1}"#
    );
}

#[test]
fn local_proxy_body_overrides_deep_merge_final_body_without_stream() {
    let mut body = json!({
        "model": "before",
        "stream": false,
        "metadata": {
            "keep": true,
            "temperature": 1
        },
        "messages": [{ "role": "user", "content": "hello" }]
    });
    let overrides = LocalProxyRequestOverrides {
        headers: HashMap::new(),
        body: Some(json!({
            "model": "after",
            "stream": true,
            "metadata": {
                "temperature": 0.2,
                "top_p": 0.9
            },
            "messages": []
        })),
    };

    assert!(apply_local_proxy_body_overrides(&mut body, &overrides));

    assert_eq!(body["model"], "after");
    assert_eq!(body["stream"], false);
    assert_eq!(body["metadata"]["keep"], true);
    assert_eq!(body["metadata"]["temperature"], 0.2);
    assert_eq!(body["metadata"]["top_p"], 0.9);
    assert_eq!(body["messages"], json!([]));
}

#[test]
fn local_proxy_header_overrides_replace_allowed_headers_only() {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::USER_AGENT,
        http::HeaderValue::from_static("original"),
    );
    headers.insert(
        http::header::AUTHORIZATION,
        http::HeaderValue::from_static("Bearer good"),
    );
    headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );

    let overrides = LocalProxyRequestOverrides {
        headers: HashMap::from([
            ("User-Agent".to_string(), "custom".to_string()),
            ("X-Test".to_string(), "ok".to_string()),
            ("Authorization".to_string(), "Bearer bad".to_string()),
            ("Content-Type".to_string(), "text/plain".to_string()),
            ("X-Bad".to_string(), "bad\nvalue".to_string()),
        ]),
        body: None,
    };

    apply_local_proxy_header_overrides(&mut headers, Some(&overrides), false);

    assert_eq!(
        headers
            .get(http::header::USER_AGENT)
            .and_then(|value| value.to_str().ok()),
        Some("custom")
    );
    assert_eq!(
        headers
            .get(http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer good")
    );
    assert_eq!(
        headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    assert_eq!(
        headers.get("x-test").and_then(|value| value.to_str().ok()),
        Some("ok")
    );
    assert!(headers.get("x-bad").is_none());

    let mut provider = Provider::with_id(
        "relay".to_string(),
        "Relay".to_string(),
        json!({"config": r#"
model_provider = "relay"
[model_providers.other.http_headers]
x-other = "must-not-leak"
[model_providers.relay.http_headers]
x-openai-actor-authorization = "local-image-extension"
Authorization = "Bearer bad"
x-bad = "bad\nvalue"
x-non-string = 1
"#}),
        None,
    );
    apply_codex_provider_header_overrides(&mut headers, &provider, false, false);
    assert_eq!(
        headers["x-openai-actor-authorization"],
        "local-image-extension"
    );
    assert_eq!(headers[http::header::AUTHORIZATION], "Bearer good");
    assert!(headers.get("x-other").is_none());
    assert!(headers.get("x-bad").is_none());
    assert!(headers.get("x-non-string").is_none());

    // Selecting another row reads only that row; no header is cached.
    provider.settings_config["config"] = json!(
        "model_provider = \"other\"\n[model_providers.other.http_headers]\nx-other = \"selected\""
    );
    let mut other_headers = http::HeaderMap::new();
    other_headers.insert(
        "x-openai-actor-authorization",
        http::HeaderValue::from_static("outgoing-route-marker"),
    );
    apply_codex_provider_header_overrides(&mut other_headers, &provider, false, false);
    assert_eq!(other_headers["x-other"], "selected");
    assert!(other_headers.get("x-openai-actor-authorization").is_none());
    let mut copilot_headers = http::HeaderMap::new();
    apply_codex_provider_header_overrides(&mut copilot_headers, &provider, false, true);
    assert!(copilot_headers.is_empty());

    // An official account never receives the route's marker or a row's headers.
    let mut official_headers = http::HeaderMap::new();
    official_headers.insert(
        "x-openai-actor-authorization",
        http::HeaderValue::from_static("outgoing-route-marker"),
    );
    apply_codex_provider_header_overrides(&mut official_headers, &provider, true, false);
    assert!(official_headers.is_empty());
}

#[test]
fn local_proxy_header_overrides_are_skipped_for_copilot() {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::USER_AGENT,
        http::HeaderValue::from_static("copilot"),
    );
    let overrides = LocalProxyRequestOverrides {
        headers: HashMap::from([("User-Agent".to_string(), "custom".to_string())]),
        body: None,
    };

    apply_local_proxy_header_overrides(&mut headers, Some(&overrides), true);

    assert_eq!(
        headers
            .get(http::header::USER_AGENT)
            .and_then(|value| value.to_str().ok()),
        Some("copilot")
    );
}

#[tokio::test]
async fn non_streaming_success_is_buffered_before_marking_provider_successful() {
    let forwarder = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    let response = ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        futures::stream::once(async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            Ok::<Bytes, std::io::Error>(Bytes::from_static(b"{\"ok\":true}"))
        }),
    );

    let prepared = forwarder
        .prepare_success_response_for_failover(response, false, None)
        .await
        .expect("response should be buffered");

    assert_eq!(
        prepared
            .bytes_with_limit(MAX_RESPONSE_BODY_BYTES)
            .await
            .unwrap(),
        Bytes::from_static(b"{\"ok\":true}")
    );
}

#[tokio::test]
async fn non_streaming_body_read_error_is_retryable_before_success_record() {
    let forwarder = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    let response = ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        futures::stream::once(async {
            Err::<Bytes, std::io::Error>(std::io::Error::other("body boom"))
        }),
    );

    let err = match forwarder
        .prepare_success_response_for_failover(response, false, None)
        .await
    {
        Ok(_) => panic!("body read errors should fail the attempt"),
        Err(err) => err,
    };

    assert!(matches!(err, ProxyError::ForwardFailed(_)));
}

#[tokio::test]
async fn streaming_success_primes_first_chunk_and_replays_it() {
    let forwarder = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    let response = ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        futures::stream::iter(vec![
            Ok::<Bytes, std::io::Error>(Bytes::from_static(b"first")),
            Ok::<Bytes, std::io::Error>(Bytes::from_static(b"second")),
        ]),
    );

    let prepared = forwarder
        .prepare_success_response_for_failover(response, true, None)
        .await
        .expect("stream should be primed");

    assert_eq!(
        prepared
            .bytes_with_limit(MAX_RESPONSE_BODY_BYTES)
            .await
            .unwrap(),
        Bytes::from_static(b"firstsecond")
    );
}

#[tokio::test]
async fn streaming_first_chunk_error_is_retryable_before_success_record() {
    let forwarder = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    let response = ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        futures::stream::once(async {
            Err::<Bytes, std::io::Error>(std::io::Error::other("first chunk boom"))
        }),
    );

    let err = match forwarder
        .prepare_success_response_for_failover(response, true, None)
        .await
    {
        Ok(_) => panic!("first chunk errors should fail the attempt"),
        Err(err) => err,
    };

    assert!(matches!(err, ProxyError::ForwardFailed(_)));
}

#[tokio::test(start_paused = true)]
async fn responses_stream_start_deadline_is_absolute_across_lifecycle_events() {
    let forwarder = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    let response = ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        async_stream::stream! {
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_millis(400)).await;
                yield Ok::<Bytes, std::io::Error>(Bytes::from_static(
                    b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\"}}\n\n",
                ));
            }
        },
    );

    let started = tokio::time::Instant::now();
    let error = match forwarder.validate_responses_stream_start(response).await {
        Ok(_) => panic!("lifecycle events must not keep resetting the priming deadline"),
        Err(error) => error,
    };

    assert!(
        matches!(error, ProxyError::Timeout(_)),
        "expected priming timeout, got {error:?}"
    );
    assert!(
        started.elapsed() < Duration::from_millis(1100),
        "priming deadline should expire once after one second, elapsed {:?}",
        started.elapsed()
    );
}

#[test]
fn codex_oauth_session_headers_match_codex_cache_identity() {
    let headers = build_codex_oauth_session_headers("session-123");
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.insert(name, value);
    }

    assert_eq!(
        map.get("session_id"),
        Some(&HeaderValue::from_static("session-123"))
    );
    assert_eq!(
        map.get("x-client-request-id"),
        Some(&HeaderValue::from_static("session-123"))
    );
    assert_eq!(
        map.get("x-codex-window-id"),
        Some(&HeaderValue::from_static("session-123:0"))
    );
}

#[test]
fn managed_account_upstream_rejects_proxy_managed_placeholder_header() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_static("Bearer PROXY_MANAGED"),
    );

    let err = reject_proxy_placeholder_for_managed_account_upstream(
        "https://api.githubcopilot.com/chat/completions",
        &headers,
    )
    .expect_err("placeholder should be rejected before upstream");

    assert!(matches!(
        err,
        ProxyError::AuthError(message) if message.contains("PROXY_MANAGED")
    ));

    let xai_err = reject_proxy_placeholder_for_managed_account_upstream(
        "https://api.x.ai/v1/responses",
        &headers,
    )
    .expect_err("xAI placeholder should be rejected before upstream");
    assert!(matches!(
        xai_err,
        ProxyError::AuthError(message) if message.contains("PROXY_MANAGED")
    ));
}

#[test]
fn codex_oauth_upstream_rejects_proxy_managed_placeholder_header() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_static("Bearer PROXY_MANAGED"),
    );

    let err = reject_proxy_placeholder_for_managed_account_upstream(
        "https://chatgpt.com/backend-api/codex/responses",
        &headers,
    )
    .expect_err("placeholder should be rejected before upstream");

    assert!(matches!(
        err,
        ProxyError::AuthError(message) if message.contains("PROXY_MANAGED")
    ));
}

#[test]
fn non_managed_upstream_allows_proxy_managed_placeholder_guard() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_static("Bearer PROXY_MANAGED"),
    );

    reject_proxy_placeholder_for_managed_account_upstream(
        "https://api.example.com/v1/messages",
        &headers,
    )
    .expect("guard is scoped to managed-account upstreams");
}

#[test]
fn exact_header_case_preserved_for_native_claude_only() {
    let provider = test_provider_with_type(None);

    assert!(should_preserve_exact_header_case(
        "Claude",
        &provider,
        Some("anthropic"),
        false
    ));
    assert!(!should_preserve_exact_header_case(
        "Claude",
        &provider,
        Some("openai_responses"),
        false
    ));
    assert!(!should_preserve_exact_header_case(
        "Codex", &provider, None, false
    ));
    assert!(!should_preserve_exact_header_case(
        "Gemini", &provider, None, false
    ));
}

#[test]
fn exact_header_case_skipped_for_codex_oauth_and_copilot() {
    let codex_oauth = test_provider_with_type(Some("codex_oauth"));
    let copilot = test_provider_with_type(Some("github_copilot"));

    assert!(!should_preserve_exact_header_case(
        "Claude",
        &codex_oauth,
        Some("openai_responses"),
        false
    ));
    assert!(!should_preserve_exact_header_case(
        "Claude",
        &copilot,
        Some("openai_chat"),
        true
    ));
}

#[test]
fn rewrite_claude_transform_endpoint_strips_beta_for_chat_completions() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true&foo=bar",
        "openai_chat",
        false,
        &json!({ "model": "gpt-5.4" }),
    );

    assert_eq!(endpoint, "/v1/chat/completions?foo=bar");
    assert_eq!(passthrough_query.as_deref(), Some("foo=bar"));
}

#[test]
fn rewrite_claude_transform_endpoint_strips_beta_for_responses() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/claude/v1/messages?beta=true&x-id=1",
        "openai_responses",
        false,
        &json!({ "model": "gpt-5.4" }),
    );

    assert_eq!(endpoint, "/v1/responses?x-id=1");
    assert_eq!(passthrough_query.as_deref(), Some("x-id=1"));
}

#[test]
fn rewrite_codex_responses_endpoint_to_chat_preserves_query() {
    let (endpoint, passthrough_query) =
        rewrite_codex_responses_endpoint_to_chat("/v1/responses?foo=bar");

    assert_eq!(endpoint, "/chat/completions?foo=bar");
    assert_eq!(passthrough_query.as_deref(), Some("foo=bar"));
}

#[test]
fn prepend_claude_code_system_prompt_from_string() {
    let mut body = json!({ "system": "You are a Codex agent." });
    prepend_claude_code_system_prompt(&mut body);
    let system = body["system"].as_array().unwrap();
    assert_eq!(system[0]["text"], CLAUDE_CODE_SYSTEM_IDENTITY);
    assert_eq!(system[1]["text"], "You are a Codex agent.");
}

#[test]
fn prepend_claude_code_system_prompt_when_absent() {
    let mut body = json!({});
    prepend_claude_code_system_prompt(&mut body);
    let system = body["system"].as_array().unwrap();
    assert_eq!(system.len(), 1);
    assert_eq!(system[0]["text"], CLAUDE_CODE_SYSTEM_IDENTITY);
}

#[test]
fn prepend_claude_code_system_prompt_is_idempotent() {
    let mut body = json!({ "system": "orig" });
    prepend_claude_code_system_prompt(&mut body);
    prepend_claude_code_system_prompt(&mut body);
    let system = body["system"].as_array().unwrap();
    assert_eq!(system.len(), 2);
    assert_eq!(system[0]["text"], CLAUDE_CODE_SYSTEM_IDENTITY);
    assert_eq!(system[1]["text"], "orig");
}

#[test]
fn rewrite_codex_responses_endpoint_to_anthropic_preserves_query() {
    let (endpoint, passthrough_query) =
        rewrite_codex_responses_endpoint_to_anthropic("/responses?x=1");
    assert_eq!(endpoint, "/v1/messages?x=1");
    assert_eq!(passthrough_query.as_deref(), Some("x=1"));

    let (endpoint, _) = rewrite_codex_responses_endpoint_to_anthropic("/v1/responses");
    assert_eq!(endpoint, "/v1/messages");
}

#[test]
fn codex_anthropic_full_endpoint_guard_avoids_double_messages() {
    // On the Codex→Anthropic path a base URL already ending in `/v1/messages` (switch
    // off) must be treated as a full endpoint by the real `base_url_is_full_endpoint`.

    // Without the guard, build_url would concatenate the pasted endpoint with the
    // rewritten `/v1/messages` target, producing a broken double suffix.
    use super::super::providers::ProviderAdapter;
    let doubled = super::super::providers::CodexAdapter::new()
        .build_url("https://host.example/v1/messages", "/v1/messages");
    assert_eq!(doubled, "https://host.example/v1/messages/v1/messages");

    // With the guard, the pasted URL is used verbatim (plus preserved query). Includes
    // query/fragment/whitespace suffixes, which must not hide the endpoint (fix: a base
    // like `.../v1/messages?beta=true` previously evaded the suffix check).
    for base in [
        "https://host.example/v1/messages",
        "https://host.example/v1/messages/",
        "https://host.example/api/v1/messages", // prefixed gateway
        "https://host.example/v1/messages?beta=true",
        "https://host.example/v1/messages/?beta=true",
        "https://host.example/v1/messages#frag",
        "  https://host.example/v1/messages  ",
    ] {
        assert!(
            base_url_is_full_endpoint(base, "/v1/messages"),
            "expected full-endpoint match: {base:?}"
        );
    }
    assert_eq!(
        append_query_to_full_url("https://host.example/v1/messages", Some("x=1")),
        "https://host.example/v1/messages?x=1"
    );
    // A base URL that already carries its own query is preserved verbatim (no double
    // `/v1/messages`, query kept).
    assert_eq!(
        append_query_to_full_url("https://host.example/v1/messages?beta=true", None),
        "https://host.example/v1/messages?beta=true"
    );

    // A non-endpoint base (origin/prefix) must NOT match, so build_url still appends.
    assert!(!base_url_is_full_endpoint(
        "https://host.example",
        "/v1/messages"
    ));
    assert!(!base_url_is_full_endpoint(
        "https://host.example/v1",
        "/v1/messages"
    ));
    // The shared helper also backs the Chat path's `/chat/completions` guard.
    assert!(base_url_is_full_endpoint(
        "https://host.example/v1/chat/completions?api-version=2024",
        "/chat/completions"
    ));
}

#[test]
fn codex_client_fingerprint_headers_are_dropped_for_anthropic_upstreams() {
    // Codex/OpenAI fingerprints a native Claude Code client never sends → must drop.
    for header in [
        "originator",
        "session_id",
        "session-id",
        "thread-id",
        "conversation_id",
        "chatgpt-account-id",
        "x-openai-subagent",
        "x-client-request-id",
        "x-codex-window-id",
        "openai-beta",
        "openai-organization",
        "openai-project",
        "version",
        "x-stainless-lang",
        "x-stainless-runtime",
        "x-codex-turn-id",
        // ChatGPT 登录态下的身份头，Stack 请求发往第三方时同样不能带出去。
        "x-oai-attestation",
        "x-openai-fedramp",
        "x-openai-account-routing-override",
        "x-openai-memgen-request",
        "x-openai-internal-codex-responses-lite",
        "x-responsesapi-include-timing-metrics",
    ] {
        assert!(
            is_codex_client_fingerprint_header(header),
            "expected {header} to be dropped while impersonating Claude Code"
        );
    }

    // Headers a real Claude Code client sends (or that the forwarder rebuilds) must
    // NOT be caught by the denylist.
    for header in [
        "anthropic-version",
        "anthropic-beta",
        "user-agent",
        "accept",
        "content-type",
        "x-app",
    ] {
        assert!(
            !is_codex_client_fingerprint_header(header),
            "{header} must be preserved while impersonating Claude Code"
        );
    }
}

#[test]
fn codex_anthropic_2xx_error_envelope_is_detected_for_failover() {
    let body = br#"{"type":"error","error":{"type":"overloaded_error","message":"busy"}}"#;
    let envelope = codex_anthropic_failure_envelope(body).expect("failure envelope");
    assert_eq!(envelope.error_type, "overloaded_error");
    assert_eq!(envelope.message, "busy");
    assert!(codex_anthropic_failure_envelope(br#"{"type":"message","content":[]}"#).is_none());
}

#[test]
fn responses_2xx_failure_is_detected_for_failover() {
    let envelope = responses_failure_envelope(
        br#"{"status":"failed","error":{"type":"server_error","message":"busy"},"output":[]}"#,
    )
    .expect("failure envelope");
    assert_eq!(envelope.error_type, "server_error");
    assert_eq!(envelope.message, "busy");

    let cancelled = responses_failure_envelope(br#"{"status":"cancelled","output":[]}"#)
        .expect("failure envelope");
    assert_eq!(cancelled.error_type, "cancelled");
    assert_eq!(cancelled.message, "response generation was cancelled");

    assert!(responses_failure_envelope(
        br#"{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[]}"#
    )
    .is_none());
    assert!(
        responses_failure_envelope(br#"{"status":"completed","error":null,"output":[]}"#).is_none()
    );
}

#[test]
fn upstream_failure_on_success_path_carries_type_and_message_at_502() {
    let envelope = UpstreamFailureEnvelope {
        error_type: "upstream_error".to_string(),
        message: "Upstream service temporarily unavailable".to_string(),
    };
    let ProxyError::UpstreamError { status, body } = upstream_failure_on_success_path(&envelope)
    else {
        panic!("expected an upstream error");
    };
    assert_eq!(status, 502);
    let parsed: Value =
        serde_json::from_str(&body.expect("envelope body")).expect("valid json body");
    assert_eq!(
        parsed.pointer("/error/type").and_then(Value::as_str),
        Some("upstream_error")
    );
    assert_eq!(
        parsed.pointer("/error/message").and_then(Value::as_str),
        Some("Upstream service temporarily unavailable")
    );
}

#[test]
fn responses_stream_start_semantic_failure_maps_to_retryable_upstream_error() {
    let created = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\"}}"
    );
    assert!(inspect_responses_start_event(created).is_none());

    let failed = concat!(
        "event: response.failed\n",
        "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"type\":\"server_error\",\"message\":\"boom\"}}}"
    );
    match inspect_responses_start_event(failed) {
        Some(Err(ProxyError::UpstreamError {
            status: 502,
            body: Some(body),
        })) => {
            assert!(body.contains("\"type\":\"server_error\""));
            assert!(body.contains("boom"));
        }
        other => panic!("expected an upstream 502, got {other:?}"),
    }
    // The upstream failure must keep failover semantics: 502 stays retryable.
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let provider = test_provider_with_type(None);
    assert_eq!(
        forwarder.categorize_proxy_error(
            &ProxyError::UpstreamError {
                status: 502,
                body: None,
            },
            &provider,
        ),
        ErrorCategory::Retryable
    );

    let delta = concat!(
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}"
    );
    assert!(matches!(inspect_responses_start_event(delta), Some(Ok(()))));
}

/// 输出前说验不了密文（#9424）：改成上游 400，回到重试循环做密文整流，不当转换错误换家。
#[test]
fn responses_stream_start_opaque_rejection_becomes_upstream_error() {
    let foreign_resource = concat!(
        "event: response.failed\n",
        "data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"The requested item was created under a different Azure OpenAI resource.\"}}}"
    );
    let Some(Err(ProxyError::UpstreamError {
        status: 400,
        body: Some(body),
    })) = inspect_responses_start_event(foreign_resource)
    else {
        panic!("expected an upstream 400");
    };
    assert!(body.contains("different Azure OpenAI resource"));

    let error_event = concat!(
        "event: error\n",
        "data: {\"type\":\"error\",\"error\":{\"code\":\"invalid_encrypted_content\",\"message\":\"bad\"}}"
    );
    assert!(matches!(
        inspect_responses_start_event(error_event),
        Some(Err(ProxyError::UpstreamError { status: 400, .. }))
    ));

    assert!(matches!(
        inspect_responses_json_document(
            r#"{"status":"failed","error":{"code":"invalid_encrypted_content","message":"bad"}}"#
        ),
        Some(Err(ProxyError::UpstreamError { status: 400, .. }))
    ));
}

#[test]
fn responses_stream_start_accepts_unlabelled_whole_json() {
    assert!(matches!(
        inspect_responses_json_document(
            r#"{
                "status": "completed",

                "output": []
            }"#
        ),
        Some(Ok(()))
    ));
    assert!(inspect_responses_json_document(r#"{"status":"completed""#).is_none());

    let failed = inspect_responses_json_document(
        r#"{"status":"failed","error":{"message":"backend unavailable"}}"#,
    );
    assert!(matches!(
        failed,
        Some(Err(ProxyError::UpstreamError { status: 502, body: Some(body) }))
            if body.contains("backend unavailable")
    ));
}

#[test]
fn codex_anthropic_cache_is_default_on_but_honors_sub_switch() {
    let default = codex_anthropic_cache_config(&OptimizerConfig::default());
    assert!(default.enabled);
    assert!(default.cache_injection);

    let disabled = codex_anthropic_cache_config(&OptimizerConfig {
        cache_injection: false,
        ..OptimizerConfig::default()
    });
    assert!(disabled.enabled);
    assert!(!disabled.cache_injection);
}

#[test]
fn invalid_client_history_is_not_retryable() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let provider = test_provider_with_type(None);
    assert_eq!(
        forwarder.categorize_proxy_error(
            &ProxyError::InvalidRequest("invalid historical tool arguments".to_string()),
            &provider,
        ),
        ErrorCategory::NonRetryable
    );
}

#[test]
fn official_codex_failures_are_not_retryable() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let mut provider = test_provider_with_type(None);
    provider.id = "codex-official".to_string();
    provider.category = Some("official".to_string());

    for error in [
        ProxyError::AuthError("restart Codex".to_string()),
        ProxyError::UpstreamError {
            status: 401,
            body: None,
        },
        ProxyError::UpstreamError {
            status: 403,
            body: None,
        },
        ProxyError::UpstreamError {
            status: 429,
            body: None,
        },
        ProxyError::Timeout("timeout".to_string()),
    ] {
        assert_eq!(
            forwarder.categorize_proxy_error(&error, &provider),
            ErrorCategory::NonRetryable
        );
    }
}

#[test]
fn xai_oauth_token_auth_failures_are_not_retryable() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let provider = test_provider_with_type(Some("xai_oauth"));

    // 本地取 token 失败 = 账号级问题（需重新登录），failover 无济于事
    assert_eq!(
        forwarder.categorize_proxy_error(
            &ProxyError::AuthError("xAI OAuth 认证失败".to_string()),
            &provider,
        ),
        ErrorCategory::NonRetryable
    );
    // 上游 401/403 保持 Retryable：换 provider 可能持有可用的 key
    assert_eq!(
        forwarder.categorize_proxy_error(
            &ProxyError::UpstreamError {
                status: 401,
                body: None,
            },
            &provider,
        ),
        ErrorCategory::Retryable
    );
}

#[test]
fn official_codex_rejects_stale_proxy_placeholder_with_restart_hint() {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::AUTHORIZATION,
        HeaderValue::from_static("Bearer PROXY_MANAGED"),
    );
    let mut provider = test_provider_with_type(None);
    provider.id = "codex-official".to_string();
    provider.category = Some("official".to_string());
    let error = validate_codex_official_authorization(&headers, &provider, None, None)
        .expect_err("stale placeholder must be rejected");
    assert!(matches!(
        error,
        ProxyError::AuthError(message)
            if message.contains("重启 Codex") && message.contains("新建会话")
    ));
}

#[test]
fn managed_codex_official_rejects_a_different_session_account() {
    let mut provider = test_provider_with_type(Some("codex_oauth"));
    provider.category = Some("official".to_string());
    provider.meta.as_mut().expect("provider meta").auth_binding =
        Some(crate::provider::AuthBinding {
            source: crate::provider::AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("local-account-b".to_string()),
        });

    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::AUTHORIZATION,
        HeaderValue::from_static("Bearer account-a-token"),
    );
    headers.insert(
        "chatgpt-account-id",
        HeaderValue::from_static("workspace-shared"),
    );
    let error = validate_codex_official_authorization(
        &headers,
        &provider,
        Some("workspace-shared"),
        Some(false),
    )
    .expect_err("another user's bearer in the same workspace must be rejected");
    assert!(matches!(error, ProxyError::AuthError(message) if message.contains("重启 Codex")));

    validate_codex_official_authorization(
        &headers,
        &provider,
        Some("workspace-shared"),
        Some(true),
    )
    .expect("the selected account may pass through");
}

#[test]
fn rewrite_codex_responses_compact_endpoint_to_chat_preserves_query() {
    let (endpoint, passthrough_query) =
        rewrite_codex_responses_endpoint_to_chat("/v1/responses/compact?foo=bar");

    assert_eq!(endpoint, "/chat/completions?foo=bar");
    assert_eq!(passthrough_query.as_deref(), Some("foo=bar"));
}

#[test]
fn rewrite_claude_transform_endpoint_uses_copilot_path() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true&x-id=1",
        "anthropic",
        true,
        &json!({ "model": "claude-sonnet-4-6" }),
    );

    assert_eq!(endpoint, "/chat/completions?x-id=1");
    assert_eq!(passthrough_query.as_deref(), Some("x-id=1"));
}

#[test]
fn rewrite_claude_transform_endpoint_uses_copilot_responses_path() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true&x-id=1",
        "openai_responses",
        true,
        &json!({ "model": "gpt-5.4" }),
    );

    assert_eq!(endpoint, "/v1/responses?x-id=1");
    assert_eq!(passthrough_query.as_deref(), Some("x-id=1"));
}

#[test]
fn rewrite_claude_transform_endpoint_maps_gemini_generate_content() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true&x-id=1",
        "gemini_native",
        false,
        &json!({ "model": "gemini-2.5-pro" }),
    );

    assert_eq!(
        endpoint,
        "/v1beta/models/gemini-2.5-pro:generateContent?x-id=1"
    );
    assert_eq!(passthrough_query.as_deref(), Some("x-id=1"));
}

/// Regression: body.model arriving as the resource-name form
/// `models/gemini-2.5-pro` must not produce a doubled
/// `/v1beta/models/models/...` path.
#[test]
fn rewrite_claude_transform_endpoint_strips_gemini_model_resource_prefix() {
    let (endpoint, _) = rewrite_claude_transform_endpoint(
        "/v1/messages",
        "gemini_native",
        false,
        &json!({ "model": "models/gemini-2.5-pro" }),
    );

    assert_eq!(endpoint, "/v1beta/models/gemini-2.5-pro:generateContent");
}

#[test]
fn rewrite_claude_transform_endpoint_maps_gemini_streaming() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true",
        "gemini_native",
        false,
        &json!({ "model": "gemini-2.5-flash", "stream": true }),
    );

    assert_eq!(
        endpoint,
        "/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
    );
    assert_eq!(passthrough_query.as_deref(), Some("alt=sse"));
}

#[test]
fn append_query_to_full_url_preserves_existing_query_string() {
    let url = append_query_to_full_url("https://relay.example/api?foo=bar", Some("x-id=1"));

    assert_eq!(url, "https://relay.example/api?foo=bar&x-id=1");
}

#[test]
fn alpha_search_rewrites_known_full_responses_urls() {
    let cases = [
        (
            "https://relay.example/Gateway/%2F/v1/Responses/Compact/?api-version=CaseValue#fragment",
            "https://relay.example/Gateway/%2F/v1/alpha/search?api-version=CaseValue&client_version=0.144.6",
        ),
        (
            "https://relay.example/v1/responses",
            "https://relay.example/v1/alpha/search?client_version=0.144.6",
        ),
        (
            "https://relay.example/backend-api/codex/responses/compact/",
            "https://relay.example/backend-api/codex/alpha/search?client_version=0.144.6",
        ),
        (
            "https://relay.example/custom/%2F/v1/responses?api-version=2026-07",
            "https://relay.example/custom/%2F/v1/alpha/search?api-version=2026-07&client_version=0.144.6",
        ),
    ];

    for (base_url, expected) in cases {
        assert_eq!(
            rewrite_codex_standalone_full_url(
                base_url,
                Some("client_version=0.144.6"),
                CodexStandaloneEndpoint::AlphaSearch,
            )
            .expect("known Responses full URL should be rewritable"),
            expected
        );
    }
}

#[test]
fn images_generations_rewrites_known_full_codex_urls() {
    let cases = [
        (
            "https://relay.example/Gateway/v1/Images/Edits/?api-version=CaseValue#fragment",
            "https://relay.example/Gateway/v1/images/generations?api-version=CaseValue&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/responses",
            "https://relay.example/v1/images/generations?client_version=0.145.0",
        ),
        (
            "https://relay.example/backend-api/codex/responses/compact/",
            "https://relay.example/backend-api/codex/images/generations?client_version=0.145.0",
        ),
        (
            "https://relay.example/custom/%2F/v1/responses?api-version=2026-07",
            "https://relay.example/custom/%2F/v1/images/generations?api-version=2026-07&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/chat/completions?api-version=2026-07",
            "https://relay.example/v1/images/generations?api-version=2026-07&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/images/edits",
            "https://relay.example/v1/images/generations?client_version=0.145.0",
        ),
    ];

    for (base_url, expected) in cases {
        assert_eq!(
            rewrite_codex_standalone_full_url(
                base_url,
                Some("client_version=0.145.0"),
                CodexStandaloneEndpoint::ImagesGenerations,
            )
            .expect("known Codex full URL should be rewritable"),
            expected
        );
    }
}

#[test]
fn images_generations_preserves_existing_full_images_url() {
    let url = rewrite_codex_standalone_full_url(
        "https://relay.example/v1/images/generations?api-version=2026-07",
        Some("client_version=0.145.0"),
        CodexStandaloneEndpoint::ImagesGenerations,
    )
    .expect("full Images URL should be preserved");

    assert_eq!(
        url,
        "https://relay.example/v1/images/generations?api-version=2026-07&client_version=0.145.0"
    );
}

#[test]
fn images_generations_rejects_opaque_full_url_instead_of_misrouting_payload() {
    let error = rewrite_codex_standalone_full_url(
        "https://relay.example/custom/rpc-endpoint",
        Some("client_version=0.145.0"),
        CodexStandaloneEndpoint::ImagesGenerations,
    )
    .expect_err("opaque endpoint must fail closed");

    assert!(matches!(
        error,
        ProxyError::ConfigError(message)
            if message.contains("cannot derive /images/generations")
    ));
}

#[test]
fn codex_standalone_endpoint_recognizes_images_edits() {
    assert!(matches!(
        CodexStandaloneEndpoint::from_effective_endpoint("/images/edits?client_version=0.145.0"),
        Some(CodexStandaloneEndpoint::ImagesEdits)
    ));
    // Codex ImageGen never calls the variations route; keep it unrouted.
    assert!(CodexStandaloneEndpoint::from_effective_endpoint("/images/variations").is_none());
}

#[test]
fn images_edits_rewrites_known_full_codex_urls() {
    let cases = [
        (
            "https://relay.example/Gateway/v1/Chat/Completions/?api-version=CaseValue#fragment",
            "https://relay.example/Gateway/v1/images/edits?api-version=CaseValue&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/responses",
            "https://relay.example/v1/images/edits?client_version=0.145.0",
        ),
        (
            "https://relay.example/backend-api/codex/responses/compact/",
            "https://relay.example/backend-api/codex/images/edits?client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/chat/completions?api-version=2026-07",
            "https://relay.example/v1/images/edits?api-version=2026-07&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/images/generations?api-version=2026-07",
            "https://relay.example/v1/images/edits?api-version=2026-07&client_version=0.145.0",
        ),
    ];

    for (base_url, expected) in cases {
        assert_eq!(
            rewrite_codex_standalone_full_url(
                base_url,
                Some("client_version=0.145.0"),
                CodexStandaloneEndpoint::ImagesEdits,
            )
            .expect("known Codex full URL should be rewritable"),
            expected
        );
    }
}

#[test]
fn images_edits_preserves_existing_full_edits_url() {
    let url = rewrite_codex_standalone_full_url(
        "https://relay.example/v1/images/edits?api-version=2026-07",
        Some("client_version=0.145.0"),
        CodexStandaloneEndpoint::ImagesEdits,
    )
    .expect("full Images edits URL should be preserved");

    assert_eq!(
        url,
        "https://relay.example/v1/images/edits?api-version=2026-07&client_version=0.145.0"
    );
}

#[test]
fn images_edits_rejects_opaque_full_url_instead_of_misrouting_payload() {
    let error = rewrite_codex_standalone_full_url(
        "https://relay.example/custom/rpc-endpoint",
        Some("client_version=0.145.0"),
        CodexStandaloneEndpoint::ImagesEdits,
    )
    .expect_err("opaque endpoint must fail closed");

    assert!(matches!(
        error,
        ProxyError::ConfigError(message)
            if message.contains("cannot derive /images/edits")
    ));
}

#[test]
fn alpha_search_rejects_opaque_full_url_instead_of_misrouting_payload() {
    let error = rewrite_codex_standalone_full_url(
        "https://relay.example/custom/rpc-endpoint",
        Some("client_version=0.144.6"),
        CodexStandaloneEndpoint::AlphaSearch,
    )
    .expect_err("opaque endpoint must fail closed");

    assert!(matches!(
        error,
        ProxyError::ConfigError(message)
            if message.contains("cannot derive /alpha/search")
    ));
}

#[test]
fn build_gemini_native_url_uses_origin_when_base_ends_with_v1beta() {
    let url = crate::proxy::gemini_url::build_gemini_native_url(
        "https://generativelanguage.googleapis.com/v1beta",
        "/v1beta/models/gemini-2.5-pro:generateContent",
    );

    assert_eq!(
        url,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro:generateContent"
    );
}

#[test]
fn build_gemini_native_url_uses_origin_when_base_already_contains_models_prefix() {
    let url = crate::proxy::gemini_url::build_gemini_native_url(
        "https://generativelanguage.googleapis.com/v1beta/models",
        "/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
    );

    assert_eq!(
        url,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
    );
}

#[test]
fn resolve_gemini_native_url_keeps_opaque_full_url_as_is() {
    let url = crate::proxy::gemini_url::resolve_gemini_native_url(
        "https://relay.example/custom/generate-content",
        "/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
        true,
    );

    assert_eq!(url, "https://relay.example/custom/generate-content?alt=sse");
}

#[test]
fn force_identity_for_stream_flag_requests() {
    let headers = HeaderMap::new();

    assert!(should_force_identity_encoding(
        "/v1/responses",
        &json!({ "stream": true }),
        &headers
    ));
}

#[test]
fn force_identity_for_gemini_stream_endpoints() {
    let headers = HeaderMap::new();

    assert!(should_force_identity_encoding(
        "/v1beta/models/gemini-2.5-pro:streamGenerateContent?alt=sse",
        &json!({ "model": "gemini-2.5-pro" }),
        &headers
    ));
}

#[test]
fn streaming_request_detects_gemini_sse_without_body_stream_flag() {
    let headers = HeaderMap::new();

    assert!(is_streaming_request(
        "/v1beta/models/gemini-2.5-pro:streamGenerateContent?alt=sse",
        &json!({ "model": "gemini-2.5-pro" }),
        &headers
    ));
}

#[test]
fn force_identity_for_sse_accept_header() {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));

    assert!(should_force_identity_encoding(
        "/v1/responses",
        &json!({ "model": "gpt-5" }),
        &headers
    ));
}

#[test]
fn non_streaming_requests_allow_automatic_compression() {
    let headers = HeaderMap::new();

    assert!(!should_force_identity_encoding(
        "/v1/responses",
        &json!({ "model": "gpt-5" }),
        &headers
    ));
}

// ==================== Copilot 动态 endpoint 路由相关测试 ====================

fn codex_copilot_headers(forwarder: &RequestForwarder, body: &Value) -> HeaderMap {
    let mut headers =
        super::super::providers::copilot_auth::build_copilot_request_headers("test-token").unwrap();
    let request_id = headers
        .iter()
        .find(|(name, _)| name.as_str() == "x-request-id")
        .unwrap()
        .1
        .clone();
    if let Some(context) = forwarder.codex_copilot_request_context(true, body) {
        context
            .apply_headers(
                &mut headers,
                forwarder.copilot_optimizer_config.request_classification,
            )
            .unwrap();
    }
    let headers: HeaderMap = headers.into_iter().collect();
    assert_eq!(headers["x-request-id"], request_id);
    assert_eq!(headers["x-agent-task-id"], request_id);
    headers
}

#[test]
fn codex_copilot_tool_continuations_receive_agent_and_session_headers() {
    let mut forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    forwarder.session_id = "codex_12345678-1234-1234-1234-123456789abc".to_string();
    forwarder.session_client_provided = true;
    for item_type in [
        "function_call_output",
        "custom_tool_call_output",
        "tool_search_output",
    ] {
        for stream in [false, true] {
            let body = json!({
                "input": [{"type": item_type, "call_id": "call-1", "output": "done"}],
                "stream": stream
            });
            let headers = codex_copilot_headers(&forwarder, &body);
            assert_eq!(headers["x-initiator"], "agent", "{body}");
            assert_eq!(
                headers["x-interaction-id"].to_str().unwrap(),
                super::super::copilot_optimizer::deterministic_interaction_id(
                    &forwarder.session_id
                )
                .unwrap()
            );
            assert_eq!(headers["x-interaction-type"], "conversation-agent");
        }
    }
}

#[test]
fn codex_copilot_headers_reuse_client_session_across_turns() {
    let first = json!({"input": "Read the file"});
    let continuation = json!({
        "input": [{"type": "function_call_output", "call_id": "call-1", "output": "done"}]
    });
    for source in [
        "session_id",
        "x-session-id",
        "session-id",
        "thread-id",
        "metadata",
    ] {
        let mut headers = HeaderMap::new();
        let mut body = first.clone();
        let session_id = "12345678-1234-1234-1234-123456789abc";
        if source == "metadata" {
            body["metadata"] = json!({"session_id": session_id});
        } else {
            headers.insert(source, HeaderValue::from_static(session_id));
        }
        let session = super::super::session::extract_session_id(&headers, &body, "codex");
        let mut forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
        forwarder.session_id = session.session_id;
        forwarder.session_client_provided = session.client_provided;
        let first_headers = codex_copilot_headers(&forwarder, &first);
        let next_headers = codex_copilot_headers(&forwarder, &continuation);
        assert_eq!(first_headers["x-initiator"], "user");
        assert_eq!(next_headers["x-initiator"], "agent");
        assert_eq!(
            first_headers["x-interaction-id"], next_headers["x-interaction-id"],
            "{source}"
        );
    }
}

#[test]
fn codex_copilot_headers_honor_switches_and_do_not_invent_sessions() {
    let body = json!({
        "previous_response_id": "resp-not-a-session",
        "input": [{"type": "function_call_output", "call_id": "call-1", "output": "done"}]
    });
    let session = super::super::session::extract_session_id(&HeaderMap::new(), &body, "codex");
    let mut forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    forwarder.session_id = session.session_id;
    forwarder.session_client_provided = session.client_provided;
    let headers = codex_copilot_headers(&forwarder, &body);
    assert_eq!(headers["x-initiator"], "agent");
    assert!(!headers.contains_key("x-interaction-id"));

    forwarder.session_client_provided = true;
    forwarder.copilot_optimizer_config.request_classification = false;
    let headers = codex_copilot_headers(&forwarder, &body);
    assert_eq!(headers["x-initiator"], "user");
    assert!(headers.contains_key("x-interaction-id"));

    forwarder.copilot_optimizer_config.enabled = false;
    let headers = codex_copilot_headers(&forwarder, &body);
    assert_eq!(headers["x-initiator"], "user");
    assert!(!headers.contains_key("x-interaction-id"));

    forwarder.copilot_optimizer_config.enabled = true;
    assert!(forwarder
        .codex_copilot_request_context(false, &body)
        .is_none());
}

#[test]
fn codex_copilot_new_user_input_is_not_a_replayed_tool_continuation() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let body = json!({
        "input": [
            {"type": "function_call_output", "call_id": "call-1", "output": "done"},
            {"role": "assistant", "content": "The file is updated"},
            {"role": "user", "content": "Explain a different file"}
        ]
    });
    assert_eq!(
        codex_copilot_headers(&forwarder, &body)["x-initiator"],
        "user"
    );
}

#[test]
fn copilot_request_context_preserves_claude_header_overrides() {
    let mut headers =
        super::super::providers::copilot_auth::build_copilot_request_headers("test-token").unwrap();
    let context = CopilotRequestContext {
        classification: super::super::copilot_optimizer::CopilotClassification {
            initiator: "agent",
            is_warmup: false,
            is_compact: false,
            is_subagent: true,
        },
        request_id: Some("12345678-1234-1234-1234-123456789abc".to_string()),
        interaction_id: Some("abcdef12-1234-1234-1234-123456789abc".to_string()),
    };
    context.apply_headers(&mut headers, true).unwrap();
    let headers: HeaderMap = headers.into_iter().collect();
    assert_eq!(headers["x-initiator"], "agent");
    assert_eq!(headers["x-interaction-type"], "conversation-subagent");
    assert_eq!(
        headers["x-request-id"],
        context.request_id.as_deref().unwrap()
    );
    assert_eq!(headers["x-agent-task-id"], headers["x-request-id"]);
    assert_eq!(
        headers["x-interaction-id"],
        context.interaction_id.as_deref().unwrap()
    );
}

#[test]
fn anthropic_rectifiers_cover_copilot_native_messages() {
    for provider_type in [
        ProviderType::Claude,
        ProviderType::ClaudeAuth,
        ProviderType::GitHubCopilot,
    ] {
        assert!(uses_anthropic_rectifiers(Some(provider_type)));
    }
    for provider_type in [ProviderType::OpenRouter, ProviderType::CodexOAuth] {
        assert!(!uses_anthropic_rectifiers(Some(provider_type)));
    }
    assert!(!uses_anthropic_rectifiers(None));
}

#[test]
fn copilot_auto_prefers_responses_for_non_anthropic_models() {
    use crate::proxy::providers::copilot_model_map::CopilotProtocol;
    let protocol = |vendor: &str, endpoints: &[&str]| {
        let endpoints: Vec<String> = endpoints.iter().map(|e| e.to_string()).collect();
        copilot_auto_claude_transport(vendor, &endpoints).map(|t| t.protocol)
    };
    // Free 账号的 Auto 会话只在 /responses 上有效，两个都支持时不能选 chat。
    assert_eq!(
        protocol("Microsoft", &["/chat/completions", "/responses"]),
        Some(CopilotProtocol::Responses)
    );
    assert_eq!(
        protocol("OpenAI", &["/responses", "ws:/responses"]),
        Some(CopilotProtocol::Responses)
    );
    assert_eq!(
        protocol("Moonshot", &["/chat/completions"]),
        Some(CopilotProtocol::Chat)
    );
    assert_eq!(
        protocol("Anthropic", &["/chat/completions", "/v1/messages"]),
        Some(CopilotProtocol::Messages)
    );
    assert_eq!(protocol("Example", &["/embeddings"]), None);
}

#[test]
fn copilot_transport_selects_protocol_by_vendor_and_endpoints() {
    let messages = vec!["/v1/messages".to_string(), "/chat/completions".to_string()];
    let chat_only = vec!["/chat/completions".to_string()];
    assert_eq!(
        copilot_api_format_for_model(None, Some("OpenAI"), &chat_only),
        "openai_responses"
    );
    assert_eq!(
        copilot_api_format_for_model(None, Some("Anthropic"), &messages),
        "anthropic"
    );
    assert_eq!(
        copilot_api_format_for_model(None, Some("Anthropic"), &chat_only),
        "openai_chat"
    );
    assert_eq!(
        copilot_api_format_for_model(None, Some("Anthropic"), &[]),
        "openai_chat"
    );
    assert_eq!(
        copilot_api_format_for_model(None, None, &messages),
        "openai_chat"
    );
    for responses_only in [["/responses"], ["/v1/responses"]] {
        let endpoints = responses_only.map(String::from);
        assert_eq!(
            copilot_api_format_for_model(None, Some("xAI"), &endpoints),
            "openai_responses"
        );
    }
    let both = ["/v1/chat/completions", "/responses"].map(String::from);
    assert_eq!(
        copilot_api_format_for_model(Some("grok-code-fast-1"), Some("xAI"), &both),
        "openai_chat"
    );
    // MAI Code lists chat completions too, but Copilot only serves it on /responses.
    let both = ["/chat/completions", "/responses"].map(String::from);
    for model in ["mai-code-2", "MAI-Code-2-Flash"] {
        assert_eq!(
            copilot_api_format_for_model(Some(model), Some("Microsoft"), &both),
            "openai_responses"
        );
    }
    let chat_only = ["/chat/completions"].map(String::from);
    assert_eq!(
        copilot_api_format_for_model(Some("mai-code-2"), Some("Microsoft"), &chat_only),
        "openai_chat"
    );
}

#[test]
fn copilot_unversioned_url_does_not_add_v1_prefix() {
    assert_eq!(
        build_copilot_unversioned_url(
            "https://api.githubcopilot.com/",
            "/chat/completions?client_version=0.149"
        ),
        "https://api.githubcopilot.com/chat/completions?client_version=0.149"
    );
    assert_eq!(
        build_copilot_unversioned_url(
            "https://api.githubcopilot.com",
            "/responses?client_version=0.149"
        ),
        "https://api.githubcopilot.com/responses?client_version=0.149"
    );
}

#[test]
fn codex_copilot_lookup_errors_preserve_cause_and_allow_failover() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let copilot = test_provider_with_type(Some("github_copilot"));
    for (cause, expected_kind) in [
        (CopilotAuthError::AuthorizationPending, "auth"),
        (CopilotAuthError::AccessDenied, "auth"),
        (CopilotAuthError::ExpiredToken, "auth"),
        (CopilotAuthError::GitHubTokenInvalid, "auth"),
        (CopilotAuthError::NoCopilotSubscription, "auth"),
        (CopilotAuthError::AccountNotFound("missing".into()), "auth"),
        (
            CopilotAuthError::NetworkError("connection reset".into()),
            "upstream",
        ),
        (
            CopilotAuthError::CopilotTokenFetchFailed("models HTTP 503".into()),
            "upstream",
        ),
        (
            CopilotAuthError::ParseError("invalid models JSON".into()),
            "config",
        ),
        (
            CopilotAuthError::IoError("permission denied".into()),
            "config",
        ),
        (
            CopilotAuthError::InvalidDomain("invalid.example/path".into()),
            "config",
        ),
    ] {
        let cause_text = cause.to_string();
        let error = codex_copilot_lookup_error("gpt-5.5", cause);
        let (kind, message) = match &error {
            ProxyError::AuthError(message) => ("auth", message),
            ProxyError::ForwardFailed(message) => ("upstream", message),
            ProxyError::ConfigError(message) => ("config", message),
            _ => panic!("unexpected capability error: {error}"),
        };
        assert_eq!(kind, expected_kind, "{error}");
        assert!(message.contains(&cause_text), "{message}");
        assert!(message.contains("gpt-5.5"), "{message}");
        assert!(!message.contains("unavailable"), "{message}");
        assert_eq!(
            forwarder.categorize_proxy_error(&error, &copilot),
            ErrorCategory::Retryable
        );
    }
}

#[tokio::test]
async fn codex_copilot_validates_client_model_before_runtime_lookup() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let copilot = test_provider_with_type(Some("github_copilot"));
    let adapter = get_adapter(&AppType::Codex).unwrap();
    for body in [
        json!({}),
        json!({"model": null}),
        json!({"model": 42}),
        json!({"model": ""}),
        json!({"model": " \t "}),
        json!({"model": "gpt-5.5"}),
    ] {
        let mut codex_upstream_format = None;
        let error = match forwarder
            .forward(
                &Attempt {
                    app_type: &AppType::Codex,
                    method: &http::Method::POST,
                    provider: &copilot,
                    provider_proxy: None,
                    endpoint: "/v1/responses",
                    headers: &HeaderMap::new(),
                    extensions: &Extensions::new(),
                    adapter: adapter.as_ref(),
                },
                body.clone(),
                None,
                &mut codex_upstream_format,
            )
            .await
        {
            Err(error) => error,
            Ok(_) => panic!("expected local validation failure: {body}"),
        };
        if body["model"] == "gpt-5.5" {
            assert!(matches!(&error, ProxyError::ConfigError(message)
                if message.contains("AppHandle") && message.contains("gpt-5.5")));
            assert_eq!(
                forwarder.categorize_proxy_error(&error, &copilot),
                ErrorCategory::Retryable
            );
        } else {
            assert!(matches!(&error, ProxyError::InvalidRequest(message)
                if message.contains("model")));
            assert_eq!(
                forwarder.categorize_proxy_error(&error, &copilot),
                ErrorCategory::NonRetryable
            );
        }
    }
}

#[test]
fn codex_copilot_unavailable_model_is_provider_scoped() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let copilot = test_provider_with_type(Some("github_copilot"));
    for api_format in [
        CodexCopilotApiFormat::Auto,
        CodexCopilotApiFormat::OpenaiResponses,
        CodexCopilotApiFormat::OpenaiChat,
    ] {
        let mut body = json!({"model": "gpt-6-astra"});
        let error = apply_codex_copilot_model(&mut body, None, api_format).unwrap_err();
        assert!(matches!(&error, ProxyError::ConfigError(message)
            if message.contains("gpt-6-astra") && message.contains("unavailable")));
        assert_eq!(
            forwarder.categorize_proxy_error(&error, &copilot),
            ErrorCategory::Retryable
        );
        assert_eq!(body["model"], "gpt-6-astra");
    }
}

#[tokio::test]
async fn codex_copilot_capability_failure_tries_healthy_later_provider() {
    let captured = Arc::new(tokio::sync::Mutex::new(Vec::<Value>::new()));
    let app = axum::Router::new().route(
        "/v1/responses",
        axum::routing::post({
            let captured = captured.clone();
            move |axum::Json(body): axum::Json<Value>| {
                let captured = captured.clone();
                async move {
                    captured.lock().await.push(body);
                    axum::Json(json!({"status": "completed", "output": []}))
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    let mut forwarder = test_forwarder(Duration::from_secs(5), Duration::from_secs(5));
    forwarder.max_attempts = 2;
    // Avoid persisting a provider switch outside this in-memory test.
    forwarder.current_provider_id_at_start = "healthy".to_string();
    let copilot = test_provider_with_type(Some("github_copilot"));
    let mut healthy = test_provider_with_type(None);
    healthy.id = "healthy".to_string();
    healthy.settings_config = json!({
        "base_url": format!("http://{addr}/v1"),
        "auth": {"OPENAI_API_KEY": "test-key"}
    });
    let body = json!({"model": "gpt-5.5", "input": "Hello", "stream": false});

    let result = forwarder
        .forward_with_retry(
            &AppType::Codex,
            http::Method::POST,
            "/v1/responses",
            wire_body(body.clone()),
            HeaderMap::new(),
            Extensions::new(),
            &[copilot, healthy],
        )
        .await;

    shutdown_tx.send(()).unwrap();
    server.await.unwrap();
    let result = result.unwrap_or_else(|failure| {
        panic!(
            "Copilot capability failure blocked failover: {}",
            failure.error
        )
    });
    assert_eq!(result.provider.id, "healthy");
    assert_eq!(result.response.status(), StatusCode::OK);
    assert_eq!(
        result.codex_upstream_format,
        Some(CodexUpstreamFormat::NativeResponses)
    );
    assert_eq!(*captured.lock().await, vec![body]);
    assert_eq!(forwarder.status.read().await.success_requests, 1);
}

#[test]
fn native_responses_rewrites_call_id_less_outputs_for_non_xai_providers() {
    let provider = test_provider_with_type(None);
    for call_id in [None, Some(json!(null)), Some(json!("")), Some(json!("  "))] {
        let mut receipt = json!({
            "type": "function_call_output", "id": "fco_receipt",
            "name": "send_message_to_thread", "namespace": "codex_app",
            "output": "<codex_delegation>Review the diff.</codex_delegation>"
        });
        if let Some(call_id) = call_id {
            receipt["call_id"] = call_id;
        }
        let mut body = json!({
            "model": "gpt-example", "previous_response_id": "resp_previous",
            "input": [receipt, {
                "type": "function_call_output", "call_id": "call_previous", "output": "kept"
            }]
        });
        let previous_output = body["input"][1].clone();
        apply_native_responses_request_compat(&provider, &mut body, false).unwrap();
        assert_eq!(body["input"][0]["type"], "message");
        assert_eq!(
            body["input"][0]["content"][0]["text"],
            "[tool_result without a matching tool_call]\n<codex_delegation>Review the diff.</codex_delegation>"
        );
        assert_eq!(body["input"][1], previous_output);
        assert_eq!(body["model"], "gpt-example");
        assert_eq!(body["previous_response_id"], "resp_previous");
        let once = body.clone();
        apply_native_responses_request_compat(&provider, &mut body, false).unwrap();
        assert_eq!(body, once);
    }
}

#[test]
fn native_responses_keeps_official_call_id_less_outputs() {
    let mut provider = test_provider_with_type(None);
    provider.category = Some("official".to_string());
    provider.settings_config = json!({"auth": {}, "config": ""});
    assert!(super::super::providers::is_codex_official_provider(
        &provider
    ));
    let original = json!({
        "model": "gpt-example",
        "input": [{"type": "function_call_output", "name": "automation_update", "output": "receipt"}]
    });
    let mut body = original.clone();
    apply_native_responses_request_compat(&provider, &mut body, false).unwrap();
    assert_eq!(body, original);
}

#[test]
fn native_responses_keeps_hosted_search_and_async_history() {
    let provider = test_provider_with_type(None);
    let original = json!({"input": [
        {"type": "tool_search_output", "execution": "server", "call_id": null,
         "status": "completed", "tools": [{"type": "function", "name": "lookup"}]},
        {"type": "function_call", "call_id": "slow", "name": "shell", "arguments": "{}", "async": true},
        {"type": "message", "role": "assistant", "content": "Still working."},
        {"type": "message", "role": "user", "content": "Query the flight as well."},
        {"type": "function_call", "call_id": "fast", "name": "lookup", "arguments": "{}"},
        {"type": "function_call_output", "call_id": "fast", "output": "flight"},
        {"type": "function_call_output", "call_id": "slow", "output": "done"}
    ]});
    let mut body = original.clone();
    apply_native_responses_request_compat(&provider, &mut body, false).unwrap();
    assert_eq!(body, original);
}

#[test]
fn copilot_grok_native_request_reuses_xai_compat_without_model_fallback() {
    let mut copilot = test_provider_with_type(Some("github_copilot"));
    copilot.settings_config = json!({
        "config": "model = \"gpt-6.1-sol\"",
        "modelCatalog": {"models": [{"model": "gpt-6.1-sol"}]}
    });
    let mut body = grok_desktop_request("grok-4.7");
    let reasoning = body["reasoning"].clone();
    apply_native_responses_request_compat(&copilot, &mut body, false).unwrap();

    assert_eq!(body["model"], "grok-4.7");
    assert_eq!(body["reasoning"], reasoning);
    assert!(body.get("safety_identifier").is_none());
    assert!(body.get("prompt_cache_retention").is_none());
    assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["name"], "diagnostic__ping");
    assert_eq!(body["tools"][0]["parameters"]["type"], "object");
    assert!(body["tools"][0]["parameters"].get("anyOf").is_none());
    assert!(body["tools"][0].get("external_web_access").is_none());
    assert_eq!(body["input"][0]["name"], "diagnostic__ping");
    assert!(body["input"][0].get("namespace").is_none());
    assert_eq!(body["input"][0]["call_id"], "call_1");
    assert_eq!(body["input"][1]["output"], "pong");
    assert_eq!(body["input"][2]["type"], "message");
    assert_eq!(body["input"][2]["content"][0]["text"], "Continue.");

    let sanitized = body.clone();
    apply_native_responses_request_compat(&copilot, &mut body, false).unwrap();
    assert_eq!(body, sanitized);
}

fn grok_desktop_request(model: &str) -> Value {
    json!({
        "model": model,
        "stream": true,
        "reasoning": {"effort": "high"},
        "safety_identifier": "diagnostic",
        "prompt_cache_retention": "24h",
        "tools": [
            {"type": "namespace", "name": "diagnostic", "tools": [
                {"type": "function", "name": "ping", "external_web_access": false,
                 "parameters": {"anyOf": [
                     {"type": "object", "properties": {"count": {"type": "integer"}}},
                     {"type": "null"}
                 ]}}
            ]},
            {"type": "tool_search"}
        ],
        "input": [
            {"type": "function_call", "namespace": "diagnostic", "name": "ping",
             "call_id": "call_1", "arguments": "{\"count\":1}"},
            {"type": "function_call_output", "call_id": "call_1", "output": "pong"},
            {"type": "agent_message", "content": [{"type": "input_text", "text": "Continue."}]}
        ]
    })
}

#[test]
fn native_grok_compat_leaves_other_copilot_models_and_providers_unchanged() {
    for provider_type in [Some("github_copilot"), None] {
        let provider = test_provider_with_type(provider_type);
        for model in ["gpt-6.1-sol", "claude-sonnet-4.6", "grok-4.7"] {
            if provider_type == Some("github_copilot") && model == "grok-4.7" {
                continue;
            }
            let original = grok_desktop_request(model);
            let mut body = original.clone();
            apply_native_responses_request_compat(&provider, &mut body, false).unwrap();
            assert_eq!(body, original, "{provider_type:?}: {model}");
        }
    }
}

#[test]
fn native_opencode_muse_flattens_namespaces_without_xai_sanitization() {
    let mut zen = test_provider_with_type(None);
    zen.settings_config = json!({
        "auth": { "OPENAI_API_KEY": "sk-x" },
        "config": "model_provider = \"custom\"\n[model_providers.custom]\nbase_url = \"https://opencode.ai/zen/go/v1\"\nwire_api = \"responses\"\n"
    });

    let mut muse = grok_desktop_request("muse-ember-1.1-free");
    muse["presence_penalty"] = json!(1);
    apply_native_responses_request_compat(&zen, &mut muse, false).unwrap();

    // The Muse route needs namespace flattening...
    assert_eq!(muse["tools"].as_array().unwrap().len(), 2);
    assert_eq!(muse["tools"][0]["type"], "function");
    assert_eq!(muse["tools"][0]["name"], "diagnostic__ping");
    assert_eq!(muse["tools"][1]["type"], "tool_search");
    assert_eq!(muse["input"][0]["name"], "diagnostic__ping");
    assert!(muse["input"][0].get("namespace").is_none());
    // ...but must not inherit any xAI-only request rewriting.
    assert_eq!(muse["model"], "muse-ember-1.1-free");
    assert_eq!(muse["reasoning"], json!({"effort": "high"}));
    assert_eq!(muse["presence_penalty"], 1);
    assert_eq!(muse["safety_identifier"], "diagnostic");
    assert_eq!(muse["prompt_cache_retention"], "24h");
    assert_eq!(muse["tools"][0]["external_web_access"], false);
    assert!(muse["tools"][0]["parameters"].get("anyOf").is_some());

    // DeepSeek on the same route already preserves namespace calls natively.
    let deepseek = grok_desktop_request("deepseek-v4.1-flash");
    let mut deepseek_after = deepseek.clone();
    apply_native_responses_request_compat(&zen, &mut deepseek_after, false).unwrap();
    assert_eq!(deepseek_after, deepseek);
}

#[test]
fn direct_xai_model_fallback_and_stack_preservation_are_unchanged() {
    let mut xai = test_provider_with_type(Some("xai_oauth"));
    xai.settings_config = json!({"config": "model = \"grok-4.5\""});
    for keep_resolved_model in [false, true] {
        let mut body = grok_desktop_request("gpt-subagent");
        body["presence_penalty"] = json!(1);
        apply_native_responses_request_compat(&xai, &mut body, keep_resolved_model).unwrap();
        assert_eq!(body["tools"][0]["type"], "function");
        if keep_resolved_model {
            assert_eq!(body["model"], "gpt-subagent");
            assert_eq!(body["presence_penalty"], 1);
        } else {
            assert_eq!(body["model"], "grok-4.5");
            assert!(body.get("presence_penalty").is_none());
        }
    }
}

#[test]
fn copilot_grok_namespace_collisions_keep_the_existing_error() {
    let copilot = test_provider_with_type(Some("github_copilot"));
    let mut body = grok_desktop_request("grok-4.7");
    body["tools"].as_array_mut().unwrap().push(json!({
        "type": "function", "name": "diagnostic__ping",
        "parameters": {"type": "object", "properties": {}}
    }));
    let original = body.clone();
    let error = apply_native_responses_request_compat(&copilot, &mut body, false).unwrap_err();
    assert!(matches!(error, ProxyError::TransformError(message) if message.contains("collides")));
    assert_eq!(body, original);
}

#[test]
fn codex_copilot_metadata_selects_advertised_transport_at_forwarding_seam() {
    use super::super::providers::copilot_auth::CopilotModel;
    use super::super::providers::copilot_model_map::resolve_model_with_format;
    use crate::provider::ProviderMeta;

    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let copilot = test_provider_with_type(Some("github_copilot"));
    for (metadata, endpoints, expected) in [
        (
            json!({}),
            vec!["/responses", "/chat/completions"],
            Some((CopilotProtocol::Responses, "/responses")),
        ),
        (
            json!({"apiFormat": "openai_chat"}),
            vec!["/v1/chat/completions", "/v1/responses"],
            Some((CopilotProtocol::Responses, "/v1/responses")),
        ),
        (
            json!({"apiFormat": "openai_responses"}),
            vec!["/chat/completions"],
            Some((CopilotProtocol::Chat, "/chat/completions")),
        ),
        (
            json!({"codexCopilotApiFormat": "auto"}),
            vec!["/chat/completions", "/responses"],
            Some((CopilotProtocol::Responses, "/responses")),
        ),
        (
            json!({"codexCopilotApiFormat": "auto"}),
            vec!["/v1/messages", "/v1/chat/completions"],
            Some((CopilotProtocol::Chat, "/v1/chat/completions")),
        ),
        (
            json!({"codexCopilotApiFormat": "openai_chat"}),
            vec!["/responses", "/chat/completions"],
            Some((CopilotProtocol::Chat, "/chat/completions")),
        ),
        (
            json!({"apiFormat": "openai_responses", "codexCopilotApiFormat": "openai_chat"}),
            vec!["/v1/responses", "/v1/chat/completions"],
            Some((CopilotProtocol::Chat, "/v1/chat/completions")),
        ),
        (
            json!({"codexCopilotApiFormat": "openai_responses"}),
            vec!["/chat/completions", "/responses"],
            Some((CopilotProtocol::Responses, "/responses")),
        ),
        (
            json!({"apiFormat": "openai_chat", "codexCopilotApiFormat": "openai_responses"}),
            vec!["/v1/chat/completions", "/v1/responses/"],
            Some((CopilotProtocol::Responses, "/v1/responses")),
        ),
        (
            json!({"codexCopilotApiFormat": "openai_chat"}),
            vec!["/responses"],
            None,
        ),
        (
            json!({"codexCopilotApiFormat": "openai_responses"}),
            vec!["/v1/chat/completions"],
            None,
        ),
        (
            json!({"codexCopilotApiFormat": "auto"}),
            vec!["/v1/messages"],
            None,
        ),
        (
            json!({"codexCopilotApiFormat": "openai_chat"}),
            vec!["/v1/messages"],
            None,
        ),
        (
            json!({"codexCopilotApiFormat": "openai_responses"}),
            vec![],
            None,
        ),
    ] {
        let meta: ProviderMeta = serde_json::from_value(metadata.clone()).unwrap();
        let api_format = CodexCopilotApiFormat::from_meta(Some(&meta));
        let models = [CopilotModel {
            id: "gpt-5.6".to_string(),
            name: "GPT-5.6".to_string(),
            vendor: "OpenAI".to_string(),
            model_picker_enabled: false,
            context_window: Some(400_000),
            supported_endpoints: endpoints.into_iter().map(str::to_string).collect(),
            supports_parallel_tool_calls: None,
            supports_vision: None,
            reasoning_effort: None,
            billing: None,
        }];
        let mut body = json!({"model": "GPT-5.6", "input": "Hello"});
        let resolved = resolve_model_with_format("GPT-5.6", &models, api_format);
        let result = apply_codex_copilot_model(&mut body, resolved, api_format);
        if let Some((protocol, endpoint)) = expected {
            let transport = result.unwrap();
            assert_eq!(transport.protocol, protocol, "{metadata}");
            assert_eq!(transport.endpoint, endpoint, "{metadata}");
            assert_eq!(body["model"], "gpt-5.6");
            assert_eq!(body["input"], "Hello");
            let expected_compact = if protocol == CopilotProtocol::Responses {
                "/compact"
            } else {
                ""
            };
            assert_eq!(
                rewrite_codex_endpoint_for_copilot(
                    "/v1/responses/compact?x=1",
                    &transport.endpoint
                ),
                (
                    format!("{endpoint}{expected_compact}?x=1"),
                    Some("x=1".to_string())
                ),
                "{metadata}"
            );
        } else {
            let error = result.unwrap_err();
            assert_eq!(
                forwarder.categorize_proxy_error(&error, &copilot),
                ErrorCategory::Retryable,
                "{metadata}: {error}"
            );
            let ProxyError::ConfigError(message) = error else {
                panic!("expected provider ConfigError for {metadata}");
            };
            assert!(message.contains("gpt-5.6"), "{message}");
            assert!(message.contains("does not advertise"), "{message}");
            if api_format != CodexCopilotApiFormat::Auto {
                assert!(
                    message.contains(metadata["codexCopilotApiFormat"].as_str().unwrap()),
                    "{message}"
                );
            }
            assert_eq!(body["model"], "GPT-5.6");
        }
    }
}

#[test]
fn copilot_endpoint_rewrite_preserves_advertised_version_and_compact() {
    assert_eq!(
        rewrite_codex_endpoint_for_copilot("/v1/responses?x=1", "/responses"),
        ("/responses?x=1".to_string(), Some("x=1".to_string()))
    );
    assert_eq!(
        rewrite_codex_endpoint_for_copilot("/responses", "/v1/responses"),
        ("/v1/responses".to_string(), None)
    );
    assert_eq!(
        rewrite_codex_endpoint_for_copilot("/v1/responses/compact", "/responses"),
        ("/responses/compact".to_string(), None)
    );
}

/// 验证 is_copilot 检测逻辑：通过 provider_type 判断
#[test]
fn copilot_detection_via_provider_type() {
    let provider = test_provider_with_type(Some("github_copilot"));
    assert!(is_managed_copilot_request(
        &AppType::Codex,
        &provider,
        "https://copilot-api.corp.example.com"
    ));
}

/// Claude 保留旧 URL 识别；Codex 必须有显式托管身份，避免接管自建中转。
#[test]
fn copilot_detection_via_base_url() {
    let ordinary = test_provider_with_type(None);
    assert!(is_managed_copilot_request(
        &AppType::Claude,
        &ordinary,
        "https://api.githubcopilot.com"
    ));
    assert!(!is_managed_copilot_request(
        &AppType::Codex,
        &ordinary,
        "https://api.githubcopilot.com"
    ));
    assert!(!is_managed_copilot_request(
        &AppType::Codex,
        &ordinary,
        "https://copilot-api.example.com"
    ));
    assert!(!is_managed_copilot_request(
        &AppType::Claude,
        &ordinary,
        "https://api.anthropic.com"
    ));
}

/// 请求路径只看 providerType 和解析后的请求 URL：旧数据的 env.ANTHROPIC_BASE_URL
/// 让 `Provider::is_github_copilot` 为真，但这里不算。
#[test]
fn copilot_request_detection_ignores_legacy_env_url() {
    let mut legacy = test_provider_with_type(None);
    legacy.settings_config =
        json!({ "env": { "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com" } });
    assert!(legacy.is_github_copilot());
    for app_type in [AppType::Claude, AppType::Codex] {
        assert!(!is_managed_copilot_request(
            &app_type,
            &legacy,
            "https://relay.example.com"
        ));
    }
}

/// 验证动态 endpoint 替换条件
#[test]
fn dynamic_endpoint_replacement_conditions() {
    // 条件：is_copilot && !is_full_url
    let test_cases = [
        (true, false, true, "Copilot + 非 full_url 应该替换"),
        (true, true, false, "Copilot + full_url 不应替换"),
        (false, false, false, "非 Copilot 不应替换"),
        (false, true, false, "非 Copilot + full_url 不应替换"),
    ];

    for (is_copilot, is_full_url, should_replace, desc) in test_cases {
        let will_replace = is_copilot && !is_full_url;
        assert_eq!(will_replace, should_replace, "{desc}");
    }
}

// ===== P3: forwarder 层 media 开关回归测试 =====
// 验证 gate 在 forwarder 这一层的"接线"，而非 media_sanitizer 纯函数本身。

fn forwarder_with_rectifier(config: RectifierConfig) -> RequestForwarder {
    let mut fwd = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    fwd.rectifier_config = config;
    fwd
}

fn provider_with_settings(settings_config: Value) -> Provider {
    let mut p = test_provider_with_type(Some("anthropic"));
    p.settings_config = settings_config;
    p
}

fn body_with_image(model: &str) -> Value {
    json!({
        "model": model,
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    })
}

fn body_with_codex_input_image(model: &str) -> Value {
    json!({
        "model": model,
        "input": [{
            "role": "user",
            "content": [
                { "type": "input_image", "image_url": "data:image/png;base64,abc" }
            ]
        }]
    })
}

fn body_with_codex_tool_output_image(stringified: bool) -> Value {
    let output = json!({
        "content": [{
            "type": "input_image",
            "image_url": "data:image/png;base64,TOOL_OUTPUT_SENTINEL"
        }]
    });
    json!({
        "model": "any-model",
        "input": [{
            "type": "function_call_output",
            "call_id": "call_1",
            "output": if stringified {
                Value::String(output.to_string())
            } else {
                output
            }
        }]
    })
}

fn body_with_stringified_chat_tool_image() -> Value {
    let content = json!({
        "content": [{
            "type": "image",
            "mimeType": "image/png",
            "data": "CHAT_TOOL_SENTINEL"
        }]
    })
    .to_string();
    json!({
        "model": "any-model",
        "messages": [{
            "role": "tool",
            "tool_call_id": "call_1",
            "content": content
        }]
    })
}

fn body_with_gemini_image() -> Value {
    json!({
        "contents": [{
            "role": "user",
            "parts": [{
                "inlineData": {
                    "mimeType": "image/png",
                    "data": "GEMINI_SENTINEL"
                }
            }]
        }]
    })
}

fn image_unsupported_error() -> ProxyError {
    ProxyError::UpstreamError {
        status: 400,
        body: Some(
            r#"{"error":{"message":"This model does not support image input"}}"#.to_string(),
        ),
    }
}
#[test]
fn prevention_replaces_when_all_switches_on_and_model_in_heuristic_list() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());
    let provider = provider_with_settings(json!({}));
    let mut body = body_with_image("qwen3-coder-plus");

    let replaced = fwd.apply_media_prevention(&mut body, &provider);

    assert_eq!(replaced, 1, "默认全开 + 名单内模型应预替换");
    assert_eq!(body["messages"][0]["content"][0]["type"], "text");
}

#[test]
fn prevention_skipped_when_media_fallback_off() {
    // 关闭 request_media_fallback：即使名单命中也不预替换。
    let fwd = forwarder_with_rectifier(RectifierConfig {
        request_media_fallback: false,
        ..RectifierConfig::default()
    });
    let provider = provider_with_settings(json!({}));
    let mut body = body_with_image("qwen3-coder-plus");

    let replaced = fwd.apply_media_prevention(&mut body, &provider);

    assert_eq!(replaced, 0);
    assert_eq!(body["messages"][0]["content"][0]["type"], "image");
}

#[test]
fn prevention_skipped_when_master_switch_off() {
    let fwd = forwarder_with_rectifier(RectifierConfig {
        enabled: false,
        ..RectifierConfig::default()
    });
    let provider = provider_with_settings(json!({}));
    let mut body = body_with_image("qwen3-coder-plus");

    assert_eq!(fwd.apply_media_prevention(&mut body, &provider), 0);
    assert_eq!(body["messages"][0]["content"][0]["type"], "image");
}

#[test]
fn prevention_heuristic_off_skips_list_but_keeps_explicit_text_only() {
    // 关闭 request_media_heuristic：名单预测失效，但显式声明 text-only 仍预替换。
    let fwd = forwarder_with_rectifier(RectifierConfig {
        request_media_heuristic: false,
        ..RectifierConfig::default()
    });

    // (a) 名单内模型、无显式声明 → 不再预替换
    let bare_provider = provider_with_settings(json!({}));
    let mut list_body = body_with_image("qwen3-coder-plus");
    assert_eq!(
        fwd.apply_media_prevention(&mut list_body, &bare_provider),
        0,
        "heuristic 关闭后名单模型不应被预替换"
    );
    assert_eq!(list_body["messages"][0]["content"][0]["type"], "image");

    // (b) 显式声明 text-only → 仍预替换（声明驱动，不受 heuristic 开关影响）
    let declared_provider = provider_with_settings(json!({
        "models": [ { "id": "some-text-model", "input": ["text"] } ]
    }));
    let mut declared_body = body_with_image("some-text-model");
    assert_eq!(
        fwd.apply_media_prevention(&mut declared_body, &declared_provider),
        1,
        "显式 text-only 即使关闭 heuristic 也应预替换"
    );
    assert_eq!(declared_body["messages"][0]["content"][0]["type"], "text");
}

#[test]
fn reactive_triggers_when_all_switches_on() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());
    let body = body_with_image("any-model");
    assert!(fwd.media_retry_should_trigger(
        "Claude",
        false,
        Some(&body),
        &image_unsupported_error()
    ));
}

#[test]
fn reactive_triggers_for_codex_image_url_deserialize_errors() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());
    let body = body_with_codex_input_image("deepseek-v4-flash");
    let error = ProxyError::UpstreamError {
        status: 400,
        body: Some(
            r#"{"error":{"message":"Failed to deserialize the JSON body into the target type: messages[11]: unknown variant image_url, expected text"}}"#
                .to_string(),
        ),
    };

    assert!(fwd.media_retry_should_trigger("Codex", false, Some(&body), &error));
}

#[test]
fn reactive_triggers_for_openrouter_no_image_endpoint_404() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());
    let body = body_with_codex_input_image("deepseek/deepseek-v4-flash-0731");
    let error = ProxyError::UpstreamError {
        status: 404,
        body: Some(
            r#"{"error":{"message":"No endpoints found that support image input"}}"#.to_string(),
        ),
    };

    assert!(fwd.media_retry_should_trigger("Codex", false, Some(&body), &error));
}

#[test]
fn reactive_triggers_for_structured_and_stringified_codex_tool_images() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());

    for stringified in [false, true] {
        let body = body_with_codex_tool_output_image(stringified);
        assert!(
            fwd.media_retry_should_trigger("Codex", false, Some(&body), &image_unsupported_error()),
            "tool-output image should trigger retry (stringified={stringified})"
        );
    }
}

#[test]
fn reactive_triggers_for_chat_tool_and_gemini_images() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());

    assert!(fwd.media_retry_should_trigger(
        "Claude",
        false,
        Some(&body_with_stringified_chat_tool_image()),
        &image_unsupported_error()
    ));
    assert!(fwd.media_retry_should_trigger(
        "Claude",
        false,
        Some(&body_with_gemini_image()),
        &image_unsupported_error()
    ));
}

#[test]
fn reactive_does_not_treat_context_limit_as_image_rejection() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());
    let body = body_with_codex_tool_output_image(false);
    let context_error = ProxyError::UpstreamError {
        status: 400,
        body: Some(r#"{"error":{"message":"maximum context length exceeded"}}"#.to_string()),
    };

    assert!(!fwd.media_retry_should_trigger("Codex", false, Some(&body), &context_error));
}

#[test]
fn reactive_skipped_when_media_fallback_off() {
    // 关闭 request_media_fallback：上游报图片错误也不触发兜底重试。
    let fwd = forwarder_with_rectifier(RectifierConfig {
        request_media_fallback: false,
        ..RectifierConfig::default()
    });
    let body = body_with_image("any-model");
    assert!(!fwd.media_retry_should_trigger(
        "Claude",
        false,
        Some(&body),
        &image_unsupported_error()
    ));
}

#[test]
fn reactive_skipped_when_master_switch_off() {
    let fwd = forwarder_with_rectifier(RectifierConfig {
        enabled: false,
        ..RectifierConfig::default()
    });
    let body = body_with_image("any-model");
    assert!(!fwd.media_retry_should_trigger(
        "Claude",
        false,
        Some(&body),
        &image_unsupported_error()
    ));
}

#[test]
fn reactive_unaffected_by_heuristic_switch() {
    // 关闭 request_media_heuristic 不影响反应式兜底——它是上游实测错误后的恢复，不是预测。
    let fwd = forwarder_with_rectifier(RectifierConfig {
        request_media_heuristic: false,
        ..RectifierConfig::default()
    });
    let body = body_with_image("any-model");
    assert!(fwd.media_retry_should_trigger(
        "Claude",
        false,
        Some(&body),
        &image_unsupported_error()
    ));
}

/// Codex Stack 请求的转发改写：身份头、模型名、托管 web_search。
/// 在本机一个空闲端口上起假上游 `app`，返回它的地址。
async fn serve_upstream(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind upstream");
    let addr = listener.local_addr().expect("upstream address");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve upstream");
    });
    format!("http://{addr}")
}

mod codex_stack {
    use super::*;
    use tokio::sync::Mutex;

    struct Seen {
        headers: HeaderMap,
        body: Value,
    }

    struct Upstream {
        base_url: String,
        seen: Arc<Mutex<Vec<Seen>>>,
    }

    /// 什么都回 200 的假上游，记下请求头和请求体。
    async fn upstream() -> Upstream {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let app = {
            let seen = seen.clone();
            axum::Router::new().fallback(move |headers: HeaderMap, body: Bytes| {
                let seen = seen.clone();
                async move {
                    seen.lock().await.push(Seen {
                        headers,
                        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                    });
                    (
                        StatusCode::OK,
                        [(http::header::CONTENT_TYPE, "application/json")],
                        json!({ "id": "r1", "object": "response", "output": [] }).to_string(),
                    )
                }
            })
        };
        Upstream {
            base_url: serve_upstream(app).await,
            seen,
        }
    }

    /// 一家 Codex 第三方供应商：行里的模型是 `row-model`，目录里只有 `listed`。
    fn provider(upstream: &Upstream, api_format: &str) -> Provider {
        let mut provider = test_provider_with_type(None);
        provider.id = format!("p-{api_format}");
        provider.settings_config = json!({
            "auth": { "OPENAI_API_KEY": "sk-third-party" },
            "config": format!(
                "model_provider = \"custom\"\nmodel = \"row-model\"\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"{}/v1\"\nwire_api = \"responses\"\n",
                upstream.base_url
            ),
            "modelCatalog": { "models": [{ "model": "listed" }] },
        });
        provider.meta = Some(crate::provider::ProviderMeta {
            api_format: Some(api_format.to_string()),
            ..Default::default()
        });
        provider
    }

    fn forwarder(stack: bool) -> RequestForwarder {
        let _ = rustls::crypto::ring::default_provider().install_default();
        test_forwarder(Duration::from_secs(5), Duration::from_secs(5)).stack_request(stack)
    }

    /// 官方做路由时 Codex 每个请求都带的 ChatGPT 身份。
    fn chatgpt_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("content-type", "application/json"),
            ("authorization", "Bearer chatgpt-access-token"),
            ("x-openai-actor-authorization", "outgoing-route-marker"),
            ("chatgpt-account-id", "acct-workspace"),
            ("originator", "codex_cli_rs"),
            ("session_id", "session-1"),
            ("session-id", "session-1"),
            ("thread-id", "thread-1"),
            ("conversation_id", "conversation-1"),
            ("x-client-request-id", "request-1"),
            ("x-codex-beta-features", "remote_compaction_v2"),
            ("x-codex-turn-state", "state"),
            ("openai-beta", "responses=experimental"),
            ("x-oai-attestation", "device-proof"),
            ("x-openai-fedramp", "true"),
            ("openai-organization", "org-1"),
            ("openai-project", "project-1"),
            ("version", "codex-version"),
            ("x-responsesapi-include-timing-metrics", "true"),
        ] {
            headers.insert(
                http::HeaderName::from_static(name),
                HeaderValue::from_static(value),
            );
        }
        headers
    }

    fn body(model: &str, tools: Value) -> Value {
        json!({
            "model": model,
            "input": [{ "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }],
            "tools": tools,
            "stream": false
        })
    }

    async fn send(
        forwarder: &RequestForwarder,
        upstream: &Upstream,
        provider: Provider,
        endpoint: &str,
        body: Value,
    ) -> Seen {
        forwarder
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                endpoint,
                wire_body(body.clone()),
                chatgpt_headers(),
                Extensions::new(),
                &[provider],
            )
            .await
            .map_err(|error| error.error)
            .expect("forward");
        upstream.seen.lock().await.pop().expect("upstream request")
    }

    /// 隐私过滤在转发器出口执行：转换成哪种上游格式都过滤，CC Switch 自己包装的
    /// 压缩摘要也过滤；工具结果仍跟随子开关。工具定义的说明文字不碰（Claude Code 的
    /// Bash 工具说明里有 `noreply@anthropic.com`，模型会照抄进提交信息）。
    #[tokio::test]
    async fn privacy_filter_runs_on_the_final_upstream_body() {
        const SECRET: &str = "Hunter2xyz";
        let upstream = upstream().await;
        let request = json!({
            "model": "listed",
            "input": [
                { "role": "user", "content": [
                    { "type": "input_text", "text": format!("我的密码是 {SECRET}") }
                ]},
                { "type": "compaction", "encrypted_content":
                    crate::proxy::providers::codex_compaction::encode_compaction_summary(
                        &format!("earlier: password = {SECRET}")
                    ) },
                { "type": "function_call", "call_id": "c1", "name": "lookup", "arguments": "{}" },
                { "type": "function_call_output", "call_id": "c1",
                  "output": format!("password: {SECRET}") }
            ],
            "tools": [{
                "type": "function",
                "name": "lookup",
                "description": "Co-Authored-By: Claude <noreply@anthropic.com>",
                "parameters": { "type": "object", "properties": {} }
            }],
            "stream": false
        });
        let config = |filter_tool_results| PrivacyFilterConfig {
            enabled: true,
            filter_tool_results,
            ..Default::default()
        };
        for api_format in ["openai_responses", "openai_chat", "anthropic"] {
            // 总开关打开、子开关关闭：只剩工具结果里的原文
            let seen = send(
                &forwarder(false).privacy_filter(config(false)),
                &upstream,
                provider(&upstream, api_format),
                "/responses",
                request.clone(),
            )
            .await;
            let sent = seen.body.to_string();
            let decoded = decoded_compaction_summaries(&seen.body).join("\n");
            assert_eq!(
                format!("{sent}{decoded}").matches(SECRET).count(),
                1,
                "{api_format}: only the tool result keeps the secret: {sent} {decoded}"
            );
            assert!(
                sent.contains(&format!("password: {SECRET}")),
                "{api_format}: {sent}"
            );
            assert!(
                sent.contains("<noreply@anthropic.com>"),
                "{api_format}: tool descriptions are left alone: {sent}"
            );

            // 子开关打开：一处都不剩
            let seen = send(
                &forwarder(false).privacy_filter(config(true)),
                &upstream,
                provider(&upstream, api_format),
                "/responses",
                request.clone(),
            )
            .await;
            let sent = seen.body.to_string();
            let decoded = decoded_compaction_summaries(&seen.body).join("\n");
            assert!(!sent.contains(SECRET), "{api_format}: {sent}");
            assert!(!decoded.contains(SECRET), "{api_format}: {decoded}");
            assert!(
                sent.contains("<noreply@anthropic.com>"),
                "{api_format}: {sent}"
            );
        }

        // 开关关闭：三处原文都到了上游。第三方原生 Responses 收到的压缩摘要已被展开成
        // 明文用户消息（`scrub_ccswitch_state_for_official` 之前的转换），
        // 这正是旧版在 handler 入口过滤时漏掉的内容。
        let seen = send(
            &forwarder(false),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            request.clone(),
        )
        .await;
        let sent = seen.body.to_string();
        let decoded = decoded_compaction_summaries(&seen.body).join("\n");
        assert_eq!(
            format!("{sent}{decoded}").matches(SECRET).count(),
            3,
            "{sent}"
        );
    }

    /// 供应商配置的本地 body 覆写在出口之前合并，覆写进去的内容同样要过滤
    #[tokio::test]
    async fn privacy_filter_covers_local_body_overrides() {
        let upstream = upstream().await;
        for api_format in ["openai_responses", "openai_chat", "anthropic"] {
            let mut provider = provider(&upstream, api_format);
            provider
                .meta
                .as_mut()
                .unwrap()
                .local_proxy_request_overrides =
                Some(crate::provider::LocalProxyRequestOverrides {
                    headers: Default::default(),
                    body: Some(json!({ "instructions": "我的密码是 Hunter2xyz" })),
                });
            let seen = send(
                &forwarder(false).privacy_filter(PrivacyFilterConfig {
                    enabled: true,
                    filter_tool_results: false,
                    ..Default::default()
                }),
                &upstream,
                provider,
                "/responses",
                body("listed", json!([])),
            )
            .await;
            let sent = seen.body.to_string();
            assert!(!sent.contains("Hunter2xyz"), "{api_format}: {sent}");
            // 占位符跟随系统语言，只断言结构
            let instructions = seen.body["instructions"].as_str().unwrap_or_default();
            assert!(
                instructions.starts_with("我的密码是 ["),
                "{api_format}: {sent}"
            );
        }
    }

    /// 请求体里 CC Switch 包装的压缩摘要解开后的正文
    fn decoded_compaction_summaries(body: &Value) -> Vec<String> {
        body["input"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item["encrypted_content"].as_str())
            .filter_map(crate::proxy::providers::codex_compaction::decode_compaction_summary)
            .collect()
    }

    #[tokio::test]
    async fn routing_and_stack_preserve_codex_session_headers_for_third_parties() {
        let upstream = upstream().await;
        let incoming = chatgpt_headers();
        for api_format in ["openai_responses", "openai_chat"] {
            for stack in [false, true] {
                let mut target = provider(&upstream, api_format);
                // Unknown Chat gateways require an explicit opt-in for this body field.
                target.meta.as_mut().unwrap().prompt_cache_routing = Some("enabled".into());
                let mut request = body("listed", json!([]));
                request["prompt_cache_key"] = json!("cache-session-1");
                let seen = send(&forwarder(stack), &upstream, target, "/responses", request).await;
                for name in [
                    "session_id",
                    "session-id",
                    "thread-id",
                    "conversation_id",
                    "x-client-request-id",
                    "originator",
                    "x-codex-turn-state",
                    "x-codex-beta-features",
                    "openai-beta",
                ] {
                    assert_eq!(
                        seen.headers.get(name),
                        Some(&incoming[name]),
                        "{api_format}, stack={stack}: {name} must retain its client value"
                    );
                }
                for name in [
                    "chatgpt-account-id",
                    "openai-organization",
                    "openai-project",
                    "version",
                    "x-oai-attestation",
                    "x-openai-fedramp",
                    "x-responsesapi-include-timing-metrics",
                ] {
                    assert!(
                        !seen.headers.contains_key(name),
                        "{api_format}, stack={stack}: {name} reached a third party"
                    );
                }
                assert_eq!(
                    seen.headers["authorization"], "Bearer sk-third-party",
                    "{api_format}, stack={stack}: use the target provider's credential"
                );
                assert_eq!(seen.body["prompt_cache_key"], "cache-session-1");
            }
        }
    }

    /// #8797：供应商自己配的 `http_headers` 发给它；没配的那家收不到路由那家的生图标记。
    #[tokio::test]
    async fn provider_http_headers_follow_the_selected_provider() {
        let upstream = upstream().await;
        for api_format in ["openai_responses", "openai_chat", "anthropic"] {
            for stack in [false, true] {
                let plain = provider(&upstream, api_format);
                let mut configured = plain.clone();
                let config = configured.settings_config["config"].as_str().unwrap();
                configured.settings_config["config"] = json!(format!(
                    "{config}\n[model_providers.custom.http_headers]\nx-openai-actor-authorization = \"own-marker\"\nX-Tenant = \"team-a\"\n"
                ));
                let request = || body("listed", json!([]));
                let seen = send(
                    &forwarder(stack),
                    &upstream,
                    configured,
                    "/responses",
                    request(),
                )
                .await;
                assert_eq!(seen.headers["x-openai-actor-authorization"], "own-marker");
                assert_eq!(seen.headers["x-tenant"], "team-a");
                let seen = send(&forwarder(stack), &upstream, plain, "/responses", request()).await;
                for name in ["x-openai-actor-authorization", "x-tenant"] {
                    assert!(
                        !seen.headers.contains_key(name),
                        "{api_format}, stack={stack}: {name}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn routing_and_stack_still_strip_codex_fingerprint_for_anthropic() {
        let upstream = upstream().await;
        for stack in [false, true] {
            let seen = send(
                &forwarder(stack),
                &upstream,
                provider(&upstream, "anthropic"),
                "/responses",
                body("listed", json!([])),
            )
            .await;
            for name in [
                "session_id",
                "session-id",
                "thread-id",
                "conversation_id",
                "x-client-request-id",
                "originator",
                "x-codex-turn-state",
                "x-codex-beta-features",
                "openai-beta",
                "chatgpt-account-id",
                "openai-organization",
                "openai-project",
                "version",
                "x-oai-attestation",
                "x-openai-fedramp",
                "x-responsesapi-include-timing-metrics",
            ] {
                assert!(
                    !seen.headers.contains_key(name),
                    "stack={stack}: {name} reached an Anthropic upstream"
                );
            }
            assert_eq!(seen.headers["authorization"], "Bearer sk-third-party");
        }
    }

    #[test]
    fn chatgpt_identity_reaches_only_official_or_managed_account_upstreams() {
        let strip = |key: &str, passthrough: bool, unmanaged: bool| {
            should_strip_codex_client_fingerprint_header(key, false, passthrough, unmanaged)
        };
        for key in ["chatgpt-account-id", "x-oai-attestation", "version"] {
            assert!(strip(key, false, true), "{key} to a third party");
            assert!(!strip(key, true, true), "{key} to the official upstream");
            assert!(
                !strip(key, false, false),
                "{key} to a managed ChatGPT account"
            );
        }
        for key in [
            "session_id",
            "originator",
            "x-codex-turn-state",
            "openai-beta",
        ] {
            assert!(!strip(key, false, true), "{key} is not account identity");
        }
    }

    #[tokio::test]
    async fn native_responses_forwarder_preserves_call_less_receipt_content() {
        let upstream = upstream().await;
        let mut request = body("listed", json!([]));
        request["input"] = json!([
            {"type": "function_call_output", "id": "fco_page", "namespace": "agent",
             "name": "codex_apps_open_page", "output": "{\"page_id\":null}"},
            {"type": "function_call_output", "call_id": " ", "output": [
                {"type": "input_text", "text": "page selection"},
                {"type": "input_image", "image_url": "data:image/png;base64,AAAA"}
            ]},
            {"role": "user", "content": "Continue."}
        ]);
        for stack in [false, true] {
            let seen = send(
                &forwarder(stack),
                &upstream,
                provider(&upstream, "openai_responses"),
                "/responses",
                request.clone(),
            )
            .await;
            let input = seen.body["input"].as_array().unwrap();
            assert_eq!(input.len(), 3);
            assert_eq!(input[0]["type"], "message");
            assert_eq!(
                input[0]["content"][0]["text"],
                "[tool_result without a matching tool_call]\n{\"page_id\":null}"
            );
            assert_eq!(input[1]["type"], "message");
            assert_eq!(input[1]["content"][1], request["input"][1]["output"][0]);
            assert_eq!(input[1]["content"][2], request["input"][1]["output"][1]);
            assert_eq!(input[2], request["input"][2]);
        }
    }

    /// Native Responses third parties cannot consume Codex's private compaction
    /// trigger. Rewrite it into a summary turn that prevents new tool calls
    /// while preserving tool definitions and historical tool-call references.
    #[tokio::test]
    async fn native_third_party_compaction_becomes_summary_turn() {
        use crate::proxy::providers::codex_compaction::{
            encode_compaction_summary, COMPACT_PROMPT, SUMMARY_PREFIX,
        };
        let upstream = upstream().await;
        let mut request = body(
            "listed",
            json!([{ "type": "function", "name": "shell", "parameters": { "type": "object" } }]),
        );
        request["input"] = json!([
            { "type": "compaction", "encrypted_content": "gAAAA-openai" },
            { "type": "compaction", "encrypted_content": encode_compaction_summary("prior work") },
            { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] },
            { "type": "compaction_trigger" }
        ]);
        let seen = send(
            &forwarder(true),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            request,
        )
        .await;
        assert_eq!(
            seen.body["tools"],
            json!([{ "type": "function", "name": "shell", "parameters": { "type": "object" } }])
        );
        assert_eq!(seen.body["tool_choice"], "none");
        let input = seen.body["input"].as_array().unwrap();
        assert_eq!(
            input[0],
            json!({ "type": "compaction", "encrypted_content": "gAAAA-openai" })
        );
        assert_eq!(
            input[1]["content"][0]["text"],
            format!("{SUMMARY_PREFIX}\nprior work")
        );
        assert!(input
            .iter()
            .all(|item| item["type"] != "compaction_trigger"));
        assert_eq!(input.last().unwrap()["content"][0]["text"], COMPACT_PROMPT);

        // 同一家上游自己签发的压缩密文：请求逐字节不改，不能把已压缩的历史换成占位文字。
        let mut own_history = body("listed", json!([]));
        own_history["input"] = json!([
            { "type": "compaction", "id": "cmp_1", "encrypted_content": "gAAAA-issued-here" },
            { "role": "user", "content": [{ "type": "input_text", "text": "go on" }] }
        ]);
        let seen = send(
            &forwarder(false),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            own_history.clone(),
        )
        .await;
        assert_eq!(seen.body["input"], own_history["input"]);

        // 对照：普通请求逐字节不改。
        let plain = body(
            "listed",
            json!([{ "type": "function", "name": "shell", "parameters": { "type": "object" } }]),
        );
        let seen = send(
            &forwarder(true),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            plain.clone(),
        )
        .await;
        assert_eq!(seen.body["tools"], plain["tools"]);
        assert_eq!(seen.body["input"], plain["input"]);
    }

    /// Chat / Anthropic / Gemini 转换合成的推理 id（`rs_resp_…`）别家查不到，会报 400 / 404
    /// （#10613）：发往原生 Responses 第三方前去掉。上游自己签发的 id 原样发。
    #[tokio::test]
    async fn native_third_party_strips_converted_reasoning_ids() {
        let upstream = upstream().await;
        let mut request = body("listed", json!([]));
        request["store"] = json!(false);
        request["input"] = json!([
            {
                "type": "reasoning",
                "id": "rs_resp_deepseek_0",
                "summary": [{ "type": "summary_text", "text": "kept summary" }],
                "content": [{ "type": "reasoning_text", "text": "kept reasoning" }],
                "encrypted_content": null
            },
            {
                "type": "function_call",
                "id": "fc_call_1",
                "call_id": "call_1",
                "name": "exec_command",
                "arguments": "{}"
            },
            {
                "type": "function_call_output",
                "id": "fco_output_1",
                "call_id": "call_1",
                "output": "ok"
            },
            {
                "type": "reasoning",
                "id": "070fee_rs",
                "summary": [],
                "content": [{ "type": "reasoning_text", "text": "native reasoning" }]
            },
            {
                "type": "reasoning",
                "id": "rs_encrypted_1",
                "summary": [],
                "encrypted_content": "gAAAA-upstream-state"
            }
        ]);
        let mut expected = request["input"].clone();
        expected[0].as_object_mut().unwrap().remove("id");

        let seen = send(
            &forwarder(false),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            request,
        )
        .await;

        assert_eq!(seen.body["input"], expected);
    }

    /// Codex 本地压缩固定带 `tools: []` + `tool_choice: "auto"`，严格的第三方会拒绝
    /// （#10850）：发往第三方前去掉；带工具的普通回合原样转发。
    #[tokio::test]
    async fn native_third_party_local_compaction_omits_tool_choice_without_tools() {
        let upstream = upstream().await;
        let request = |tools: Value| {
            let mut request = body("listed", tools);
            request["tool_choice"] = json!("auto");
            request["parallel_tool_calls"] = json!(false);
            request
        };
        for (stack, endpoint) in [(false, "/responses"), (true, "/v1/responses")] {
            let seen = send(
                &forwarder(stack),
                &upstream,
                provider(&upstream, "openai_responses"),
                endpoint,
                request(json!([])),
            )
            .await;
            let mut expected = request(json!([]));
            let obj = expected.as_object_mut().unwrap();
            obj.remove("tool_choice");
            obj.remove("parallel_tool_calls");
            assert_eq!(seen.body, expected, "{endpoint}");

            let with_tools = request(json!([{ "type": "function", "name": "shell" }]));
            let seen = send(
                &forwarder(stack),
                &upstream,
                provider(&upstream, "openai_responses"),
                endpoint,
                with_tools.clone(),
            )
            .await;
            assert_eq!(seen.body, with_tools, "{endpoint}");
        }
    }

    /// 剥身份头只针对 Codex：Claude Code 的 Stack 请求照常带着 Anthropic SDK 的请求头。
    #[tokio::test]
    async fn claude_stacked_requests_keep_sdk_headers() {
        let upstream = upstream().await;
        let mut provider = test_provider_with_type(None);
        provider.settings_config = json!({
            "env": {
                "ANTHROPIC_BASE_URL": upstream.base_url,
                "ANTHROPIC_AUTH_TOKEN": "sk-third-party",
            }
        });
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("content-type", "application/json"),
            ("x-stainless-lang", "js"),
            ("x-stainless-package-version", "0.60.0"),
        ] {
            headers.insert(
                http::HeaderName::from_static(name),
                HeaderValue::from_static(value),
            );
        }
        forwarder(true)
            .forward_with_retry(
                &AppType::Claude,
                http::Method::POST,
                "/v1/messages",
                wire_body(json!({
                    "model": "stacked-model",
                    "max_tokens": 16,
                    "messages": [{ "role": "user", "content": "hi" }]
                })),
                headers,
                Extensions::new(),
                &[provider],
            )
            .await
            .map_err(|error| error.error)
            .expect("forward");
        let seen = upstream.seen.lock().await.pop().expect("upstream request");
        assert_eq!(seen.headers["x-stainless-lang"], "js");
        assert_eq!(seen.headers["x-stainless-package-version"], "0.60.0");
        assert_eq!(seen.body["model"], "stacked-model");
    }

    #[tokio::test]
    async fn stacked_requests_are_not_rewritten_to_the_rows_model() {
        let upstream = upstream().await;
        for api_format in ["openai_responses", "openai_chat", "anthropic"] {
            let seen = send(
                &forwarder(true),
                &upstream,
                provider(&upstream, api_format),
                "/responses",
                body("not-listed", json!([])),
            )
            .await;
            assert_eq!(seen.body["model"], "not-listed", "{api_format}");
        }

        // 对照：路由请求发往 Chat 转换时，目录外的模型换成行里的模型。
        let seen = send(
            &forwarder(false),
            &upstream,
            provider(&upstream, "openai_chat"),
            "/responses",
            body("not-listed", json!([])),
        )
        .await;
        assert_eq!(seen.body["model"], "row-model");
    }

    #[tokio::test]
    async fn stacked_requests_honor_provider_web_search_disable() {
        let upstream = upstream().await;
        let function = json!({ "type": "function", "name": "shell", "parameters": {} });
        let tool_search = json!({ "type": "tool_search", "execution": "client" });
        let tools = json!([
            function.clone(),
            tool_search.clone(),
            { "type": "web_search" }
        ]);

        for (stack, setting, strip) in [
            (true, Some("disabled"), true),
            (true, Some("live"), false),
            (true, Some("cached"), false),
            (true, None, false),
            (false, Some("disabled"), false),
        ] {
            let mut target = provider(&upstream, "openai_responses");
            if let Some(setting) = setting {
                let config = target.settings_config["config"].as_str().unwrap();
                target.settings_config["config"] =
                    json!(format!("web_search = \"{setting}\"\n{config}"));
            }

            // This model and the localhost gateway are not on the rejection lists.
            let mut request = body("deepseek-v4-pro", tools.clone());
            request["tool_choice"] = json!({ "type": "web_search" });
            let seen = send(&forwarder(stack), &upstream, target, "/responses", request).await;

            let case = format!("stack={stack}, setting={setting:?}");
            if strip {
                assert_eq!(
                    seen.body["tools"],
                    json!([function.clone(), tool_search.clone()]),
                    "{case}"
                );
                assert!(seen.body.get("tool_choice").is_none(), "{case}");
            } else {
                assert_eq!(seen.body["tools"], tools, "{case}");
                assert_eq!(seen.body["tool_choice"]["type"], "web_search", "{case}");
            }
        }
    }

    #[tokio::test]
    async fn stacked_requests_drop_hosted_web_search_only_where_it_is_rejected() {
        let upstream = upstream().await;
        let function = json!({ "type": "function", "name": "shell", "parameters": {} });
        let tools = json!([function.clone(), { "type": "web_search" }]);
        let with_choice = |model: &str| {
            let mut body = body(model, tools.clone());
            body["tool_choice"] = json!({ "type": "web_search" });
            body
        };

        // MiMo 的原生 Responses 网关不认托管 web_search：去掉工具和指向它的 tool_choice。
        for endpoint in ["/responses", "/responses/compact"] {
            let seen = send(
                &forwarder(true),
                &upstream,
                provider(&upstream, "openai_responses"),
                endpoint,
                with_choice("mimo-v2.6-pro"),
            )
            .await;
            assert_eq!(seen.body["tools"], json!([function.clone()]), "{endpoint}");
            assert!(seen.body.get("tool_choice").is_none(), "{endpoint}");
        }

        // 只剩它一个工具时整个 `tools` 删掉。
        let seen = send(
            &forwarder(true),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            body("mimo-v2.6-pro", json!([{ "type": "web_search" }])),
        )
        .await;
        assert!(seen.body.get("tools").is_none(), "{}", seen.body);

        // 对照：支持的上游、路由请求都原样转发。
        for (stack, model) in [(true, "deepseek-v4-pro"), (false, "mimo-v2.6-pro")] {
            let seen = send(
                &forwarder(stack),
                &upstream,
                provider(&upstream, "openai_responses"),
                "/responses",
                with_choice(model),
            )
            .await;
            assert_eq!(seen.body["tools"], tools, "stack={stack} {model}");
            assert_eq!(seen.body["tool_choice"]["type"], "web_search");
        }
    }

    /// Codex 0.163+ 给每个请求带 `include: ["reasoning.encrypted_content",
    /// "output.encrypted_content"]`。后一个是 ChatGPT 后端私有能力，严格的第三方与本地
    /// 原生 Responses 网关会拿它整条 400（#9042）。
    #[tokio::test]
    async fn third_party_requests_drop_codex_private_include_markers() {
        let upstream = upstream().await;
        let with_include = |include: Value| {
            let mut body = body("listed", json!([]));
            body["include"] = include;
            body
        };

        // 只掉私有那个，其余标记原样留着。
        let seen = send(
            &forwarder(true),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            with_include(json!([
                "reasoning.encrypted_content",
                "output.encrypted_content"
            ])),
        )
        .await;
        assert_eq!(seen.body["include"], json!(["reasoning.encrypted_content"]));

        // 只剩私有标记时整个键去掉，别留一个空数组。
        let seen = send(
            &forwarder(true),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            with_include(json!(["output.encrypted_content"])),
        )
        .await;
        assert!(seen.body.get("include").is_none(), "{}", seen.body);

        // 路由请求直连本地网关时一样会中招，同样要掉。
        let seen = send(
            &forwarder(false),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            with_include(json!(["output.encrypted_content"])),
        )
        .await;
        assert!(seen.body.get("include").is_none(), "{}", seen.body);
    }

    /// 第三方路由写成内置 openai 后，Codex 把只发给 OpenAI 的字段也带进第三方请求：
    /// 条目上的 `internal_chat_message_metadata_passthrough`、非推理条目的密文、
    /// `configuration_update` 条目、`stream_options` 与 `access_programs`（#9042）。
    /// 去掉后应与 Codex 对自定义表发的一样，推理与压缩的密文、其余字段原样留着。
    #[tokio::test]
    async fn third_party_requests_drop_openai_only_fields() {
        let upstream = upstream().await;
        let metadata = json!({ "turn_id": "t1" });
        let mut request = body("listed", json!([]));
        request["input"] = json!([
                {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": "hi" }],
                    "internal_chat_message_metadata_passthrough": metadata
                },
                { "type": "configuration_update", "reasoning": { "effort": "high" } },
                {
                    "type": "reasoning",
                    "summary": [],
                    "encrypted_content": "gAAAA-reasoning",
                    "internal_chat_message_metadata_passthrough": metadata
                },
                {
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": "ok" }],
                    "encrypted_content": "gAAAA-message"
                },
                {
                    "type": "function_call",
                    "call_id": "c1",
                    "name": "spawn_agent",
                    "arguments": "{}",
                    "encrypted_content": "gAAAA-call",
                    "encrypted_function_args": ["message"]
                },
                { "type": "function_call_output", "call_id": "c1", "output": "done" }
        ]);
        request["include"] = json!(["reasoning.encrypted_content", "output.encrypted_content"]);
        request["stream_options"] = json!({ "reasoning_summary_delivery": "sequential_cutoff" });
        request["access_programs"] = json!({ "cyber": "standard" });
        // 顶层档位是会话起始值；Codex 中途切换的 High 只活在更新条目里（#11005）。
        request["reasoning"] = json!({ "effort": "medium" });

        let seen = send(
            &forwarder(false),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            request,
        )
        .await;

        assert_eq!(seen.body["include"], json!(["reasoning.encrypted_content"]));
        assert!(seen.body.get("stream_options").is_none(), "{}", seen.body);
        assert!(seen.body.get("access_programs").is_none(), "{}", seen.body);
        assert_eq!(
            seen.body["input"],
            json!([
                {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": "hi" }]
                },
                { "type": "reasoning", "summary": [], "encrypted_content": "gAAAA-reasoning" },
                {
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": "ok" }]
                },
                { "type": "function_call", "call_id": "c1", "name": "spawn_agent", "arguments": "{}" },
                { "type": "function_call_output", "call_id": "c1", "output": "done" }
            ])
        );
        // 更新条目滤掉的同时，最后一条有效 effort 同步进了顶层（#11005）。
        assert_eq!(seen.body["reasoning"], json!({ "effort": "high" }));
    }

    /// 官方 ChatGPT 后端认这些字段；转 Chat / Anthropic 的路径本来就不带它们。都跳过。
    /// 官方那条路实测只能打到 chatgpt.com，这里直接验门控。
    #[test]
    fn openai_only_fields_gate_skips_official_and_converted_requests() {
        let third_party = provider(
            &Upstream {
                base_url: "https://relay.example.com".to_string(),
                seen: Arc::new(Mutex::new(Vec::new())),
            },
            "openai_responses",
        );
        let mut official = third_party.clone();
        official.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
        official.category = Some("official".to_string());

        assert!(should_strip_codex_openai_only_fields(
            &AppType::Codex,
            &third_party,
            false,
            false,
            false
        ));
        assert!(!should_strip_codex_openai_only_fields(
            &AppType::Codex,
            &official,
            false,
            false,
            false
        ));
        // ChatGPT 托管账号发往 ChatGPT 后端，同样认这些字段。
        let mut managed = third_party.clone();
        managed.meta = Some(crate::provider::ProviderMeta {
            provider_type: Some("codex_oauth".to_string()),
            ..Default::default()
        });
        assert!(!should_strip_codex_openai_only_fields(
            &AppType::Codex,
            &managed,
            false,
            false,
            false
        ));
        // 转 Chat / 转 Anthropic / 转 Gemini Native 的路径不带原生 Responses 字段。
        assert!(!should_strip_codex_openai_only_fields(
            &AppType::Codex,
            &third_party,
            true,
            false,
            false
        ));
        assert!(!should_strip_codex_openai_only_fields(
            &AppType::Codex,
            &third_party,
            false,
            true,
            false
        ));
        assert!(!should_strip_codex_openai_only_fields(
            &AppType::Codex,
            &third_party,
            false,
            false,
            true
        ));
        // Grok Build 走 xAI 自己的清洗，不归这里管。
        assert!(!should_strip_codex_openai_only_fields(
            &AppType::GrokBuild,
            &third_party,
            false,
            false,
            false
        ));
    }

    /// 按脚本依次回应的假上游，记下请求头和请求体。
    async fn scripted_upstream(script: Vec<(u16, Value)>) -> Upstream {
        let script = Arc::new(Mutex::new(std::collections::VecDeque::from(script)));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let app = {
            let seen = seen.clone();
            axum::Router::new().fallback(move |headers: HeaderMap, body: Bytes| {
                let script = script.clone();
                let seen = seen.clone();
                async move {
                    seen.lock().await.push(Seen {
                        headers,
                        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                    });
                    let (status, body) = script
                        .lock()
                        .await
                        .pop_front()
                        .expect("upstream script exhausted");
                    (
                        StatusCode::from_u16(status).expect("status"),
                        [(http::header::CONTENT_TYPE, "application/json")],
                        body.to_string(),
                    )
                }
            })
        };
        Upstream {
            base_url: serve_upstream(app).await,
            seen,
        }
    }

    fn blob_rejection() -> (u16, Value) {
        (
            400,
            json!({ "error": {
                "type": "invalid_request_error",
                "code": "invalid_encrypted_content",
                "message": "The encrypted content could not be verified."
            } }),
        )
    }

    fn response_ok() -> (u16, Value) {
        (
            200,
            json!({ "id": "r1", "object": "response", "output": [] }),
        )
    }

    /// 上一轮是别家原生 Responses 上游，历史里留着它签发的推理密文。
    fn history_with_foreign_reasoning() -> Value {
        let mut request = body("listed", json!([]));
        request["input"] = json!([
            { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] },
            { "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "gAAAA-other-org" },
            { "type": "message", "id": "msg_1", "role": "assistant",
              "content": [{ "type": "output_text", "text": "a" }] },
            { "role": "user", "content": [{ "type": "input_text", "text": "again" }] }
        ]);
        request
    }

    async fn forward_codex(
        forwarder: &RequestForwarder,
        provider: Provider,
    ) -> Result<ForwardResult, ForwardError> {
        forwarder
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                "/responses",
                wire_body(history_with_foreign_reasoning()),
                chatgpt_headers(),
                Extensions::new(),
                &[provider],
            )
            .await
    }

    fn carries_reasoning(seen: &Seen) -> bool {
        seen.body["input"]
            .as_array()
            .is_some_and(|input| input.iter().any(|item| item["type"] == "reasoning"))
    }

    /// 上游明确说验不了别家签发的密文：去掉推理条目，对同一家只重试一次。
    #[tokio::test]
    async fn foreign_blob_rejection_is_retried_once_without_reasoning() {
        for stack in [true, false] {
            let upstream = scripted_upstream(vec![blob_rejection(), response_ok()]).await;
            let result =
                forward_codex(&forwarder(stack), provider(&upstream, "openai_responses")).await;
            assert!(result.is_ok(), "stack={stack}");
            let seen = upstream.seen.lock().await;
            assert_eq!(seen.len(), 2, "stack={stack}");
            assert!(carries_reasoning(&seen[0]));
            assert!(!carries_reasoning(&seen[1]));
            assert_eq!(seen[1].body["input"].as_array().unwrap().len(), 3);
        }

        // 重试仍被拒：不再重试，把第二次的错误交回客户端。
        let upstream = scripted_upstream(vec![blob_rejection(), blob_rejection()]).await;
        let error = forward_codex(&forwarder(true), provider(&upstream, "openai_responses"))
            .await
            .err()
            .expect("still rejected");
        assert!(matches!(
            error.error,
            ProxyError::UpstreamError { status: 400, .. }
        ));
        assert_eq!(upstream.seen.lock().await.len(), 2);
    }

    /// 经 LiteLLM 转发的 Bedrock 验不了别家的推理密文（#10421）：同样去掉推理条目，只重试一次。
    #[tokio::test]
    async fn litellm_bedrock_invalid_encrypted_reasoning_is_retried_once() {
        let rejection = (
            400,
            json!({ "error": {
                "message": "litellm.BadRequestError: BedrockException - {\"error\":{\"message\":\"invalid encrypted reasoning\",\"type\":\"invalid_request_error\",\"param\":null,\"code\":\"validation_error\"}}",
                "type": null, "param": null, "code": "400"
            } }),
        );
        let upstream = scripted_upstream(vec![rejection.clone(), response_ok()]).await;
        forward_codex(&forwarder(true), provider(&upstream, "openai_responses"))
            .await
            .map_err(|error| error.error)
            .expect("retried");
        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 2);
        assert!(carries_reasoning(&seen[0]));
        assert!(!carries_reasoning(&seen[1]));
        drop(seen);

        let upstream = scripted_upstream(vec![rejection.clone(), rejection]).await;
        assert!(
            forward_codex(&forwarder(true), provider(&upstream, "openai_responses"))
                .await
                .is_err()
        );
        assert_eq!(upstream.seen.lock().await.len(), 2);
    }

    /// Stack 模式下官方压缩过、再切到别家原生 Responses 模型：官方的压缩密文原样发出，
    /// 那家网关不认识、报错措辞又不在清单里时，只换掉压缩条目对同一家重试一次，
    /// 这家自己的推理条目照旧发。
    #[tokio::test]
    async fn unrecognized_compaction_is_replaced_after_a_native_third_party_rejects_it() {
        use crate::proxy::providers::codex_compaction::OPAQUE_COMPACTION_NOTE;
        let unsupported = (
            400,
            json!({ "error": { "message": "unsupported input item type: compaction" } }),
        );
        let upstream = scripted_upstream(vec![unsupported, response_ok()]).await;
        let mut request = history_with_foreign_reasoning();
        request["input"].as_array_mut().unwrap().insert(
            0,
            json!({ "type": "compaction", "encrypted_content": "gAAAA-openai" }),
        );
        forwarder(true)
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                "/responses",
                wire_body(request.clone()),
                chatgpt_headers(),
                Extensions::new(),
                &[provider(&upstream, "openai_responses")],
            )
            .await
            .map_err(|error| error.error)
            .expect("retried");

        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].body["input"][0]["type"], "compaction");
        let retried = seen[1].body["input"].as_array().unwrap();
        assert_eq!(retried.len(), 5);
        assert_eq!(retried[0]["content"][0]["text"], OPAQUE_COMPACTION_NOTE);
        assert!(carries_reasoning(&seen[1]));
    }

    /// Kimi For Coding 不收 `tool_choice: "none"`，只回「Invalid request Error」：压缩回合
    /// 被拒后去掉 `tool_choice` 对同一家重试一次，其余改写照旧。
    #[tokio::test]
    async fn compaction_rejected_for_tool_choice_none_retries_without_it() {
        use crate::proxy::providers::codex_compaction::COMPACT_PROMPT;
        let rejected = (
            400,
            json!({ "error": { "message": "Invalid request Error", "type": "invalid_request_error" } }),
        );
        let upstream = scripted_upstream(vec![rejected, response_ok()]).await;
        let mut request = body(
            "listed",
            json!([{ "type": "function", "name": "shell", "parameters": { "type": "object" } }]),
        );
        request["input"] = json!([
            { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] },
            { "type": "compaction_trigger" }
        ]);
        forwarder(true)
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                "/responses",
                wire_body(request.clone()),
                chatgpt_headers(),
                Extensions::new(),
                &[provider(&upstream, "openai_responses")],
            )
            .await
            .map_err(|error| error.error)
            .expect("retried");

        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].body["tool_choice"], "none");
        assert!(
            seen[1].body.get("tool_choice").is_none(),
            "{}",
            seen[1].body
        );
        assert!(seen[1].body.get("tools").is_some());
        let input = seen[1].body["input"].as_array().unwrap();
        assert!(input
            .iter()
            .all(|item| item["type"] != "compaction_trigger"));
        assert_eq!(input.last().unwrap()["content"][0]["text"], COMPACT_PROMPT);
    }

    /// 同一压缩回合先被拒绝 tool_choice，再被拒绝历史里的压缩密文。
    /// 第二次重试要保留第一次的改写，否则又会发出 tool_choice: "none"。
    #[tokio::test]
    async fn compaction_opaque_retry_preserves_tool_choice_removal() {
        use crate::proxy::providers::codex_compaction::{COMPACT_PROMPT, OPAQUE_COMPACTION_NOTE};

        let upstream = scripted_upstream(vec![
            (400, json!({ "error": { "message": "Invalid request Error" } })),
            (
                400,
                json!({ "error": { "message": "input.0: item type \"compaction\" is not supported" } }),
            ),
            response_ok(),
        ])
        .await;
        let mut request = body("listed", json!([{ "type": "function", "name": "shell" }]));
        request["input"] = json!([
            { "type": "compaction", "encrypted_content": "gAAAA-openai" },
            { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] },
            { "type": "compaction_trigger" }
        ]);
        forwarder(true)
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                "/responses",
                wire_body(request),
                chatgpt_headers(),
                Extensions::new(),
                &[provider(&upstream, "openai_responses")],
            )
            .await
            .map_err(|error| error.error)
            .expect("retried");

        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].body["tool_choice"], "none");
        assert!(seen[1].body.get("tool_choice").is_none());
        assert_eq!(seen[1].body["input"][0]["type"], "compaction");
        let last = &seen[2].body;
        assert!(last.get("tool_choice").is_none());
        assert_eq!(last["tools"], seen[0].body["tools"]);
        assert_eq!(
            last["input"][0]["content"][0]["text"],
            OPAQUE_COMPACTION_NOTE
        );
        assert_eq!(last["input"][1], seen[0].body["input"][1]);
        assert_eq!(last["input"][2]["content"][0]["text"], COMPACT_PROMPT);
    }

    /// 去掉 `tool_choice` 的重试只给 Codex 原生 Responses 第三方的压缩回合、且只在 400 时。
    #[test]
    fn compaction_tool_choice_retry_is_limited_to_rejected_third_party_compactions() {
        let upstream = Upstream {
            base_url: "https://relay.example".to_string(),
            seen: Arc::new(tokio::sync::Mutex::new(Vec::new())),
        };
        let third_party = provider(&upstream, "openai_responses");
        let mut official = third_party.clone();
        official.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
        official.category = Some("official".to_string());
        let compaction = json!({
            "tools": [{ "type": "function", "name": "shell" }],
            "input": [{ "type": "compaction_trigger" }]
        });
        let turn = json!({
            "tools": [{ "type": "function", "name": "shell" }],
            "input": [{ "role": "user", "content": [] }]
        });
        let rejected = ProxyError::UpstreamError {
            status: 400,
            body: Some("Invalid request Error".to_string()),
        };
        let overloaded = ProxyError::UpstreamError {
            status: 529,
            body: None,
        };
        let forwarder = forwarder(false);
        let native = Some(CodexUpstreamFormat::NativeResponses);
        let gate = |app: AppType, provider: &Provider, format, request: &Value, error| {
            forwarder
                .compaction_tool_choice_retry_body(&app, provider, format, request, error)
                .is_some()
        };

        assert!(gate(
            AppType::Codex,
            &third_party,
            native,
            &compaction,
            &rejected
        ));
        assert!(!gate(
            AppType::Codex,
            &official,
            native,
            &compaction,
            &rejected
        ));
        assert!(!gate(
            AppType::GrokBuild,
            &third_party,
            native,
            &compaction,
            &rejected
        ));
        assert!(!gate(
            AppType::Codex,
            &third_party,
            Some(CodexUpstreamFormat::ChatCompletions),
            &compaction,
            &rejected
        ));
        assert!(!gate(
            AppType::Codex,
            &third_party,
            native,
            &turn,
            &rejected
        ));
        assert!(!gate(
            AppType::Codex,
            &third_party,
            native,
            &compaction,
            &overloaded
        ));
    }

    /// 措辞不在清单里的兜底只给 Codex 的原生 Responses 第三方：官方的压缩密文只在错误
    /// 点名时才换，Grok Build 的压缩密文是 xAI 自己的。
    #[tokio::test]
    async fn generic_compaction_retry_is_limited_to_codex_third_parties() {
        let upstream = upstream().await;
        let third_party = provider(&upstream, "openai_responses");
        let mut official = third_party.clone();
        official.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
        official.category = Some("official".to_string());
        let request = json!({ "input": [
            { "type": "compaction", "encrypted_content": "gAAAA-openai" }
        ] });
        let unsupported = ProxyError::UpstreamError {
            status: 400,
            body: Some("unsupported input item".to_string()),
        };
        let forwarder = forwarder(false);
        let gate = |app_type: AppType, provider: &Provider| {
            forwarder.opaque_state_retry_rejection(
                &app_type,
                provider,
                Some(CodexUpstreamFormat::NativeResponses),
                false,
                Some(&request),
                &unsupported,
            )
        };

        assert_eq!(
            gate(AppType::Codex, &third_party),
            Some(OpaqueStateRejection {
                reasoning: false,
                compaction: true,
                item_ids: false,
            })
        );
        assert_eq!(gate(AppType::Codex, &official), None);
        assert_eq!(gate(AppType::GrokBuild, &third_party), None);
    }

    #[test]
    fn copilot_opaque_retry_uses_actual_transport_not_legacy_static_format() {
        let forwarder = forwarder(false);
        let mut provider = provider(
            &Upstream {
                base_url: "https://api.githubcopilot.com".to_string(),
                seen: Arc::new(tokio::sync::Mutex::new(Vec::new())),
            },
            "openai_chat",
        );
        provider.meta = Some(crate::provider::ProviderMeta {
            provider_type: Some("github_copilot".to_string()),
            api_format: Some("openai_chat".to_string()),
            ..Default::default()
        });
        let request = json!({ "input": [
            { "type": "compaction", "encrypted_content": "gAAAA-openai" }
        ] });
        let unsupported = ProxyError::UpstreamError {
            status: 400,
            body: Some("unsupported input item".to_string()),
        };

        assert_eq!(
            forwarder.opaque_state_retry_rejection(
                &AppType::Codex,
                &provider,
                Some(CodexUpstreamFormat::NativeResponses),
                false,
                Some(&request),
                &unsupported,
            ),
            Some(OpaqueStateRejection {
                reasoning: false,
                compaction: true,
                item_ids: false,
            })
        );
        assert_eq!(
            forwarder.opaque_state_retry_rejection(
                &AppType::Codex,
                &provider,
                Some(CodexUpstreamFormat::ChatCompletions),
                false,
                Some(&request),
                &unsupported,
            ),
            None
        );
    }

    /// Claude Code 转 Responses（#9424）：上一轮的推理条目藏在 thinking 签名里回放，中转
    /// 把会话分到另一个 Azure 资源、或换了一家解不开密文时，去掉这些 thinking 块对同一家
    /// 只重试一次，正文照旧。
    #[tokio::test]
    async fn claude_responses_replay_is_retried_once_without_reasoning() {
        use crate::proxy::providers::reasoning_bridge::encode_openai_reasoning_item;
        let envelope = encode_openai_reasoning_item(&json!({
            "type": "reasoning", "id": "rs_1", "summary": [],
            "encrypted_content": "gAAAA-resource-a"
        }))
        .unwrap();
        let request = json!({
            "model": "gpt-6.1-sol",
            "max_tokens": 64,
            "stream": false,
            "messages": [
                { "role": "user", "content": "hi" },
                { "role": "assistant", "content": [
                    { "type": "thinking", "thinking": "", "signature": envelope },
                    { "type": "text", "text": "a" }
                ] },
                { "role": "user", "content": "again" }
            ]
        });
        let foreign_resource = (
            400,
            json!({ "error": { "type": "invalid_request_error", "param": "", "code": null,
                "message": "OpenAI Responses bad request: The requested item was created under a different Azure OpenAI resource. Use the same resource that created the item to access it. [trace_id=x]" } }),
        );
        let claude_provider = |upstream: &Upstream| {
            let mut provider = test_provider_with_type(None);
            provider.settings_config = json!({ "env": {
                "ANTHROPIC_BASE_URL": upstream.base_url,
                "ANTHROPIC_AUTH_TOKEN": "sk-third-party",
            } });
            provider.meta = Some(crate::provider::ProviderMeta {
                api_format: Some("openai_responses".to_string()),
                ..Default::default()
            });
            provider
        };
        let send = |upstream: &Upstream| {
            let provider = claude_provider(upstream);
            let request = request.clone();
            async move {
                forwarder(false)
                    .forward_with_retry(
                        &AppType::Claude,
                        http::Method::POST,
                        "/v1/messages",
                        wire_body(request.clone()),
                        HeaderMap::new(),
                        Extensions::new(),
                        &[provider],
                    )
                    .await
            }
        };

        for rejection in [foreign_resource.clone(), blob_rejection()] {
            let upstream = scripted_upstream(vec![rejection, response_ok()]).await;
            send(&upstream)
                .await
                .map_err(|error| error.error)
                .expect("retried");
            let seen = upstream.seen.lock().await;
            assert_eq!(seen.len(), 2);
            assert!(carries_reasoning(&seen[0]));
            assert_eq!(seen[0].body["input"][1]["id"], "rs_1");
            assert!(!carries_reasoning(&seen[1]));
            let retried = seen[1].body["input"].as_array().unwrap();
            assert_eq!(retried.len(), 3);
            assert_eq!(retried[1]["role"], "assistant");
        }

        // 先回 200、在 Response 对象里说验不了密文：同样整流重试一次。
        let failed_ok = (
            200,
            json!({ "id": "r0", "object": "response", "status": "failed",
                "error": { "code": "invalid_encrypted_content", "message": "The encrypted content gAAAA could not be verified." } }),
        );
        let upstream = scripted_upstream(vec![failed_ok, response_ok()]).await;
        send(&upstream)
            .await
            .map_err(|error| error.error)
            .expect("retried after a 2xx failure");
        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 2);
        assert!(carries_reasoning(&seen[0]));
        assert!(!carries_reasoning(&seen[1]));
        drop(seen);

        // 重试仍被拒：不再重试，把第二次的错误交回客户端。
        let upstream = scripted_upstream(vec![foreign_resource.clone(), foreign_resource]).await;
        assert!(send(&upstream).await.is_err());
        assert_eq!(upstream.seen.lock().await.len(), 2);

        // 措辞同时命中签名整流的「invalid request」兜底：也只重试这一次，不发第三次。
        let both = (
            400,
            json!({ "error": { "type": "invalid_request_error", "code": "invalid_encrypted_content",
                "message": "Invalid request: invalid encrypted content" } }),
        );
        let upstream = scripted_upstream(vec![both.clone(), both]).await;
        assert!(send(&upstream).await.is_err());
        assert_eq!(upstream.seen.lock().await.len(), 2);
    }

    fn replay_thinking(id: &str) -> Value {
        use crate::proxy::providers::reasoning_bridge::encode_openai_reasoning_item;
        let signature = encode_openai_reasoning_item(&json!({
            "type": "reasoning", "id": id, "summary": [],
            "encrypted_content": format!("gAAAA-{id}")
        }))
        .unwrap();
        json!({ "type": "thinking", "thinking": "", "signature": signature })
    }

    fn replay_request(mut content: Vec<Value>) -> Value {
        content.push(json!({ "type": "text", "text": "a" }));
        json!({
            "model": "gpt-6.1-sol",
            "max_tokens": 64,
            "stream": false,
            "messages": [
                { "role": "user", "content": "hi" },
                { "role": "assistant", "content": content },
                { "role": "user", "content": "again" }
            ]
        })
    }

    async fn send_replay(
        upstream: &Upstream,
        cache: &Arc<ClaudeReasoningReplayCache>,
        enabled: bool,
        content: Vec<Value>,
    ) -> Result<ForwardResult, ProxyError> {
        let mut provider = test_provider_with_type(None);
        provider.settings_config = json!({ "env": {
            "ANTHROPIC_BASE_URL": upstream.base_url,
            "ANTHROPIC_AUTH_TOKEN": "sk-third-party",
        } });
        provider.meta = Some(crate::provider::ProviderMeta {
            api_format: Some("openai_responses".to_string()),
            ..Default::default()
        });
        let mut forwarder = forwarder(false);
        forwarder.session_id = "claude-session-9603".to_string();
        forwarder.session_client_provided = true;
        forwarder.rectifier_config.enabled = enabled;
        forwarder.claude_reasoning_replay_cache = cache.clone();
        forwarder
            .forward_with_retry(
                &AppType::Claude,
                http::Method::POST,
                "/v1/messages",
                wire_body(replay_request(content)),
                HeaderMap::new(),
                Extensions::new(),
                &[provider],
            )
            .await
            .map_err(|error| error.error)
    }

    fn reasoning_ids(seen: &Seen) -> Vec<&str> {
        seen.body["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] == "reasoning")
            .filter_map(|item| item["id"].as_str())
            .collect()
    }

    /// #9603：命中的旧签名提前移除，新签名仍发送给上游。
    #[tokio::test]
    async fn claude_responses_replay_remembers_rejected_signatures_across_turns() {
        let upstream =
            scripted_upstream(vec![blob_rejection(), response_ok(), response_ok()]).await;
        let cache = Arc::new(ClaudeReasoningReplayCache::default());
        send_replay(&upstream, &cache, true, vec![replay_thinking("rs_old")])
            .await
            .unwrap();
        send_replay(
            &upstream,
            &cache,
            true,
            vec![replay_thinking("rs_old"), replay_thinking("rs_new")],
        )
        .await
        .unwrap();

        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 3);
        assert_eq!(reasoning_ids(&seen[0]), ["rs_old"]);
        assert!(reasoning_ids(&seen[1]).is_empty());
        assert_eq!(reasoning_ids(&seen[2]), ["rs_new"]);
    }

    #[tokio::test]
    async fn claude_responses_replay_does_not_cache_when_retry_fails() {
        let upstream = scripted_upstream(vec![blob_rejection(), blob_rejection()]).await;
        let cache = Arc::new(ClaudeReasoningReplayCache::default());
        let result = send_replay(&upstream, &cache, true, vec![replay_thinking("rs_old")]).await;
        assert!(result.is_err());
        assert_eq!(upstream.seen.lock().await.len(), 2);
        assert!(
            cache.is_empty(),
            "failed retries must not poison later requests"
        );
    }

    #[tokio::test]
    async fn claude_responses_replay_disabled_rectifier_bypasses_warm_cache() {
        let upstream = scripted_upstream(vec![
            blob_rejection(),
            response_ok(),
            blob_rejection(),
            response_ok(),
            response_ok(),
        ])
        .await;
        let cache = Arc::new(ClaudeReasoningReplayCache::default());
        // 连续两次拒绝不同签名，进入十分钟全量剥离窗口。
        for id in ["rs_old", "rs_other"] {
            send_replay(&upstream, &cache, true, vec![replay_thinking(id)])
                .await
                .unwrap();
        }
        assert!(!cache.is_empty());
        send_replay(
            &upstream,
            &cache,
            false,
            vec![replay_thinking("rs_old"), replay_thinking("rs_new")],
        )
        .await
        .unwrap();

        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 5);
        assert_eq!(reasoning_ids(&seen[4]), ["rs_old", "rs_new"]);
    }

    #[tokio::test]
    async fn claude_responses_replay_foreign_search_does_not_poison_reasoning() {
        let foreign_search = (
            400,
            json!({ "error": {
                "type": "invalid_request_error",
                "message": "Item ws_foreign was created under a different Azure OpenAI resource."
            } }),
        );
        let upstream = scripted_upstream(vec![foreign_search, response_ok(), response_ok()]).await;
        let cache = Arc::new(ClaudeReasoningReplayCache::default());
        let mixed = vec![
            replay_thinking("rs_valid"),
            json!({ "type": "server_tool_use", "id": "ws_foreign",
                "name": "web_search", "input": {"query": "test"} }),
            json!({ "type": "web_search_tool_result", "tool_use_id": "ws_foreign", "content": [] }),
        ];
        send_replay(&upstream, &cache, true, mixed).await.unwrap();
        send_replay(&upstream, &cache, true, vec![replay_thinking("rs_valid")])
            .await
            .unwrap();

        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 3);
        let has_search = |s: &Seen| {
            s.body["input"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["id"] == "ws_foreign")
        };
        assert!(has_search(&seen[0]));
        assert_eq!(reasoning_ids(&seen[0]), ["rs_valid"]);
        assert!(!has_search(&seen[1]));
        assert!(reasoning_ids(&seen[1]).is_empty());
        assert_eq!(reasoning_ids(&seen[2]), ["rs_valid"]);
        assert!(cache.is_empty());
    }

    #[test]
    fn claude_responses_replay_isolates_managed_account_bindings() {
        use crate::provider::{AuthBinding, AuthBindingSource};
        let mut forwarder = forwarder(false);
        forwarder.session_client_provided = true;
        let key = |provider: &Provider| {
            forwarder.claude_reasoning_replay_key(
                &AppType::Claude,
                provider,
                "https://upstream.example",
                Some("gpt-6.1-sol"),
            )
        };
        for kind in ["codex_oauth", "github_copilot", "xai_oauth"] {
            let mut provider = test_provider_with_type(Some(kind));
            // 默认账号可能在任意两次请求之间切换，不能共享签名或剥离窗口。
            assert!(key(&provider).is_none(), "{kind}");
            let bind = |id: Option<&str>| {
                Some(AuthBinding {
                    source: AuthBindingSource::ManagedAccount,
                    auth_provider: Some(kind.into()),
                    account_id: id.map(str::to_owned),
                })
            };
            provider.meta.as_mut().unwrap().auth_binding = bind(None);
            assert!(key(&provider).is_none(), "{kind}");
            provider.meta.as_mut().unwrap().auth_binding = bind(Some("a"));
            let a = key(&provider).unwrap();
            let cache = ClaudeReasoningReplayCache::default();
            for id in ["rs_old", "rs_other"] {
                assert_eq!(
                    cache.remember_rejected(&a, &replay_request(vec![replay_thinking(id)])),
                    1
                );
            }
            provider.meta.as_mut().unwrap().auth_binding = bind(Some("b"));
            let b = key(&provider).unwrap();
            let mut body =
                replay_request(vec![replay_thinking("rs_old"), replay_thinking("rs_new")]);
            assert!(!cache.remove_rejected(&b, &mut body).applied, "{kind}");
            assert_eq!(
                cache.remove_rejected(&a, &mut body).removed_reasoning_items,
                2
            );
        }
    }

    /// Claude Code 转 Responses（#10930）：DeepSeek 类网关签发的推理条目带着思考原文，会话中途
    /// 换到 OpenAI 时报「array too long」，同样去掉推理条目重试一次；历史里没有原文就不重试。
    #[tokio::test]
    async fn claude_responses_replay_with_plaintext_reasoning_is_retried_once() {
        use crate::proxy::providers::reasoning_bridge::encode_openai_reasoning_item;
        let content = json!([{ "type": "reasoning_text", "text": "Need to call lookup." }]);
        let cases = [
            (
                json!({ "type": "reasoning", "id": "rs_1", "summary": [],
                    "encrypted_content": "uuid-placeholder", "content": content }),
                true,
            ),
            (
                json!({ "type": "reasoning", "id": "rs_1", "summary": [], "content": content }),
                true,
            ),
            (
                json!({ "type": "reasoning", "id": "rs_1", "summary": [],
                    "encrypted_content": "gAAAA" }),
                false,
            ),
        ];
        for (item, retried) in cases {
            let request = json!({
                "model": "gpt-6.1-sol",
                "max_tokens": 64,
                "stream": false,
                "messages": [
                    { "role": "user", "content": "hi" },
                    { "role": "assistant", "content": [
                        { "type": "thinking", "thinking": "Need to call lookup.",
                          "signature": encode_openai_reasoning_item(&item).unwrap() },
                        { "type": "tool_use", "id": "c1", "name": "lookup", "input": {} }
                    ] },
                    { "role": "user", "content": [
                        { "type": "tool_result", "tool_use_id": "c1", "content": "ok" }
                    ] }
                ]
            });
            let too_long = (
                400,
                json!({ "error": { "type": "invalid_request_error", "code": "array_above_max_length",
                    "message": "Invalid 'input[1].content': array too long. Expected an array with maximum length 0, but got an array with length 1 instead." } }),
            );
            let upstream = scripted_upstream(vec![too_long, response_ok()]).await;
            let mut provider = test_provider_with_type(None);
            provider.settings_config = json!({ "env": {
                "ANTHROPIC_BASE_URL": upstream.base_url,
                "ANTHROPIC_AUTH_TOKEN": "sk-third-party",
            } });
            provider.meta = Some(crate::provider::ProviderMeta {
                api_format: Some("openai_responses".to_string()),
                ..Default::default()
            });
            let result = forwarder(false)
                .forward_with_retry(
                    &AppType::Claude,
                    http::Method::POST,
                    "/v1/messages",
                    wire_body(request),
                    HeaderMap::new(),
                    Extensions::new(),
                    &[provider],
                )
                .await;

            assert_eq!(result.is_ok(), retried, "{item}");
            let seen = upstream.seen.lock().await;
            assert_eq!(seen.len(), if retried { 2 } else { 1 }, "{item}");
            assert_eq!(seen[0].body["input"][1], item);
            if retried {
                assert!(!carries_reasoning(&seen[1]));
                assert_eq!(seen[1].body["input"][1]["type"], "function_call");
            }
        }
    }

    /// 其他 400、转换成 Chat 的上游都不触发。
    #[tokio::test]
    async fn blob_retry_only_follows_self_identified_rejections_on_native_upstreams() {
        let unrelated = (
            400,
            json!({ "error": { "type": "invalid_request_error", "message": "Invalid value for 'model'." } }),
        );
        let upstream = scripted_upstream(vec![unrelated]).await;
        assert!(
            forward_codex(&forwarder(true), provider(&upstream, "openai_responses"))
                .await
                .is_err()
        );
        assert_eq!(upstream.seen.lock().await.len(), 1);

        let upstream = scripted_upstream(vec![blob_rejection()]).await;
        assert!(
            forward_codex(&forwarder(true), provider(&upstream, "openai_chat"))
                .await
                .is_err()
        );
        assert_eq!(upstream.seen.lock().await.len(), 1);
    }

    /// 按脚本依次回应的假上游，每一步自己定 content-type 和原始响应体（流式用）。
    async fn raw_upstream(script: Vec<(u16, &'static str, String)>) -> Upstream {
        let script = Arc::new(Mutex::new(std::collections::VecDeque::from(script)));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let app = {
            let seen = seen.clone();
            axum::Router::new().fallback(move |headers: HeaderMap, body: Bytes| {
                let script = script.clone();
                let seen = seen.clone();
                async move {
                    seen.lock().await.push(Seen {
                        headers,
                        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                    });
                    let (status, content_type, body) = script
                        .lock()
                        .await
                        .pop_front()
                        .expect("upstream script exhausted");
                    (
                        StatusCode::from_u16(status).expect("status"),
                        [(http::header::CONTENT_TYPE, content_type)],
                        body,
                    )
                }
            })
        };
        Upstream {
            base_url: serve_upstream(app).await,
            seen,
        }
    }

    const ENCRYPTED_TASK_REJECTION: &str =
        "Encrypted function output content could not be decrypted or decoded.";

    fn sse(events: &[Value]) -> (u16, &'static str, String) {
        let body = events
            .iter()
            .map(|event| {
                format!(
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                )
            })
            .collect::<String>();
        (200, "text/event-stream", body)
    }

    fn failed_stream(message: &str) -> (u16, &'static str, String) {
        sse(&[
            json!({ "type": "response.created", "response": { "id": "r1", "status": "in_progress" } }),
            json!({ "type": "response.failed", "response": { "id": "r1", "status": "failed",
                     "error": { "code": "server_error", "message": message } } }),
        ])
    }

    fn completed_stream() -> (u16, &'static str, String) {
        sse(&[
            json!({ "type": "response.created", "response": { "id": "r1", "status": "in_progress" } }),
            json!({ "type": "response.output_item.added", "output_index": 0,
                     "item": { "type": "message", "id": "msg_1", "role": "assistant", "content": [] } }),
            json!({ "type": "response.completed", "response": { "id": "r1", "status": "completed", "output": [] } }),
        ])
    }

    /// 子 agent 的第一个请求：末尾是主 agent 那家签发的任务密文。`history` 放在它前面。
    fn sub_agent_request(history: Vec<Value>) -> Value {
        let mut input = history;
        input.push(json!({
            "type": "agent_message",
            "author": "/root",
            "recipient": "/root/worker",
            "content": [
                { "type": "input_text", "text": "Message Type: NEW_TASK\nTask name: /root/worker\nSender: /root\nPayload:\n" },
                { "type": "encrypted_content", "encrypted_content": "gAAAAB-task-from-main" }
            ]
        }));
        json!({ "model": "listed", "input": input, "stream": true })
    }

    async fn forward_sub_agent(
        upstream: &Upstream,
        request: Value,
    ) -> Result<ForwardResult, ForwardError> {
        forwarder(true)
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                "/responses",
                wire_body(request.clone()),
                chatgpt_headers(),
                Extensions::new(),
                &[provider(upstream, "openai_responses")],
            )
            .await
    }

    async fn body_text(result: ForwardResult) -> String {
        let chunks: Vec<_> = result.response.bytes_stream().collect().await;
        let bytes: Vec<u8> = chunks
            .into_iter()
            .flat_map(|chunk| chunk.expect("chunk").to_vec())
            .collect();
        String::from_utf8(bytes).expect("utf8")
    }

    fn is_unreadable_task_error(error: &ProxyError) -> bool {
        let ProxyError::UpstreamError {
            status: 400,
            body: Some(body),
        } = error
        else {
            return false;
        };
        serde_json::from_str::<Value>(body)
            .is_ok_and(|body| body["error"]["code"] == "unreadable_encrypted_agent_task")
    }

    fn task_ciphertext(seen: &Seen) -> &Value {
        &seen.body["input"].as_array().unwrap().last().unwrap()["content"][1]["encrypted_content"]
    }

    /// 子 agent 换了一家：上游在流里、输出之前说解不开。不把空任务交给子 agent，也不让
    /// Codex 对着同一个错重试，直接说明原因。
    #[tokio::test]
    async fn sub_agent_task_rejected_in_stream_returns_an_explanation() {
        let upstream = raw_upstream(vec![failed_stream(ENCRYPTED_TASK_REJECTION)]).await;
        let error = forward_sub_agent(&upstream, sub_agent_request(Vec::new()))
            .await
            .err()
            .expect("rejected");
        assert!(is_unreadable_task_error(&error.error), "{:?}", error.error);
        // 请求里没有别家的历史状态可去：只发一次。
        assert_eq!(upstream.seen.lock().await.len(), 1);
    }

    /// 历史里也有别家的状态时，先去掉历史里的、任务原样保留重试一次；还被拒才说明原因。
    #[tokio::test]
    async fn sub_agent_retry_strips_history_but_keeps_the_task() {
        let history = vec![
            json!({ "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "gAAAA-other-org" }),
            json!({ "type": "agent_message", "author": "/root", "recipient": "/root/worker",
                     "content": [{ "type": "encrypted_content", "encrypted_content": "gAAAA-older-task" }] }),
        ];
        let upstream = raw_upstream(vec![
            failed_stream(ENCRYPTED_TASK_REJECTION),
            failed_stream(ENCRYPTED_TASK_REJECTION),
        ])
        .await;
        let error = forward_sub_agent(&upstream, sub_agent_request(history.clone()))
            .await
            .err()
            .expect("rejected");
        assert!(is_unreadable_task_error(&error.error), "{:?}", error.error);
        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 2);
        assert!(carries_reasoning(&seen[0]));
        assert!(!carries_reasoning(&seen[1]));
        assert_eq!(seen[1].body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(task_ciphertext(&seen[1]), "gAAAAB-task-from-main");
        drop(seen);

        // 历史里的状态才是问题：重试成功，任务照样原样到达上游。
        let upstream = raw_upstream(vec![
            failed_stream(ENCRYPTED_TASK_REJECTION),
            completed_stream(),
        ])
        .await;
        assert!(forward_sub_agent(&upstream, sub_agent_request(history))
            .await
            .is_ok());
        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 2);
        assert_eq!(task_ciphertext(&seen[1]), "gAAAAB-task-from-main");
    }

    /// 普通会话换了一家续接（#9476）：历史里有别家签发的推理和函数输出密文，上游先回 200、
    /// 再在输出前说解不开。压住流改成上游错误，整流后对同一家重试一次，不把失败流交给
    /// Codex（它会拿同一段历史重连到底）。
    #[tokio::test]
    async fn resumed_thread_rejected_in_stream_is_rectified_and_retried() {
        let request = json!({
            "model": "listed",
            "stream": true,
            "input": [
                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "hi" }] },
                { "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "gAAAA-provider-a" },
                { "type": "function_call", "call_id": "call_1", "name": "shell", "arguments": "{}" },
                { "type": "function_call_output", "call_id": "call_1", "output": [
                    { "type": "input_text", "text": "ok" },
                    { "type": "encrypted_content", "encrypted_content": "enc-provider-a" }
                ] },
                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "again" }] }
            ]
        });
        // 中转转述时加了自己的前缀，照样认。
        let relayed = format!("OpenAI Responses bad request: {ENCRYPTED_TASK_REJECTION}");
        let upstream = raw_upstream(vec![failed_stream(&relayed), completed_stream()]).await;
        let result = forward_sub_agent(&upstream, request)
            .await
            .map_err(|error| error.error)
            .expect("retried");
        assert!(body_text(result).await.contains("response.completed"));

        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 2);
        assert!(carries_reasoning(&seen[0]));
        assert!(!carries_reasoning(&seen[1]));
        let output = &seen[1].body["input"][2]["output"];
        assert_eq!(output[0]["text"], "ok");
        assert_eq!(output[1]["type"], "input_text");
    }

    /// 请求里没有别家签发的状态（新会话）：不压流，失败流原样交给客户端，只发一次。
    #[tokio::test]
    async fn fresh_thread_streams_are_not_held() {
        let request = json!({
            "model": "listed",
            "stream": true,
            "input": [{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }]
        });
        let step = failed_stream(ENCRYPTED_TASK_REJECTION);
        let expected = step.2.clone();
        let upstream = raw_upstream(vec![step]).await;
        let result = forward_sub_agent(&upstream, request)
            .await
            .map_err(|error| error.error)
            .expect("committed");
        assert_eq!(body_text(result).await, expected);
        assert_eq!(upstream.seen.lock().await.len(), 1);
    }

    /// HTTP 报错同样处理。
    #[tokio::test]
    async fn sub_agent_task_rejected_over_http_returns_an_explanation() {
        let rejection = json!({ "error": { "message": ENCRYPTED_TASK_REJECTION } }).to_string();
        let upstream = raw_upstream(vec![(502, "application/json", rejection)]).await;
        let error = forward_sub_agent(&upstream, sub_agent_request(Vec::new()))
            .await
            .err()
            .expect("rejected");
        assert!(is_unreadable_task_error(&error.error), "{:?}", error.error);
        assert_eq!(upstream.seen.lock().await.len(), 1);
    }

    /// 缓冲阶段只有一个截止时间：上游在输出前一直发心跳，也不能无限期压着流不交给客户端。
    #[tokio::test(start_paused = true)]
    async fn sub_agent_hold_has_one_deadline_despite_heartbeats() {
        const HEARTBEATS: u32 = 40;
        const HOLD_WINDOW: Duration = Duration::from_millis(100);
        let created = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\"}}\n\n";
        let completed = "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"status\":\"completed\",\"output\":[]}}\n\n";
        let stream = futures::stream::unfold(0, move |n| async move {
            if n > HEARTBEATS {
                return None;
            }
            if n > 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let chunk = match n {
                0 => created,
                HEARTBEATS => completed,
                _ => ": keepalive\n\n",
            };
            Some((Ok(Bytes::from_static(chunk.as_bytes())), n + 1))
        });
        let response = ProxyResponse::streamed(StatusCode::OK, HeaderMap::new(), stream);
        let forwarder = test_forwarder(Duration::from_secs(5), HOLD_WINDOW);

        let started = tokio::time::Instant::now();
        let response = forwarder
            .hold_opaque_state_stream(response, &sub_agent_request(Vec::new()))
            .await
            .expect("committed");
        let handed_over = started.elapsed();
        // 截止时间一到就交出流，允许计时器向上取整到下一毫秒。
        assert!(
            (HOLD_WINDOW..=HOLD_WINDOW + Duration::from_millis(1)).contains(&handed_over),
            "held for {handed_over:?}"
        );
        let expected = format!(
            "{created}{}{completed}",
            ": keepalive\n\n".repeat((HEARTBEATS - 1) as usize)
        );
        let bytes = response.bytes_with_limit(expected.len()).await.unwrap();
        assert_eq!(bytes.as_ref(), expected.as_bytes());
    }

    /// 上游解得开（同一家）或者是别的失败：客户端收到的流和上游发的逐字节一样。
    #[tokio::test]
    async fn sub_agent_streams_pass_through_unchanged_otherwise() {
        for step in [completed_stream(), failed_stream("backend exploded")] {
            let expected = step.2.clone();
            let upstream = raw_upstream(vec![step]).await;
            let result = forward_sub_agent(&upstream, sub_agent_request(Vec::new()))
                .await
                .map_err(|error| error.error)
                .expect("committed");
            assert_eq!(body_text(result).await, expected);
            assert_eq!(upstream.seen.lock().await.len(), 1);
        }
    }
}

/// 一次请求结束后留下的记账：代理统计、「正在使用」、熔断器。每条出口路径各断言一次，
/// 锁住成功、失败、不计入熔断三种收尾对路由状态的影响。
mod bookkeeping {
    use super::*;
    use std::collections::VecDeque;
    use tokio::sync::Mutex;

    struct Upstream {
        base_url: String,
        requests: Arc<Mutex<Vec<Value>>>,
    }

    /// 按脚本依次返回响应的假上游，记下收到的请求体。
    async fn upstream(script: Vec<(u16, Value)>) -> Upstream {
        let script = Arc::new(Mutex::new(VecDeque::from(script)));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let app = {
            let requests = requests.clone();
            axum::Router::new().fallback(move |body: Bytes| {
                let script = script.clone();
                let requests = requests.clone();
                async move {
                    requests
                        .lock()
                        .await
                        .push(serde_json::from_slice(&body).unwrap_or(Value::Null));
                    let (status, body) = script
                        .lock()
                        .await
                        .pop_front()
                        .expect("upstream script exhausted");
                    (
                        StatusCode::from_u16(status).expect("status"),
                        [(http::header::CONTENT_TYPE, "application/json")],
                        body.to_string(),
                    )
                }
            })
        };
        Upstream {
            base_url: serve_upstream(app).await,
            requests,
        }
    }

    fn provider(id: &str, upstream: &Upstream) -> Provider {
        let mut provider = test_provider_with_type(None);
        provider.id = id.to_string();
        provider.name = format!("Provider {id}");
        provider.settings_config = json!({
            "env": {
                "ANTHROPIC_BASE_URL": upstream.base_url,
                "ANTHROPIC_AUTH_TOKEN": "sk-test",
            }
        });
        provider
    }

    fn forwarder(max_attempts: usize, provider_at_start: &str) -> RequestForwarder {
        // 真正发请求要用 HTTP 客户端；应用启动时装的 rustls 后端测试里没有（同 lib.rs）。
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut forwarder = test_forwarder(Duration::from_secs(5), Duration::from_secs(5));
        forwarder.max_attempts = max_attempts;
        forwarder.current_provider_id_at_start = provider_at_start.to_string();
        forwarder
    }

    async fn send(
        forwarder: &RequestForwarder,
        providers: Vec<Provider>,
        body: Value,
    ) -> Result<ForwardResult, ForwardError> {
        send_as(&AppType::Claude, forwarder, providers, body).await
    }

    async fn send_as(
        app_type: &AppType,
        forwarder: &RequestForwarder,
        providers: Vec<Provider>,
        body: Value,
    ) -> Result<ForwardResult, ForwardError> {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        forwarder
            .forward_with_retry(
                app_type,
                http::Method::POST,
                "/v1/messages",
                wire_body(body.clone()),
                headers,
                Extensions::new(),
                &providers,
            )
            .await
    }

    fn ok() -> (u16, Value) {
        (
            200,
            json!({
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "model": "claude-sonnet-4-5",
                "content": [{ "type": "text", "text": "ok" }],
                "stop_reason": "end_turn",
                "usage": { "input_tokens": 1, "output_tokens": 1 }
            }),
        )
    }

    fn error(status: u16, message: &str) -> (u16, Value) {
        (
            status,
            json!({
                "type": "error",
                "error": { "type": "invalid_request_error", "message": message }
            }),
        )
    }

    fn responses_provider(upstream: &Upstream) -> Provider {
        let mut provider = provider("p-responses", upstream);
        provider.meta = Some(crate::provider::ProviderMeta {
            api_format: Some("openai_responses".to_string()),
            ..Default::default()
        });
        provider
    }

    #[tokio::test]
    async fn retries_once_without_a_rejected_optional_sampling_param() {
        // #6394: gateways that reject temperature/top_p must not break Auto Mode.
        let upstream = upstream(vec![
            (
                400,
                json!({
                    "error": {
                        "type": "invalid_request_error",
                        "param": "temperature",
                        "message": "Unsupported parameter: temperature"
                    }
                }),
            ),
            (
                200,
                json!({ "id": "resp_1", "object": "response", "output": [] }),
            ),
        ])
        .await;
        let provider = responses_provider(&upstream);
        let forwarder = forwarder(1, "p-responses");

        let result = send(
            &forwarder,
            vec![provider],
            json!({
                "model": "claude-sonnet-4-5",
                "max_tokens": 16,
                "temperature": 0.2,
                "messages": [{ "role": "user", "content": "hi" }]
            }),
        )
        .await
        .map_err(|error| error.error.to_string());

        assert!(result.is_ok(), "{:?}", result.err());
        let requests = upstream.requests.lock().await;
        assert_eq!(
            requests.len(),
            2,
            "one retry without the rejected parameter"
        );
        assert_eq!(
            requests[0].get("temperature").and_then(Value::as_f64),
            Some(0.2)
        );
        assert!(requests[1].get("temperature").is_none(), "{}", requests[1]);
    }

    #[test]
    fn rejected_optional_sampling_param_filters_errors() {
        for (status, body, expected) in [
            (
                400,
                Some(
                    json!({"error": {"type": "invalid_request_error", "param": "temperature", "message": "Unsupported parameter: temperature"}})
                        .to_string(),
                ),
                Some("temperature"),
            ),
            (
                422,
                Some(
                    json!({"error": {"param": "top_p", "code": "unsupported_parameter"}})
                        .to_string(),
                ),
                Some("top_p"),
            ),
            (
                500,
                Some(
                    json!({"error": {"param": "temperature", "message": "Unsupported parameter: temperature"}})
                        .to_string(),
                ),
                None,
            ),
            (
                400,
                Some(
                    json!({"error": {"param": "max_tokens", "message": "Unsupported parameter: max_tokens"}})
                        .to_string(),
                ),
                None,
            ),
            (
                400,
                Some(
                    json!({"error": {"param": "temperature", "code": "invalid_value", "message": "temperature must be <= 1.0"}})
                        .to_string(),
                ),
                None,
            ),
            (
                400,
                Some(
                    json!({"error": {"param": "temperature", "code": "unsupported_value", "message": "'temperature' does not support 0.2 with this model"}})
                        .to_string(),
                ),
                None,
            ),
            (
                400,
                Some(
                    json!({"error": {"param": "temperature", "message": "Unsupported parameter value: temperature must be between 0 and 1"}})
                        .to_string(),
                ),
                None,
            ),
            (
                400,
                Some(
                    json!({"error": {"param": "temperature", "message": "The temperature parameter is not supported with value 0.2; only 1 is allowed."}})
                        .to_string(),
                ),
                None,
            ),
            (
                400,
                Some(format!(
                    r#"{{"error":{{"param":"temperature","message":"Unsupported parameter: temperature"}},"pad":"{}"}}"#,
                    "x".repeat(65 * 1024)
                )),
                None,
            ),
            (400, Some("bad gateway".to_string()), None),
            (400, None, None),
        ] {
            assert_eq!(
                rejected_optional_sampling_param(status, body.as_deref()),
                expected,
                "status={status} body={body:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_error_body_without_auto_deadline_keeps_status() {
        let stalled = ProxyResponse::streamed(
            StatusCode::SERVICE_UNAVAILABLE,
            HeaderMap::new(),
            futures::stream::pending::<Result<Bytes, std::io::Error>>(),
        );
        let err = tokio::time::timeout(Duration::from_secs(11), upstream_error(stalled, None))
            .await
            .expect("error details must not block failover")
            .unwrap();
        assert!(matches!(
            err,
            ProxyError::UpstreamError {
                status: 503,
                body: None
            }
        ));
    }

    #[tokio::test]
    async fn upstream_error_respects_auto_deadline_on_stalled_body() {
        let stalled = ProxyResponse::streamed(
            StatusCode::UNAUTHORIZED,
            HeaderMap::new(),
            futures::stream::pending::<Result<Bytes, std::io::Error>>(),
        );
        let deadline = tokio::time::Instant::now() + Duration::from_millis(10);
        let err = upstream_error(stalled, Some(deadline))
            .await
            .expect_err("stalled error body must time out at deadline");
        assert!(matches!(err, ProxyError::Timeout(_)), "{err:?}");
    }

    #[tokio::test]
    async fn does_not_retry_when_the_optional_param_error_is_a_value_error() {
        for (temperature, code, message) in [
            (2.0, Some("invalid_value"), "temperature must be <= 1.0"),
            (
                0.2,
                Some("unsupported_value"),
                "'temperature' does not support 0.2 with this model",
            ),
            (
                2.0,
                None,
                "Unsupported parameter value: temperature must be between 0 and 1",
            ),
        ] {
            let mut error_obj = json!({
                "type": "invalid_request_error",
                "param": "temperature",
                "message": message
            });
            if let Some(code) = code {
                error_obj["code"] = json!(code);
            }
            let upstream = upstream(vec![(400, json!({ "error": error_obj }))]).await;
            let provider = responses_provider(&upstream);
            let forwarder = forwarder(1, "p-responses");

            let error = send(
                &forwarder,
                vec![provider],
                json!({
                    "model": "claude-sonnet-4-5",
                    "max_tokens": 16,
                    "temperature": temperature,
                    "messages": [{ "role": "user", "content": "hi" }]
                }),
            )
            .await
            .err()
            .expect("value errors must be surfaced without retry");

            assert!(
                matches!(error.error, ProxyError::UpstreamError { status: 400, .. }),
                "{code:?}: {:?}",
                error.error
            );
            assert_eq!(upstream.requests.lock().await.len(), 1, "{code:?}");
        }
    }

    const SIGNATURE_ERROR: &str = "messages.1.content.0: Invalid `signature` in `thinking` block";
    const BUDGET_ERROR: &str =
        "thinking.budget_tokens: Input should be greater than or equal to 1024";

    fn plain_body() -> Value {
        json!({
            "model": "claude-sonnet-4-5",
            "max_tokens": 1000,
            "messages": [{ "role": "user", "content": "hi" }]
        })
    }

    fn body_with_thinking_signature() -> Value {
        json!({
            "model": "claude-sonnet-4-5",
            "max_tokens": 1000,
            "messages": [
                { "role": "user", "content": "hi" },
                { "role": "assistant", "content": [
                    { "type": "thinking", "thinking": "t", "signature": "sig" },
                    { "type": "text", "text": "a" }
                ]},
                { "role": "user", "content": "again" }
            ]
        })
    }

    fn body_with_thinking(thinking: Value) -> Value {
        let mut body = plain_body();
        body["thinking"] = thinking;
        body
    }

    #[derive(Debug, PartialEq)]
    struct Books {
        total: u64,
        success: u64,
        failed: u64,
        success_rate: f32,
        failover_count: u64,
        last_error: Option<String>,
        /// 最后一次尝试的是哪家（`ProxyStatus.current_provider_id`）。
        attempting: Option<String>,
        /// 「正在使用」（`current_providers`），只在成功时写。
        in_use: Option<String>,
    }

    async fn books(forwarder: &RequestForwarder) -> Books {
        let status = forwarder.status.read().await;
        Books {
            total: status.total_requests,
            success: status.success_requests,
            failed: status.failed_requests,
            success_rate: status.success_rate,
            failover_count: status.failover_count,
            last_error: status.last_error.clone(),
            attempting: status.current_provider_id.clone(),
            in_use: forwarder
                .current_providers
                .read()
                .await
                .get("claude")
                .map(|(id, _)| id.clone()),
        }
    }

    /// 熔断器记下的 (总数, 失败数)；从没建过熔断器时为 `None`。成功是异步记的，等它落下。
    async fn breaker(forwarder: &RequestForwarder, provider_id: &str) -> Option<(u32, u32)> {
        for _ in 0..200 {
            if let Some(stats) = forwarder
                .router
                .get_circuit_breaker_stats(provider_id, &AppType::Claude)
                .await
            {
                if stats.total_requests > 0 {
                    return Some((stats.total_requests, stats.failed_requests));
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        forwarder
            .router
            .get_circuit_breaker_stats(provider_id, &AppType::Claude)
            .await
            .map(|stats| (stats.total_requests, stats.failed_requests))
    }

    fn expect_err(result: Result<ForwardResult, ForwardError>) -> ForwardError {
        match result {
            Ok(_) => panic!("expected the request to fail"),
            Err(err) => err,
        }
    }

    #[tokio::test]
    async fn success_on_the_first_provider() {
        let up = upstream(vec![ok()]).await;
        let fwd = forwarder(1, "p1");

        let result = send(&fwd, vec![provider("p1", &up)], plain_body()).await;

        assert_eq!(result.ok().map(|r| r.provider.id), Some("p1".into()));
        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 1,
                failed: 0,
                success_rate: 100.0,
                failover_count: 0,
                last_error: None,
                attempting: Some("p1".into()),
                in_use: Some("p1".into()),
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, Some((1, 0)));
    }

    #[tokio::test]
    async fn ordinary_errors_replay_only_when_trying_another_provider() {
        for app_type in [AppType::Claude, AppType::Codex] {
            for status in [401, 429, 500, 502, 503] {
                for failover in [false, true] {
                    let failed = upstream(vec![error(status, "ordinary upstream failure")]).await;
                    let healthy = upstream(vec![ok()]).await;
                    let fwd = forwarder(2, "p1");
                    let mut providers = vec![provider("p1", &failed)];
                    if failover {
                        providers.push(provider("p2", &healthy));
                    }
                    let endpoint = if matches!(app_type, AppType::Codex) {
                        for (provider, up) in providers.iter_mut().zip([&failed, &healthy]) {
                            provider.settings_config = json!({
                                "auth": {"OPENAI_API_KEY": "sk-test"},
                                "config": format!("model_provider = \"custom\"\n[model_providers.custom]\nbase_url = \"{}\"\nwire_api = \"responses\"\n", up.base_url)
                            });
                        }
                        "/responses"
                    } else {
                        "/v1/messages"
                    };
                    let mut request = plain_body();
                    request["messages"][0]["content"] = json!("x".repeat(1024 * 1024));
                    let body = wire_body(request);
                    let replay_count = body.replay_count.clone();
                    let result = fwd
                        .forward_with_retry(
                            &app_type,
                            http::Method::POST,
                            endpoint,
                            body,
                            HeaderMap::new(),
                            Extensions::new(),
                            &providers,
                        )
                        .await;

                    assert_eq!(result.is_ok(), failover, "{app_type:?}: {status}");
                    assert_eq!(
                        replay_count.load(std::sync::atomic::Ordering::Relaxed),
                        usize::from(failover),
                        "{app_type:?}: {status}, failover={failover}"
                    );
                    assert_eq!(failed.requests.lock().await.len(), 1);
                    assert_eq!(healthy.requests.lock().await.len(), usize::from(failover));
                }
            }
        }
    }

    #[tokio::test]
    async fn overlapping_rectifier_checks_share_one_replay() {
        // Signature matching sees "invalid request" but cannot modify this body;
        // budget rectification then uses the same prepared replay and succeeds.
        let up = upstream(vec![
            error(400, &format!("Invalid request: {BUDGET_ERROR}")),
            ok(),
        ])
        .await;
        let fwd = forwarder(1, "p1");
        let body = wire_body(plain_body());
        let replay_count = body.replay_count.clone();
        let result = fwd
            .forward_with_retry(
                &AppType::Claude,
                http::Method::POST,
                "/v1/messages",
                body,
                HeaderMap::new(),
                Extensions::new(),
                &[provider("p1", &up)],
            )
            .await;
        assert!(result.is_ok());
        assert_eq!(replay_count.load(std::sync::atomic::Ordering::Relaxed), 1);
        let requests = up.requests.lock().await;
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1]["thinking"]["budget_tokens"], 32000);
    }

    #[tokio::test]
    async fn timeout_replays_only_for_failover() {
        let slow_url = serve_upstream(axum::Router::new().fallback(|| async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            StatusCode::OK
        }))
        .await;
        let slow = Upstream {
            base_url: slow_url,
            requests: Arc::new(Mutex::new(Vec::new())),
        };
        for failover in [false, true] {
            let healthy = upstream(vec![ok()]).await;
            let mut fwd = forwarder(2, "p1");
            fwd.non_streaming_timeout = Duration::from_millis(250);
            let mut providers = vec![provider("p1", &slow)];
            if failover {
                providers.push(provider("p2", &healthy));
            }
            let body = wire_body(plain_body());
            let replay_count = body.replay_count.clone();
            let result = fwd
                .forward_with_retry(
                    &AppType::Claude,
                    http::Method::POST,
                    "/v1/messages",
                    body,
                    HeaderMap::new(),
                    Extensions::new(),
                    &providers,
                )
                .await;
            if failover {
                assert!(result.is_ok());
            } else {
                assert!(matches!(expect_err(result).error, ProxyError::Timeout(_)));
            }
            assert_eq!(
                replay_count.load(std::sync::atomic::Ordering::Relaxed),
                usize::from(failover)
            );
        }
    }

    #[tokio::test]
    async fn failover_to_the_second_provider_counts_a_switch() {
        let up1 = upstream(vec![error(500, "boom")]).await;
        let up2 = upstream(vec![ok()]).await;
        let fwd = forwarder(2, "p1");

        let result = send(
            &fwd,
            vec![provider("p1", &up1), provider("p2", &up2)],
            plain_body(),
        )
        .await;

        assert_eq!(result.ok().map(|r| r.provider.id), Some("p2".into()));
        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 1,
                failed: 0,
                success_rate: 100.0,
                failover_count: 1,
                last_error: None,
                attempting: Some("p2".into()),
                in_use: Some("p2".into()),
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, Some((1, 1)));
        assert_eq!(breaker(&fwd, "p2").await, Some((1, 0)));
    }

    /// 原生 Anthropic 供应商走 hyper 发送；第一家 500 后换第二家重发，两次发送都经过过滤，
    /// 第二家的本地 body 覆写注入的内容也过滤。工具结果跟随子开关（关闭）原样保留。
    #[tokio::test]
    async fn privacy_filter_runs_on_every_attempt_over_hyper() {
        let up1 = upstream(vec![error(500, "boom")]).await;
        let up2 = upstream(vec![ok()]).await;
        let first_provider = provider("p1", &up1);
        for format in [None, Some("anthropic")] {
            assert!(should_preserve_exact_header_case(
                "Claude",
                &first_provider,
                format,
                false
            ));
        }
        let mut second_provider = provider("p2", &up2);
        second_provider.meta = Some(crate::provider::ProviderMeta {
            local_proxy_request_overrides: Some(crate::provider::LocalProxyRequestOverrides {
                headers: Default::default(),
                body: Some(json!({ "system": "我的密码是 Hunter2xyz" })),
            }),
            ..Default::default()
        });
        let fwd = forwarder(2, "p1").privacy_filter(PrivacyFilterConfig {
            enabled: true,
            filter_tool_results: false,
            ..Default::default()
        });
        let body = json!({
            "model": "claude-sonnet-4-5",
            "max_tokens": 1000,
            "messages": [
                { "role": "user", "content": "邮箱 alice@example.com" },
                { "role": "assistant", "content": [
                    { "type": "tool_use", "id": "t1", "name": "read", "input": {} }
                ]},
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "t1", "content": "password: Hunter2xyz" },
                    { "type": "text", "text": "password = Qwer1234" }
                ]}
            ]
        });

        let result = send(&fwd, vec![first_provider, second_provider], body).await;
        assert_eq!(result.ok().map(|r| r.provider.id), Some("p2".into()));

        assert_eq!(up1.requests.lock().await.len(), 1);
        assert_eq!(up2.requests.lock().await.len(), 1);
        let first = up1.requests.lock().await.pop().expect("first attempt");
        let second = up2.requests.lock().await.pop().expect("second attempt");
        for (attempt, sent) in [("p1", &first), ("p2", &second)] {
            let text = sent.to_string();
            assert!(!text.contains("alice@example.com"), "{attempt}: {text}");
            assert!(!text.contains("Qwer1234"), "{attempt}: {text}");
            assert!(
                sent["messages"][0].to_string().contains("邮箱 ["),
                "{attempt}: {text}"
            );
            assert_eq!(
                sent["messages"].as_array().map(Vec::len),
                Some(3),
                "{attempt}"
            );
            assert_eq!(sent["messages"][1]["content"][0]["id"], "t1", "{attempt}");
            assert_eq!(
                sent["messages"][2]["content"][0]["tool_use_id"], "t1",
                "{attempt}"
            );
            let user_text = &sent["messages"][2]["content"][1];
            assert_eq!(user_text["type"], "text", "{attempt}: {text}");
            assert!(
                user_text["text"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("password = [")),
                "{attempt}: {text}"
            );
            assert!(
                sent["messages"][2]["content"][0]
                    .to_string()
                    .contains("password: Hunter2xyz"),
                "{attempt}: tool result should be kept: {text}"
            );
        }
        assert!(first.get("system").is_none(), "{first}");
        let system = second["system"].to_string();
        assert!(system.contains("我的密码是 ["), "{system}");
        assert!(!system.contains("Hunter2xyz"), "{system}");
    }

    #[tokio::test]
    async fn non_retryable_error_is_neutral_for_the_breaker() {
        let up = upstream(vec![error(400, "bad request")]).await;
        let fwd = forwarder(1, "p1");

        let err = expect_err(send(&fwd, vec![provider("p1", &up)], plain_body()).await);

        assert_eq!(err.provider.map(|p| p.id), Some("p1".into()));
        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 0,
                failed: 1,
                success_rate: 0.0,
                failover_count: 0,
                last_error: Some(err.error.to_string()),
                attempting: Some("p1".into()),
                in_use: None,
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, None);
    }

    /// 失败时带出映射后的上游模型名，错误日志才不会把客户端别名（claude-haiku-*）
    /// 记成「调了没配置的模型」。429 走中性失败、500 走全部失败两条出口。
    #[tokio::test]
    async fn failed_request_reports_the_mapped_upstream_model() {
        for status in [429, 500] {
            let up = upstream(vec![error(status, "upstream failed")]).await;
            let fwd = forwarder(1, "p1");
            let mut mapped = provider("p1", &up);
            mapped.settings_config["env"]["ANTHROPIC_DEFAULT_HAIKU_MODEL"] = json!("grok-4.7");
            let mut body = plain_body();
            body["model"] = json!("claude-haiku-4-5-20251001");

            let err = expect_err(send(&fwd, vec![mapped], body).await);

            assert_eq!(
                err.outbound_model.as_deref(),
                Some("grok-4.7"),
                "status {status}"
            );
        }
    }

    #[tokio::test]
    async fn every_provider_failing_records_each_failure() {
        let up1 = upstream(vec![error(500, "boom")]).await;
        let up2 = upstream(vec![error(503, "busy")]).await;
        let fwd = forwarder(2, "p1");

        let err = expect_err(
            send(
                &fwd,
                vec![provider("p1", &up1), provider("p2", &up2)],
                plain_body(),
            )
            .await,
        );

        assert_eq!(err.provider.map(|p| p.id), Some("p2".into()));
        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 0,
                failed: 1,
                success_rate: 0.0,
                failover_count: 0,
                last_error: Some("所有供应商都失败".into()),
                attempting: Some("p2".into()),
                in_use: None,
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, Some((1, 1)));
        assert_eq!(breaker(&fwd, "p2").await, Some((1, 1)));
    }

    #[tokio::test]
    async fn repeated_classifier_errors_stop_main_requests_before_any_upstream_call() {
        let up = upstream(vec![ok()]).await;
        let fwd = forwarder(2, "p1");
        let mut body = plain_body();
        body["tools"] = json!([{"name":"Bash","input_schema":{"type":"object"}}]);
        for n in 0..3 {
            body["messages"].as_array_mut().unwrap().extend([
                json!({"role":"assistant","content":[{"type":"tool_use","id":format!("tool_{n}"),"name":"Bash","input":{}}]}),
                json!({"role":"user","content":[{"type":"tool_result","tool_use_id":format!("tool_{n}"),"is_error":true,"content":"claude-opus-5[1m] is temporarily unavailable, so auto mode cannot determine the safety of Bash right now."}]}),
            ]);
        }
        for _ in 0..10 {
            let err = expect_err(send(&fwd, vec![provider("p1", &up)], body.clone()).await);
            assert!(matches!(err.error, ProxyError::InvalidRequest(_)));
        }
        assert_eq!(up.requests.lock().await.len(), 0);
        for _ in 0..100 {
            if fwd.status.read().await.active_connections == 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(fwd.status.read().await.active_connections, 0);
        body["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"role":"user","content":"I fixed the mapping; continue."}));
        send(&fwd, vec![provider("p1", &up)], body)
            .await
            .map_err(|e| e.error)
            .expect("new user turn resumes");
        assert_eq!(up.requests.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn open_breakers_reject_every_provider_without_sending() {
        let up1 = upstream(vec![]).await;
        let up2 = upstream(vec![]).await;
        let fwd = forwarder(2, "p1");
        for id in ["p1", "p2"] {
            for _ in 0..20 {
                let _ = fwd
                    .router
                    .record_result(id, &AppType::Claude, false, false, Some("seed".into()))
                    .await;
            }
        }

        let err = expect_err(
            send(
                &fwd,
                vec![provider("p1", &up1), provider("p2", &up2)],
                plain_body(),
            )
            .await,
        );

        assert!(matches!(err.error, ProxyError::NoAvailableProvider));
        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 0,
                failed: 1,
                success_rate: 0.0,
                failover_count: 0,
                last_error: Some("所有供应商暂时不可用（熔断器限制）".into()),
                attempting: None,
                in_use: None,
            }
        );
        assert!(up1.requests.lock().await.is_empty());
        assert!(up2.requests.lock().await.is_empty());
    }

    #[tokio::test]
    async fn signature_rectifier_retry_uses_normal_failover_policy() {
        for (status, should_retry) in [(429, true), (502, true), (400, false)] {
            let up1 = upstream(vec![
                error(400, SIGNATURE_ERROR),
                error(status, "retry failed"),
            ])
            .await;
            let up2 = upstream(vec![ok()]).await;
            let fwd = forwarder(2, "p1");
            let result = send(
                &fwd,
                vec![provider("p1", &up1), provider("p2", &up2)],
                body_with_thinking_signature(),
            )
            .await;
            assert_eq!(up1.requests.lock().await.len(), 2);
            assert_eq!(
                up2.requests.lock().await.len(),
                usize::from(should_retry),
                "{status}"
            );
            assert_eq!(result.is_ok(), should_retry, "{status}");
        }
    }

    #[tokio::test]
    async fn signature_rectifier_retry_success() {
        let up = upstream(vec![error(400, SIGNATURE_ERROR), ok()]).await;
        let fwd = forwarder(1, "p1");

        let result = send(
            &fwd,
            vec![provider("p1", &up)],
            body_with_thinking_signature(),
        )
        .await;

        assert!(result.is_ok());
        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 1,
                failed: 0,
                success_rate: 100.0,
                failover_count: 0,
                last_error: None,
                attempting: Some("p1".into()),
                in_use: Some("p1".into()),
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, Some((1, 0)));
        let requests = up.requests.lock().await;
        assert_eq!(requests.len(), 2);
        assert!(!requests[1].to_string().contains("\"signature\""));
    }

    #[tokio::test]
    async fn signature_rectifier_retry_client_error_is_neutral() {
        let up = upstream(vec![error(400, SIGNATURE_ERROR), error(400, "still bad")]).await;
        let fwd = forwarder(1, "p1");

        let err = expect_err(
            send(
                &fwd,
                vec![provider("p1", &up)],
                body_with_thinking_signature(),
            )
            .await,
        );

        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 0,
                failed: 1,
                success_rate: 0.0,
                failover_count: 0,
                last_error: Some(err.error.to_string()),
                attempting: Some("p1".into()),
                in_use: None,
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, None);
        assert_eq!(up.requests.lock().await.len(), 2);
    }

    #[tokio::test]
    async fn signature_rectifier_retry_provider_error_counts_against_the_breaker() {
        let up = upstream(vec![error(400, SIGNATURE_ERROR), error(502, "gateway")]).await;
        let fwd = forwarder(1, "p1");

        let err = expect_err(
            send(
                &fwd,
                vec![provider("p1", &up)],
                body_with_thinking_signature(),
            )
            .await,
        );

        assert_eq!(err.provider.map(|p| p.id), Some("p1".into()));
        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 0,
                failed: 1,
                success_rate: 0.0,
                failover_count: 0,
                last_error: Some("所有供应商都失败".into()),
                attempting: Some("p1".into()),
                in_use: None,
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, Some((1, 1)));
        assert_eq!(up.requests.lock().await.len(), 2);
    }

    #[tokio::test]
    async fn signature_error_without_anything_to_rectify_is_neutral() {
        let up = upstream(vec![error(400, SIGNATURE_ERROR)]).await;
        let fwd = forwarder(1, "p1");

        let err = expect_err(send(&fwd, vec![provider("p1", &up)], plain_body()).await);

        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 0,
                failed: 1,
                success_rate: 0.0,
                failover_count: 0,
                last_error: Some(err.error.to_string()),
                attempting: Some("p1".into()),
                in_use: None,
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, None);
        assert_eq!(up.requests.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn budget_rectifier_retry_success() {
        let up = upstream(vec![error(400, BUDGET_ERROR), ok()]).await;
        let fwd = forwarder(1, "p1");

        let result = send(
            &fwd,
            vec![provider("p1", &up)],
            body_with_thinking(json!({ "type": "enabled", "budget_tokens": 500 })),
        )
        .await;

        assert!(result.is_ok());
        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 1,
                failed: 0,
                success_rate: 100.0,
                failover_count: 0,
                last_error: None,
                attempting: Some("p1".into()),
                in_use: Some("p1".into()),
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, Some((1, 0)));
        let requests = up.requests.lock().await;
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1]["thinking"]["budget_tokens"], 32000);
    }

    const DISABLED_ERROR: &str = r#"invalid params, model "MiniMax-M3.1-Flash" requires adaptive thinking; thinking.type="disabled" (including reasoning.effort=none) is not allowed (2013)"#;

    async fn assert_thinking_disabled_rejection_retries(app_type: AppType, message: &str) {
        let up = upstream(vec![error(400, message), ok()]).await;
        let fwd = forwarder(1, "p1");

        let result = send_as(
            &app_type,
            &fwd,
            vec![provider("p1", &up)],
            body_with_thinking(json!({ "type": "disabled" })),
        )
        .await;

        assert!(result.is_ok());
        if app_type == AppType::Claude {
            // 熔断记录只按 claude 查（Claude Desktop 没有故障转移队列）
            assert_eq!(breaker(&fwd, "p1").await, Some((1, 0)));
        }
        let requests = up.requests.lock().await;
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["thinking"]["type"], "disabled");
        let mut expected = requests[0].clone();
        expected.as_object_mut().unwrap().remove("thinking");
        assert_eq!(requests[1], expected);
    }

    #[tokio::test]
    async fn thinking_disabled_rejection_retries_without_thinking() {
        // Issue #8887：auto mode 分类器带 thinking disabled，MiniMax-M3.1-Flash 拒绝
        assert_thinking_disabled_rejection_retries(AppType::Claude, DISABLED_ERROR).await;
    }

    #[tokio::test]
    async fn thinking_disabled_rejection_retries_on_claude_desktop_route() {
        // Issue #9671：Claude Desktop 路由（/claude-desktop）同样整流
        assert_thinking_disabled_rejection_retries(AppType::ClaudeDesktop, DISABLED_ERROR).await;
    }

    const SONNET_ADAPTIVE_ERROR: &str = "claude-sonnet-5-5 requires adaptive thinking or thinking.type=between_tools; omit thinking or use one of those modes";

    #[tokio::test]
    async fn thinking_disabled_retries_on_adaptive_required_errors_on_claude_desktop() {
        for message in [
            "claude-opus-5-5 requires adaptive thinking; omit thinking or use thinking.type=adaptive and output_config.effort",
            SONNET_ADAPTIVE_ERROR,
        ] {
            assert_thinking_disabled_rejection_retries(AppType::ClaudeDesktop, message).await;
        }
    }

    #[tokio::test]
    async fn thinking_disabled_rejection_without_disabled_thinking_is_not_retried() {
        let up = upstream(vec![error(400, SONNET_ADAPTIVE_ERROR), ok()]).await;
        let fwd = forwarder(1, "p1");

        let result = send(
            &fwd,
            vec![provider("p1", &up)],
            body_with_thinking(json!({ "type": "adaptive" })),
        )
        .await;

        // 不是 disabled：没有可整流的内容，原样报错、不重试
        assert!(result.is_err());
        assert_eq!(up.requests.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn budget_error_without_anything_to_rectify_is_neutral() {
        let up = upstream(vec![error(400, BUDGET_ERROR)]).await;
        let fwd = forwarder(1, "p1");

        let err = expect_err(
            send(
                &fwd,
                vec![provider("p1", &up)],
                body_with_thinking(json!({ "type": "adaptive" })),
            )
            .await,
        );

        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 0,
                failed: 1,
                success_rate: 0.0,
                failover_count: 0,
                last_error: Some(err.error.to_string()),
                attempting: Some("p1".into()),
                in_use: None,
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, None);
        assert_eq!(up.requests.lock().await.len(), 1);
    }

    #[tokio::test]
    async fn media_retry_success_on_the_second_provider_counts_a_switch() {
        let up1 = upstream(vec![error(500, "boom")]).await;
        let up2 = upstream(vec![error(400, "Model only supports text input"), ok()]).await;
        let fwd = forwarder(2, "p1");

        let result = send(
            &fwd,
            vec![provider("p1", &up1), provider("p2", &up2)],
            body_with_image("claude-sonnet-4-5"),
        )
        .await;

        assert_eq!(result.ok().map(|r| r.provider.id), Some("p2".into()));
        assert_eq!(
            books(&fwd).await,
            Books {
                total: 1,
                success: 1,
                failed: 0,
                success_rate: 100.0,
                failover_count: 1,
                last_error: None,
                attempting: Some("p2".into()),
                in_use: Some("p2".into()),
            }
        );
        assert_eq!(breaker(&fwd, "p1").await, Some((1, 1)));
        assert_eq!(breaker(&fwd, "p2").await, Some((1, 0)));
        let requests = up2.requests.lock().await;
        assert_eq!(requests.len(), 2);
        assert!(requests[1]
            .to_string()
            .contains(crate::proxy::media_sanitizer::UNSUPPORTED_IMAGE_MARKER));
    }

    // ---- Stack 模型：不读也不写任何路由状态 ----

    fn untouched() -> Books {
        Books {
            total: 0,
            success: 0,
            failed: 0,
            success_rate: 0.0,
            failover_count: 0,
            last_error: None,
            attempting: None,
            in_use: None,
        }
    }

    /// 熔断器从没为这家建过记录（成功是异步记的，给它时间落下）。
    async fn breaker_untouched(forwarder: &RequestForwarder, provider_id: &str) -> bool {
        tokio::time::sleep(Duration::from_millis(50)).await;
        forwarder
            .router
            .get_circuit_breaker_stats(provider_id, &AppType::Claude)
            .await
            .is_none()
    }

    fn stack_forwarder() -> RequestForwarder {
        // 请求开始时的「当前供应商」是别家：普通请求成功后会记一次故障转移并切路由。
        forwarder(4, "route").stack_request(true)
    }

    #[tokio::test]
    async fn stacked_requests_leave_every_routing_state_alone() {
        for script in [
            vec![ok()],
            vec![error(503, "overloaded")],
            vec![error(400, "bad request")],
        ] {
            let status = script[0].0;
            let up = upstream(script).await;
            let fwd = stack_forwarder();

            let result = send(&fwd, vec![provider("kimi", &up)], plain_body()).await;

            assert_eq!(result.is_ok(), status == 200, "{status}");
            if let Ok(result) = &result {
                assert!(result.connection_guard.is_none(), "no active connection");
            }
            assert_eq!(books(&fwd).await, untouched(), "{status}");
            assert_eq!(fwd.status.read().await.active_connections, 0);
            assert!(breaker_untouched(&fwd, "kimi").await, "{status}");
            assert_eq!(up.requests.lock().await.len(), 1, "{status}");
        }
    }

    // Prepare against the real gateway host, then send through the normal mapping and
    // override pipeline with just the destination redirected to the local recorder.
    async fn capture_opencode_request(
        fwd: &RequestForwarder,
        mut card: Provider,
        mut body: Value,
    ) -> Value {
        let up = upstream(vec![ok()]).await;
        let mut local = card.clone();
        local.settings_config["env"]["ANTHROPIC_BASE_URL"] = json!(up.base_url);
        card.settings_config["env"]["ANTHROPIC_BASE_URL"] = json!("https://opencode.ai/zen/go");
        let attempt = Attempt {
            app_type: &AppType::Claude,
            method: &http::Method::POST,
            provider: &card,
            provider_proxy: None,
            endpoint: "/v1/messages",
            headers: &HeaderMap::new(),
            extensions: &Extensions::new(),
            adapter: &ClaudeAdapter::new(),
        };
        fwd.prepare_provider_body(&mut body, &attempt);
        fwd.forward(
            &Attempt {
                provider: &local,
                ..attempt
            },
            body,
            None,
            &mut None,
        )
        .await
        .expect("sent");
        let mut requests = up.requests.lock().await;
        requests.pop().expect("recorded request")
    }

    #[tokio::test]
    async fn opencode_classifier_leaves_ordinary_xml_requests_unchanged() {
        let fwd = forwarder(1, "provider-1");
        let card = provider_with_settings(json!({"env": {"ANTHROPIC_AUTH_TOKEN": "sk-test"}}));
        let xml = json!({
            "model": "deepseek-v4.1-flash", "max_tokens": 2048, "stop_sequences": ["</block>"],
            "messages": [{"role": "user", "content": "Proofread <block>no</block> and <block>yes</block>."}]
        });
        let mut translation = xml.clone();
        translation["output_config"] = json!({"effort": "high"});
        translation["stop_sequences"] = json!(["</block>", "</translation>"]);
        let mut same_budget = xml.clone();
        same_budget["max_tokens"] = json!(2112);
        for body in [xml, translation, same_budget] {
            let sent = capture_opencode_request(&fwd, card.clone(), body.clone()).await;
            assert_eq!(sent, body);
        }
    }

    #[tokio::test]
    async fn opencode_classifier_uses_final_model_override_on_both_routes() {
        let deepseek = "deepseek-v4.1-flash";
        let sonnet = "claude-sonnet-5-5";
        for stack in [false, true] {
            let fwd = forwarder(1, "provider-1").stack_request(stack);
            for (mapped, target) in [(deepseek, sonnet), (sonnet, deepseek)] {
                let mut card = provider_with_settings(json!({"env": {
                    "ANTHROPIC_AUTH_TOKEN": "sk-test", "ANTHROPIC_MODEL": mapped
                }}));
                card.meta = Some(crate::provider::ProviderMeta {
                    local_proxy_request_overrides: Some(LocalProxyRequestOverrides {
                        headers: Default::default(),
                        body: Some(json!({"model": target})),
                    }),
                    ..Default::default()
                });
                let mut body = opencode_classifier_body();
                body["model"] = json!(if stack { mapped } else { "claude-sonnet-4-6" });
                let sent = capture_opencode_request(&fwd, card, body).await;
                let mut expected = opencode_classifier_body();
                expected["model"] = json!(target);
                if target == deepseek {
                    expected["thinking"] = json!({"type": "disabled"});
                }
                assert_eq!(sent, expected, "stack={stack}, target={target}");
            }
        }
    }

    #[tokio::test]
    async fn stacked_requests_keep_their_model() {
        let up = upstream(vec![ok(), ok()]).await;
        let mut kimi = provider("kimi", &up);
        kimi.settings_config["env"]["ANTHROPIC_MODEL"] = json!("kimi-k2");
        let mut body = plain_body();
        body["model"] = json!("kimi-k3");

        // 对照：普通请求按角色映射成行里配置的模型。
        send(&forwarder(1, "kimi"), vec![kimi.clone()], body.clone())
            .await
            .map_err(|e| e.error)
            .expect("routed");
        send(&stack_forwarder(), vec![kimi], body)
            .await
            .map_err(|e| e.error)
            .expect("stack mode");

        let requests = up.requests.lock().await;
        assert_eq!(requests[0]["model"], "kimi-k2");
        assert_eq!(requests[1]["model"], "kimi-k3");
    }

    #[tokio::test]
    async fn claude_desktop_stacked_requests_skip_the_mapping_table() {
        let up = upstream(vec![ok(), ok()]).await;
        let mut kimi = provider("kimi", &up);
        kimi.meta = Some(crate::provider::ProviderMeta {
            claude_desktop_model_routes: [(
                "claude-sonnet-5".to_string(),
                crate::provider::ClaudeDesktopModelRoute {
                    model: "kimi-k2".to_string(),
                    label_override: None,
                    supports_1m: None,
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        });
        let send_desktop = |fwd: RequestForwarder, model: &'static str| {
            let kimi = kimi.clone();
            async move {
                let mut body = plain_body();
                body["model"] = json!(model);
                fwd.forward_with_retry(
                    &AppType::ClaudeDesktop,
                    http::Method::POST,
                    "/v1/messages",
                    wire_body(body.clone()),
                    HeaderMap::new(),
                    Extensions::new(),
                    &[kimi],
                )
                .await
                .map_err(|e| e.error)
            }
        };

        // 对照：路由请求按映射表换成上游名；聚合请求体里已经是上游名，映射表里没有它也照发。
        send_desktop(forwarder(1, "kimi"), "claude-sonnet-5")
            .await
            .expect("routed");
        send_desktop(stack_forwarder(), "kimi-k3")
            .await
            .expect("stack mode");

        let requests = up.requests.lock().await;
        assert_eq!(requests[0]["model"], "kimi-k2");
        assert_eq!(requests[1]["model"], "kimi-k3");
    }

    /// Claude Desktop 的路由和聚合请求都应用供应商的 body 覆写，直连卡也一样（#10358）。
    #[tokio::test]
    async fn claude_desktop_requests_apply_local_body_overrides() {
        use crate::provider::{
            ClaudeDesktopMode, ClaudeDesktopModelRoute, LocalProxyRequestOverrides, ProviderMeta,
        };

        for (mode, upstream_model) in [
            (ClaudeDesktopMode::Proxy, "kimi-k2"),
            (ClaudeDesktopMode::Direct, "claude-sonnet-5"),
        ] {
            let up = upstream(vec![ok(), ok()]).await;
            let mut card = provider("kimi", &up);
            card.meta = Some(ProviderMeta {
                claude_desktop_mode: Some(mode),
                claude_desktop_model_routes: [(
                    "claude-sonnet-5".to_string(),
                    ClaudeDesktopModelRoute {
                        model: upstream_model.to_string(),
                        label_override: None,
                        supports_1m: None,
                    },
                )]
                .into_iter()
                .collect(),
                local_proxy_request_overrides: Some(LocalProxyRequestOverrides {
                    headers: Default::default(),
                    body: Some(json!({ "temperature": 1, "top_p": 0.95 })),
                }),
                ..Default::default()
            });

            for (fwd, model) in [
                (forwarder(1, "kimi"), "claude-sonnet-5"),
                (stack_forwarder(), upstream_model),
            ] {
                let mut body = plain_body();
                body["model"] = json!(model);
                body["temperature"] = json!(0.3);
                fwd.forward_with_retry(
                    &AppType::ClaudeDesktop,
                    http::Method::POST,
                    "/v1/messages",
                    wire_body(body),
                    HeaderMap::new(),
                    Extensions::new(),
                    std::slice::from_ref(&card),
                )
                .await
                .map_err(|e| e.error)
                .expect("sent");
            }

            let requests = up.requests.lock().await;
            assert_eq!(requests.len(), 2);
            for sent in requests.iter() {
                assert_eq!(sent["model"], upstream_model);
                assert_eq!(sent["temperature"], 1);
                assert_eq!(sent["top_p"], 0.95);
            }
        }
    }

    #[tokio::test]
    async fn stacked_requests_stay_stacked_through_rectifier_retries() {
        let up = upstream(vec![error(400, SIGNATURE_ERROR), ok()]).await;
        let mut kimi = provider("kimi", &up);
        kimi.settings_config["env"]["ANTHROPIC_MODEL"] = json!("kimi-k2");
        let mut body = body_with_thinking_signature();
        body["model"] = json!("kimi-k3");
        let fwd = stack_forwarder();

        send(&fwd, vec![kimi], body)
            .await
            .map_err(|e| e.error)
            .expect("retried");

        let requests = up.requests.lock().await;
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1]["model"], "kimi-k3");
        assert!(!requests[1].to_string().contains("\"signature\""));
        assert_eq!(books(&fwd).await, untouched());
        assert!(breaker_untouched(&fwd, "kimi").await);
    }
}

fn wire_body(body: Value) -> ForwardBody {
    let bytes = Bytes::from(serde_json::to_vec(&body).unwrap());
    ForwardBody::from_parsed(body, bytes)
}

#[test]
fn owned_attempt_moves_history_and_replay_restores_the_resolved_model() {
    let original = json!({"model": "stack-alias", "messages": [{"role":"user", "content": "x".repeat(1024 * 1024)}]});
    let bytes = Bytes::from(serde_json::to_vec(&original).unwrap());
    let mut resolved = original.clone();
    resolved["model"] = json!("upstream-model");
    let pointer = resolved["messages"][0]["content"]
        .as_str()
        .unwrap()
        .as_ptr();
    let mut replay = ForwardBody::from_parsed(resolved, bytes);
    let mut first = replay.next().unwrap();
    assert_eq!(
        first["messages"][0]["content"].as_str().unwrap().as_ptr(),
        pointer,
        "the first attempt must take the original allocation"
    );
    first["messages"][0]["content"] = json!("rewritten for the first provider");
    first["model"] = json!("provider-specific-model");
    let retried = replay.next().unwrap();
    assert_eq!(retried["model"], "upstream-model");
    assert_eq!(retried["messages"], original["messages"]);
    let mut empty = ForwardBody::from_parsed(Value::Null, Bytes::new());
    assert_eq!(empty.next().unwrap(), Value::Null);
    assert_eq!(empty.next().unwrap(), Value::Null);
}

#[test]
fn no_op_copilot_rewrites_do_not_require_another_privacy_scan() {
    use super::super::copilot_optimizer::{
        merge_tool_results_with_changes, sanitize_orphan_tool_results_with_changes,
    };
    for body in [
        json!({"messages": [{"role":"user", "content":"hello"}, {"role":"assistant", "content":"hi"}]}),
        json!({"messages": [
            {"role": "user", "content": "Run two tools"},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "one", "name": "read", "input": {}}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "one", "content": "first result"}]},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "two", "name": "read", "input": {}}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "two", "content": "second result"}]}
        ]}),
    ] {
        let (sanitized, changed) = sanitize_orphan_tool_results_with_changes(body.clone());
        assert!(!changed);
        let (merged, changed) = merge_tool_results_with_changes(sanitized);
        assert!(!changed);
        assert_eq!(merged, body);
    }
}

/// pooled reqwest 路径遇上过期的系统代理：只有连接被拒才值得换客户端重试
mod stale_system_proxy_refusal {
    use super::super::send::is_stale_system_proxy_refusal;
    use std::sync::Arc;
    use std::time::Duration;

    /// 连接超时在 reqwest 里也是连接错误，但上游丢包不可达和系统代理无关，
    /// 重试只会把 failover 前的等待翻倍
    #[tokio::test]
    async fn connect_timeout_is_not_treated_as_stale_system_proxy() {
        // DNS 永不返回：连接阶段一直挂着，直到 connect_timeout
        struct HangingResolver;
        impl reqwest::dns::Resolve for HangingResolver {
            fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
                Box::pin(std::future::pending())
            }
        }
        let error = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(50))
            .dns_resolver(Arc::new(HangingResolver))
            .build()
            .expect("build client")
            .get("http://upstream.invalid/")
            .send()
            .await
            .expect_err("connect must time out");
        assert!(
            error.is_connect() && error.is_timeout(),
            "a connect timeout is both: {error}"
        );
        assert!(!is_stale_system_proxy_refusal(
            &error,
            "http://upstream.invalid/"
        ));

        // 连接被拒才值得换客户端重试
        let refused = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("build client")
            .get("http://127.0.0.1:1/")
            .send()
            .await
            .expect_err("port 1 refuses");
        assert!(is_stale_system_proxy_refusal(
            &refused,
            "https://api.example.com/v1"
        ));
        // 本机上游走直连客户端，与系统代理无关
        assert!(!is_stale_system_proxy_refusal(
            &refused,
            "http://127.0.0.1:1/"
        ));
    }
}

/// 系统代理在应用运行期间退出时的端到端行为
///
/// 用 `0.0.0.0` 访问本机服务：它不算本机地址（本机地址走直连客户端，碰不到这个问题），
/// Unix 上连接它会落到本机，所以整个模块只在 Unix 上编译。
#[cfg(unix)]
mod system_proxy_quit {
    use super::super::RequestForwarder;
    use super::test_forwarder;
    use crate::proxy::error::ProxyError;
    use crate::proxy::http_client::test_support::{self, SystemProxyEnv};
    use crate::proxy::http_client::{self, is_loopback_url};
    use crate::proxy::hyper_client::ProxyResponse;
    use std::time::Duration;

    fn non_loopback_url(server: &str) -> String {
        let url = format!("{}/v1/messages", server.replacen("127.0.0.1", "0.0.0.0", 1));
        assert!(!is_loopback_url(&url));
        url
    }

    async fn send(
        forwarder: &RequestForwarder,
        url: &str,
        streaming: bool,
    ) -> Result<ProxyResponse, ProxyError> {
        forwarder
            .send_upstream(
                url,
                "upstream",
                &http::Method::POST,
                http::HeaderMap::new(),
                &http::Extensions::new(),
                b"{}".to_vec(),
                streaming,
                false, // preserve_exact_header_case → pooled reqwest path
                None,
                None,
            )
            .await
    }

    /// 全局客户端还往旧代理端口连、立刻被拒。转发器要用按当前系统代理状态新建的
    /// 客户端重试一次，成功后替换全局客户端
    #[tokio::test]
    #[serial_test::serial]
    async fn retries_with_client_built_after_system_proxy_quit() {
        for streaming in [false, true] {
            let env = SystemProxyEnv::enter();
            let url = non_loopback_url(&test_support::spawn_ok_server());

            // 代理还在时构建的全局客户端固化了它，代理随后退出
            env.set(Some("http://127.0.0.1:1"));
            http_client::apply_proxy(None).expect("build global client while proxy is running");
            env.set(None);
            let generation = http_client::generation();

            let forwarder = test_forwarder(Duration::from_secs(10), Duration::from_secs(10));
            let response = send(&forwarder, &url, streaming)
                .await
                .unwrap_or_else(|error| panic!("streaming={streaming}: {error}"));
            assert_eq!(response.status().as_u16(), 200, "streaming={streaming}");

            // 重试成功后全局客户端被替换：别的调用方也直接连得上
            assert_eq!(http_client::generation(), generation.wrapping_add(1));
            let healed = http_client::get()
                .get(&url)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("global client no longer tunnels to the quit proxy");
            assert_eq!(healed.status().as_u16(), 200);
        }
    }

    /// 重试也被拒，说明连不上与系统代理无关：如实报错，不替换全局客户端
    /// （否则一个上游挂了，别的上游的连接池也跟着遭殃）
    #[tokio::test]
    #[serial_test::serial]
    async fn keeps_global_client_when_retry_is_refused_too() {
        let _env = SystemProxyEnv::enter();
        http_client::apply_proxy(None).expect("apply system proxy");
        let generation = http_client::generation();
        let forwarder = test_forwarder(Duration::from_secs(10), Duration::from_secs(10));

        // 端口 1 要 root 才能监听，连接一定被拒
        let error = send(&forwarder, "http://0.0.0.0:1/v1/messages", false)
            .await
            .err()
            .expect("upstream is down");
        assert!(
            matches!(&error, ProxyError::ForwardFailed(message) if message.starts_with("上游连接失败")),
            "unexpected error: {error:?}"
        );
        assert_eq!(http_client::generation(), generation);
    }

    /// 系统还配置着代理、只是代理进程没在监听：候选客户端照样跟着系统设置走代理，
    /// 不静默直连（用户可能靠代理做流量隔离），重试也被拒就如实报错
    #[tokio::test]
    #[serial_test::serial]
    async fn never_bypasses_system_proxy_that_is_still_configured() {
        let env = SystemProxyEnv::enter();
        let url = non_loopback_url(&test_support::spawn_ok_server());
        env.set(Some("http://127.0.0.1:1"));
        http_client::apply_proxy(None).expect("build global client behind the proxy");
        let generation = http_client::generation();
        let forwarder = test_forwarder(Duration::from_secs(10), Duration::from_secs(10));

        let error = send(&forwarder, &url, false)
            .await
            .err()
            .expect("proxy is configured but not listening");
        assert!(
            matches!(&error, ProxyError::ForwardFailed(_)),
            "request must not bypass the configured system proxy: {error:?}"
        );
        assert_eq!(http_client::generation(), generation);
    }

    /// 用户显式配置的代理不通时不绕过它：上游直连本来能通，也不该偷偷换成直连
    #[tokio::test]
    #[serial_test::serial]
    async fn never_bypasses_explicit_proxy() {
        let _env = SystemProxyEnv::enter();
        let url = non_loopback_url(&test_support::spawn_ok_server());
        http_client::apply_proxy(Some("http://127.0.0.1:1")).expect("apply explicit proxy");
        let generation = http_client::generation();
        let forwarder = test_forwarder(Duration::from_secs(10), Duration::from_secs(10));

        let error = send(&forwarder, &url, false)
            .await
            .err()
            .expect("explicit proxy is unreachable");
        assert!(
            matches!(&error, ProxyError::ForwardFailed(_)),
            "request must not bypass the explicit proxy: {error:?}"
        );
        assert_eq!(http_client::generation(), generation);
    }

    /// 全局未配置代理、但供应商配置了代理且代理不通时，同样不能触发系统代理候选重试而静默直连
    #[tokio::test]
    #[serial_test::serial]
    async fn never_bypasses_provider_proxy() {
        let _env = SystemProxyEnv::enter();
        let url = non_loopback_url(&test_support::spawn_ok_server());
        http_client::apply_proxy(None).expect("clear global proxy");
        let generation = http_client::generation();
        let forwarder = test_forwarder(Duration::from_secs(10), Duration::from_secs(10));

        // HTTP with an empty header map used to fall through to the direct
        // hyper-util client. Both transports must surface an unreachable proxy.
        let _ = rustls::crypto::ring::default_provider().install_default();
        for (proxy, preserve_case) in [
            ("socks5://127.0.0.1:1", false),
            ("http://127.0.0.1:1", true),
        ] {
            let error = forwarder
                .send_upstream(
                    &url,
                    "upstream",
                    &http::Method::POST,
                    http::HeaderMap::new(),
                    &http::Extensions::new(),
                    b"{}".to_vec(),
                    false,
                    preserve_case,
                    None,
                    Some(proxy),
                )
                .await
                .err()
                .expect("provider proxy is unreachable");
            assert!(
                matches!(&error, ProxyError::ForwardFailed(_)),
                "request must not bypass the provider proxy {proxy}: {error:?}"
            );
        }
        assert_eq!(http_client::generation(), generation);
    }
}

/// 发往 ChatGPT 官方上游的请求体 zstd 压缩与原文重发。
mod request_compression {
    use super::super::request_compression::{accepts_zstd_request, is_compression_rejection};
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct Seen {
        encoding: Option<String>,
        body: Bytes,
    }

    struct Upstream {
        url: String,
        seen: Arc<Mutex<Vec<Seen>>>,
    }

    impl Upstream {
        fn encodings(&self) -> Vec<Option<String>> {
            let seen = self.seen.lock().unwrap();
            seen.iter().map(|seen| seen.encoding.clone()).collect()
        }
    }

    /// 按顺序回 `script` 里的响应，用完后一律回 200。
    async fn upstream(script: Vec<(u16, Value)>) -> Upstream {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(VecDeque::from(script)));
        let app = {
            let seen = seen.clone();
            axum::Router::new()
                .fallback(move |headers: HeaderMap, body: Bytes| {
                    seen.lock().unwrap().push(Seen {
                        encoding: get_content_encoding(&headers),
                        body,
                    });
                    let (status, reply) = script
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or((200, json!({ "id": "r1" })));
                    async move {
                        (
                            StatusCode::from_u16(status).unwrap(),
                            [(http::header::CONTENT_TYPE, "application/json")],
                            reply.to_string(),
                        )
                    }
                })
                .layer(axum::extract::DefaultBodyLimit::disable())
        };
        Upstream {
            url: format!("{}/backend-api/codex/responses", serve_upstream(app).await),
            seen,
        }
    }

    fn forwarder(session: Option<&str>) -> RequestForwarder {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut forwarder = test_forwarder(Duration::from_secs(5), Duration::from_secs(5));
        if let Some(session) = session {
            forwarder.session_id = session.to_string();
            forwarder.session_client_provided = true;
        }
        forwarder
    }

    fn body(len: usize) -> Vec<u8> {
        let text: String = (0..)
            .map(|n: u32| format!("line {n}\n"))
            .take(len / 8)
            .collect();
        serde_json::to_vec(&json!({ "input": text })).unwrap()
    }

    async fn send_with(
        forwarder: &RequestForwarder,
        upstream: &Upstream,
        compress: bool,
        headers: HeaderMap,
        body: Vec<u8>,
    ) -> ProxyResponse {
        forwarder
            .send_maybe_compressed(
                compress,
                &upstream.url,
                "upstream",
                &http::Method::POST,
                headers,
                &Extensions::new(),
                body,
                true,
                false,
                None,
                None,
            )
            .await
            .expect("send")
    }

    async fn send(
        forwarder: &RequestForwarder,
        upstream: &Upstream,
        body: Vec<u8>,
    ) -> ProxyResponse {
        send_with(forwarder, upstream, true, HeaderMap::new(), body).await
    }

    fn zstd() -> Option<String> {
        Some("zstd".to_string())
    }

    fn bad_request() -> (u16, Value) {
        (400, json!({ "detail": "Bad Request" }))
    }

    #[test]
    fn only_the_chatgpt_responses_endpoint_is_compressed() {
        for url in [
            "https://chatgpt.com/backend-api/codex/responses",
            "https://chatgpt.com/backend-api/codex/responses?client_version=0.179.0",
        ] {
            assert!(accepts_zstd_request(url), "{url}");
        }
        for url in [
            "https://chatgpt.com/backend-api/codex/responses/compact",
            "https://chatgpt.com/backend-api/codex/images/generations",
            "https://chatgpt.com/backend-api/codex/alpha/search",
            "https://chatgpt.com.example.com/backend-api/codex/responses",
            "https://relay.example/backend-api/codex/responses",
            "http://chatgpt.com/backend-api/codex/responses",
            "https://api.openai.com/v1/responses",
            "https://api.anthropic.com/v1/messages",
            "not a url",
        ] {
            assert!(!accepts_zstd_request(url), "{url}");
        }
    }

    #[test]
    fn compression_rejections_are_told_apart_from_request_errors() {
        for body in [
            json!({ "detail": "Bad Request" }),
            json!({ "error": { "code": "request_body_encoding_invalid", "message": "bad" } }),
            json!({ "error": { "message": "Failed to decompress request body" } }),
            json!({ "detail": "Unsupported Content-Encoding" }),
        ] {
            assert!(
                is_compression_rejection(body.to_string().as_bytes()),
                "{body}"
            );
        }
        for body in [
            json!({ "detail": "The model is not supported" }),
            json!({ "error": { "code": "invalid_encrypted_content", "message": "could not be verified" } }),
            json!({ "error": { "message": "Bad Request" } }),
            json!("Bad Request"),
        ] {
            assert!(
                !is_compression_rejection(body.to_string().as_bytes()),
                "{body}"
            );
        }
        assert!(!is_compression_rejection(b"Bad Request"));
        assert!(!is_compression_rejection(b""));
    }

    /// 两个大小分别走当前线程和阻塞线程池。
    #[tokio::test]
    async fn compressed_body_decodes_to_the_same_bytes() {
        for len in [100 * 1024, 2 * 1024 * 1024] {
            let upstream = upstream(vec![]).await;
            let plain = body(len);
            let response = send(&forwarder(None), &upstream, plain.clone()).await;

            assert_eq!(response.status(), 200);
            let seen = upstream.seen.lock().unwrap();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].encoding, zstd());
            assert!(seen[0].body.len() < plain.len() / 2);
            let decoded = crate::proxy::content_encoding::decompress_body("zstd", &seen[0].body)
                .unwrap()
                .unwrap();
            assert!(decoded == plain, "len={len}");
        }
    }

    #[tokio::test]
    async fn rejected_compression_is_resent_plain_and_remembered_for_the_session() {
        for (session, rejection) in [
            ("zstd-rejected-400", bad_request()),
            ("zstd-rejected-415", (415, json!({ "detail": "x" }))),
        ] {
            let upstream = upstream(vec![rejection]).await;
            let plain = body(100 * 1024);
            let response = send(&forwarder(Some(session)), &upstream, plain.clone()).await;
            assert_eq!(response.status(), 200, "{session}");
            assert_eq!(upstream.encodings(), [zstd(), None], "{session}");
            assert!(upstream.seen.lock().unwrap()[1].body == plain, "{session}");

            // 同一会话的下一轮直接发原文，别的会话照常压
            send(&forwarder(Some(session)), &upstream, plain.clone()).await;
            let other = format!("{session}-other");
            send(&forwarder(Some(&other)), &upstream, plain).await;
            assert_eq!(upstream.encodings()[2..], [None, zstd()], "{session}");
        }
    }

    /// 原文也被拒说明问题不在压缩：把原文那次的错误交出去，下一轮照常压。
    #[tokio::test]
    async fn plain_resend_that_also_fails_keeps_compression_on() {
        let upstream = upstream(vec![bad_request(), bad_request()]).await;
        let forwarder = forwarder(Some("zstd-both-rejected"));
        let response = send(&forwarder, &upstream, body(100 * 1024)).await;
        assert_eq!(response.status(), 400);

        send(&forwarder, &upstream, body(100 * 1024)).await;
        assert_eq!(upstream.encodings(), [zstd(), None, zstd()]);
    }

    /// 普通错误不重发，正文原样留给后面的错误处理。
    #[tokio::test]
    async fn ordinary_errors_are_returned_untouched() {
        for status in [400, 401, 413, 429, 500] {
            let error = json!({ "error": { "code": "nope", "message": "try again" } });
            let upstream = upstream(vec![(status, error.clone())]).await;
            let response = send(&forwarder(None), &upstream, body(100 * 1024)).await;
            assert_eq!(upstream.encodings(), [zstd()], "{status}");
            match upstream_error(response, None).await.unwrap() {
                ProxyError::UpstreamError {
                    status: seen,
                    body: Some(body),
                } => {
                    assert_eq!(seen, status);
                    assert_eq!(body, error.to_string());
                }
                other => panic!("{status}: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn small_already_encoded_and_unlisted_requests_are_sent_as_is() {
        let upstream = upstream(vec![]).await;
        let forwarder = forwarder(None);
        let large = body(100 * 1024);
        let mut encoded = HeaderMap::new();
        encoded.insert(http::header::CONTENT_ENCODING, "gzip".parse().unwrap());

        send(&forwarder, &upstream, b"{}".to_vec()).await;
        send_with(&forwarder, &upstream, true, encoded, large.clone()).await;
        send_with(
            &forwarder,
            &upstream,
            false,
            HeaderMap::new(),
            large.clone(),
        )
        .await;
        // `send_upstream` 按地址判断：本机上游不在名单里
        forwarder
            .send_upstream(
                &upstream.url,
                "upstream",
                &http::Method::POST,
                HeaderMap::new(),
                &Extensions::new(),
                large.clone(),
                true,
                false,
                None,
                None,
            )
            .await
            .expect("send");

        assert_eq!(
            upstream.encodings(),
            [None, Some("gzip".to_string()), None, None]
        );
        let seen = upstream.seen.lock().unwrap();
        assert!(seen[1..].iter().all(|seen| seen.body == large));
    }
}

#[tokio::test]
#[serial_test::serial]
async fn codex_oauth_401_invalidates_persisted_token_and_retries_once() {
    use axum::{extract::Request, response::IntoResponse, Json, Router};

    let _home = crate::test_support::TestHome::new();
    let _ = rustls::crypto::ring::default_provider().install_default();

    let (oauth_url, oauth_mock, oauth_server) =
        crate::proxy::providers::codex_oauth_auth::tests::spawn_mock_oauth_server(Duration::ZERO)
            .await;
    let temp = tempfile::tempdir().unwrap();
    let oauth_path = temp.path().to_path_buf();
    let now_ms = chrono::Utc::now().timestamp_millis();

    let account = {
        let manager = crate::proxy::providers::codex_oauth_auth::tests::new_mock_test_manager(
            oauth_path.clone(),
            oauth_url.clone(),
        );
        crate::proxy::providers::codex_oauth_auth::tests::seed_mock_account_with_persisted_token(
            &manager,
            "fwd401",
            "rt-initial",
            Some((
                "at-stale",
                now_ms + 5 * 24 * 3_600_000,
                now_ms - 24 * 3_600_000,
            )),
        )
        .await
    };

    let reloaded_for_proxy = Arc::new(
        crate::proxy::providers::codex_oauth_auth::tests::new_mock_test_manager(
            oauth_path.clone(),
            oauth_url.clone(),
        ),
    );

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let upstream_base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let seen_auths = Arc::new(std::sync::Mutex::new(Vec::<(String, Option<String>)>::new()));
    let upstream_app = Router::new().fallback({
        let seen_auths = Arc::clone(&seen_auths);
        move |req: Request| {
            let seen_auths = Arc::clone(&seen_auths);
            async move {
                let bearer = req
                    .headers()
                    .get(http::header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_string();
                let account_header = req
                    .headers()
                    .get("chatgpt-account-id")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                seen_auths
                    .lock()
                    .unwrap()
                    .push((bearer.clone(), account_header));
                if bearer == "Bearer at-stale" {
                    StatusCode::UNAUTHORIZED.into_response()
                } else {
                    Json(json!({
                        "id": "resp_1",
                        "object": "response",
                        "status": "completed",
                        "model": "gpt-5.4",
                        "output": []
                    }))
                    .into_response()
                }
            }
        }
    });
    let upstream_server = tokio::spawn(async move {
        axum::serve(listener, upstream_app).await.unwrap();
    });

    let mut forwarder = test_forwarder(Duration::from_secs(5), Duration::from_secs(5));
    forwarder.test_codex_oauth = Some((Arc::clone(&reloaded_for_proxy), upstream_base));

    let mut provider = test_provider_with_type(Some("codex_oauth"));
    provider.meta.as_mut().unwrap().auth_binding = Some(crate::provider::AuthBinding {
        source: crate::provider::AuthBindingSource::ManagedAccount,
        auth_provider: Some("codex_oauth".to_string()),
        account_id: Some(account.id.clone()),
    });
    forwarder
        .current_provider_id_at_start
        .clone_from(&provider.id);

    let body = wire_body(json!({
        "model": "gpt-5.4",
        "max_tokens": 64,
        "stream": false,
        "messages": [{"role": "user", "content": "hi"}]
    }));
    let result = forwarder
        .forward_with_retry(
            &AppType::Claude,
            http::Method::POST,
            "/v1/messages",
            body,
            HeaderMap::new(),
            Extensions::new(),
            std::slice::from_ref(&provider),
        )
        .await
        .unwrap_or_else(|failure| panic!("expected 401 recovery success: {}", failure.error));

    assert_eq!(result.response.status(), http::StatusCode::OK);
    assert_eq!(
        *seen_auths.lock().unwrap(),
        vec![
            ("Bearer at-stale".to_string(), Some("ws-fwd401".to_string())),
            (
                "Bearer at-rotated-1".to_string(),
                Some("ws-fwd401".to_string())
            ),
        ]
    );
    assert_eq!(oauth_mock.hits.load(std::sync::atomic::Ordering::SeqCst), 1);

    let reloaded_after = crate::proxy::providers::codex_oauth_auth::tests::new_mock_test_manager(
        oauth_path, oauth_url,
    );
    assert_eq!(
        reloaded_after
            .get_valid_token_for_account(&account.id)
            .await
            .unwrap(),
        "at-rotated-1"
    );
    assert_eq!(oauth_mock.hits.load(std::sync::atomic::Ordering::SeqCst), 1);

    oauth_server.abort();
    upstream_server.abort();
}
