use super::*;
use crate::{
    database::Database,
    provider::{Provider, ProviderMeta},
    proxy::{server::ProxyServer, types::ProxyConfig},
};
use std::sync::Arc;

fn saved_provider(db: &Database, id: &str, app: &AppType, key: &str, model: &str) {
    let mut provider = Provider::with_id(id.into(), id.into(), json!({"env":{}}), None);
    provider.meta = Some(ProviderMeta {
        local_relay: Some(LocalRelayConfig {
            enabled: true,
            local_key: key.into(),
            models: vec![model.into()],
            ..Default::default()
        }),
        ..Default::default()
    });
    db.save_provider(app, &provider).unwrap();
}

#[tokio::test]
async fn local_relay_listener_uses_provider_namespace_and_local_auth() {
    let db = Arc::new(Database::memory().unwrap());
    saved_provider(
        &db,
        "provider-a",
        &AppType::Claude,
        "provider-a-local-key",
        "model-a",
    );
    saved_provider(
        &db,
        "provider-b",
        &AppType::Claude,
        "provider-b-local-key",
        "model-b",
    );
    saved_provider(
        &db,
        "provider-a",
        &AppType::Codex,
        "codex-local-key-1234",
        "codex-model",
    );
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            ..Default::default()
        },
        db.clone(),
        None,
    );
    let info = proxy.start().await.unwrap();
    let base = format!("http://127.0.0.1:{}", info.port);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("{base}/relay/claude/provider-a/v1/models");
    assert_eq!(
        client.get(&url).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .get(&url)
            .bearer_auth("provider-b-local-key")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let result: Value = client
        .get(&url)
        .bearer_auth("provider-a-local-key")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        result["data"],
        json!([{"id":"model-a","object":"model","owned_by":"local-relay"}])
    );
    let result: Value = client
        .get(format!("{base}/relay/codex/provider-a/v1/models"))
        .bearer_auth("codex-local-key-1234")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["data"][0]["id"], "codex-model");
    let bad_model = client
        .post(format!(
            "{base}/relay/claude/provider-a/v1/chat/completions"
        ))
        .bearer_auth("provider-a-local-key")
        .json(&json!({"model":"model-b","messages":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_model.status(), StatusCode::FORBIDDEN);
    let mut provider = db
        .get_provider_by_id("provider-a", &AppType::Claude)
        .unwrap()
        .unwrap();
    provider
        .meta
        .as_mut()
        .unwrap()
        .local_relay
        .as_mut()
        .unwrap()
        .enabled = false;
    db.save_provider(&AppType::Claude, &provider).unwrap();
    assert_eq!(
        client
            .get(&url)
            .bearer_auth("provider-a-local-key")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    proxy.stop().await.unwrap();
}

#[tokio::test]
async fn local_relay_rejects_missing_or_remote_connection_address() {
    let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
    for address in [None, Some("192.0.2.10:1234")] {
        let mut request = Request::builder()
            .uri("/relay/claude/id/v1/models")
            .body(Body::empty())
            .unwrap();
        if let Some(address) = address {
            request.extensions_mut().insert(ConnectionAddrs {
                remote: address.parse().unwrap(),
                local: None,
            });
        }
        let response = handle(
            State(state.clone()),
            Path(("claude".into(), "id".into(), "models".into())),
            request,
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
}

#[test]
fn local_relay_save_preserves_other_provider_fields_and_invalidates_cache() {
    let db = Database::memory().unwrap();
    saved_provider(&db, "shared", &AppType::Claude, "original-local-key", "old");
    saved_provider(
        &db,
        "shared",
        &AppType::Codex,
        "codex-local-key-1234",
        "codex",
    );
    let mut provider = db
        .get_provider_by_id("shared", &AppType::Claude)
        .unwrap()
        .unwrap();
    provider.notes = Some("keep notes".into());
    provider.settings_config = json!({"env":{"ANTHROPIC_BASE_URL":"https://api.example.com","ANTHROPIC_AUTH_TOKEN":"upstream-fixture"}});
    db.save_provider(&AppType::Claude, &provider).unwrap();
    db.add_custom_endpoint(&AppType::Claude, "shared", "https://endpoint.example.com")
        .unwrap();
    {
        // Unknown metadata must also survive, without a typed deserialize/serialize roundtrip.
        let conn = db.conn.lock().unwrap();
        conn.execute("UPDATE providers SET meta = json_set(meta, '$.futureField', 'keep') WHERE id = 'shared' AND app_type = 'claude'", []).unwrap();
    }
    let before = db.get_all_providers(&AppType::Claude).unwrap();
    let cached = db
        .get_provider_by_id("shared", &AppType::Claude)
        .unwrap()
        .unwrap();
    let config = LocalRelayConfig {
        enabled: true,
        local_key: "new-local-key-12345".into(),
        models: vec!["new".into()],
        system_prompt_append: "appended".into(),
        ..Default::default()
    };
    db.update_provider_local_relay(&AppType::Claude, "shared", &config)
        .unwrap();
    let after = db.get_all_providers(&AppType::Claude).unwrap();
    let loaded = db
        .get_provider_by_id("shared", &AppType::Claude)
        .unwrap()
        .unwrap();
    assert_eq!(loaded.settings_config, cached.settings_config);
    assert_eq!(loaded.notes, cached.notes);
    assert_eq!(
        loaded.meta.unwrap().local_relay.unwrap().models,
        vec!["new"]
    );
    assert_eq!(
        serde_json::to_value(&before["shared"].meta.as_ref().unwrap().custom_endpoints).unwrap(),
        serde_json::to_value(&after["shared"].meta.as_ref().unwrap().custom_endpoints).unwrap()
    );
    let codex = db
        .get_provider_by_id("shared", &AppType::Codex)
        .unwrap()
        .unwrap();
    assert_eq!(
        codex.meta.unwrap().local_relay.unwrap().models,
        vec!["codex"]
    );
    let conn = db.conn.lock().unwrap();
    let value: String = conn.query_row("SELECT json_extract(meta, '$.futureField') FROM providers WHERE id = 'shared' AND app_type = 'claude'", [], |row| row.get(0)).unwrap();
    assert_eq!(value, "keep");
}

#[test]
fn local_relay_save_rejects_missing_provider_without_creating_rows() {
    let db = Database::memory().unwrap();
    assert!(db
        .update_provider_local_relay(&AppType::Claude, "missing", &LocalRelayConfig::default())
        .is_err());
    assert!(!db.provider_exists("missing", &AppType::Claude).unwrap());
}

#[tokio::test]
async fn local_relay_standard_base_selects_provider_by_local_key() {
    let db = Arc::new(Database::memory().unwrap());
    saved_provider(
        &db,
        "same-id",
        &AppType::Claude,
        "cherry-local-key-a",
        "model-a",
    );
    saved_provider(
        &db,
        "same-id",
        &AppType::Codex,
        "cherry-local-key-b",
        "model-b",
    );
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            ..Default::default()
        },
        db,
        None,
    );
    let info = proxy.start().await.unwrap();
    let base = format!("http://127.0.0.1:{}", info.port);
    let client = reqwest::Client::new();
    for (key, model) in [
        ("cherry-local-key-a", "model-a"),
        ("cherry-local-key-b", "model-b"),
    ] {
        for path in ["/v1/models", "/models", "/v1/v1/models"] {
            let response = client
                .get(format!("{base}{path}"))
                .bearer_auth(key)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let body: Value = response.json().await.unwrap();
            assert_eq!(body["data"][0]["id"], model);
            assert_eq!(body["data"].as_array().unwrap().len(), 1);
        }
    }
    let body: Value = client
        .get(format!("{base}/v1/models"))
        .header("x-api-key", "cherry-local-key-b")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["data"][0]["id"], "model-b");
    assert_eq!(
        client
            .get(format!("{base}/v1/models"))
            .bearer_auth("ccs-unknown-local-key")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    for key in [None, Some("native-proxy-placeholder")] {
        let request = client.get(format!("{base}/v1/models"));
        let response = match key {
            Some(key) => request.bearer_auth(key),
            None => request,
        }
        .send()
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = response.json().await.unwrap();
        assert!(!body.to_string().contains("model-a"));
        assert!(!body.to_string().contains("model-b"));
    }
    proxy.stop().await.unwrap();
}

#[tokio::test]
async fn local_relay_standard_base_rejects_ambiguous_and_disabled_keys() {
    let db = Arc::new(Database::memory().unwrap());
    saved_provider(
        &db,
        "first",
        &AppType::Claude,
        "shared-local-key-123",
        "first-model",
    );
    saved_provider(
        &db,
        "second",
        &AppType::Codex,
        "shared-local-key-123",
        "second-model",
    );
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            ..Default::default()
        },
        db.clone(),
        None,
    );
    let info = proxy.start().await.unwrap();
    let base = format!("http://127.0.0.1:{}", info.port);
    let client = reqwest::Client::new();
    let request = || {
        client
            .get(format!("{base}/v1/models"))
            .bearer_auth("shared-local-key-123")
    };
    assert_eq!(
        request().send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let response: Value = client
        .get(format!("{base}/relay/claude/first/v1/models"))
        .bearer_auth("shared-local-key-123")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response["data"][0]["id"], "first-model");
    for (app, id, status) in [
        (AppType::Codex, "second", StatusCode::OK),
        (AppType::Claude, "first", StatusCode::NOT_FOUND),
    ] {
        let mut provider = db.get_provider_by_id(id, &app).unwrap().unwrap();
        provider
            .meta
            .as_mut()
            .unwrap()
            .local_relay
            .as_mut()
            .unwrap()
            .enabled = false;
        db.save_provider(&app, &provider).unwrap();
        assert_eq!(request().send().await.unwrap().status(), status);
    }
    proxy.stop().await.unwrap();
}

#[tokio::test]
async fn local_relay_standard_base_forwards_protocols_and_appends_instructions() {
    async fn receive(headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
        Json(
            json!({"body":body,"upstream_auth":headers.get("authorization").and_then(|v|v.to_str().ok()),"upstream_api_key":headers.get("x-api-key").and_then(|v|v.to_str().ok())}),
        )
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = format!("http://{}", listener.local_addr().unwrap());
    let router = axum::Router::new()
        .route("/v1/chat/completions", axum::routing::post(receive))
        .route("/v1/responses", axum::routing::post(receive))
        .route("/v1/messages", axum::routing::post(receive))
        .route("/v1/messages/count_tokens", axum::routing::post(receive));
    let fixture = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let db = Arc::new(Database::memory().unwrap());
    saved_provider(
        &db,
        "cherry",
        &AppType::Claude,
        "cherry-local-key-123",
        "fixture-model",
    );
    let mut provider = db
        .get_provider_by_id("cherry", &AppType::Claude)
        .unwrap()
        .unwrap();
    let config = provider
        .meta
        .as_mut()
        .unwrap()
        .local_relay
        .as_mut()
        .unwrap();
    config.chat_base_url = upstream.clone();
    config.responses_base_url = upstream.clone();
    config.anthropic_base_url = upstream;
    config.api_key = "fixture-upstream-key".into();
    config.system_prompt_append = "append instruction".into();
    db.save_provider(&AppType::Claude, &provider).unwrap();
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            ..Default::default()
        },
        db,
        None,
    );
    let info = proxy.start().await.unwrap();
    let base = format!("http://127.0.0.1:{}", info.port);
    let client = reqwest::Client::new();
    for path in [
        "/v1/chat/completions",
        "/chat/completions",
        "/v1/v1/chat/completions",
        "/v1/responses",
        "/responses",
        "/v1/messages",
        "/messages",
        "/v1/v1/messages",
        "/v1/messages/count_tokens",
    ] {
        let mut input = json!({"model":"fixture-model","messages":[{"role":"system","content":"original"}],"system":"original","instructions":"original","max_tokens":8,"input":"hello"});
        if path.contains("messages") {
            input["messages"] = json!([{"role":"user","content":"hello"}]);
        }
        let response = client
            .post(format!("{base}{path}"))
            .bearer_auth("cherry-local-key-123")
            .json(&input)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let data: Value = response.json().await.unwrap();
        let content = if path.contains("chat/completions") {
            &data["body"]["messages"][0]["content"]
        } else if path.contains("responses") {
            &data["body"]["instructions"]
        } else {
            &data["body"]["system"]
        };
        assert_eq!(content, "original\n\nappend instruction", "{path}");
        assert!(!data.to_string().contains("cherry-local-key-123"));
        assert!(data.to_string().contains("fixture-upstream-key"));
    }
    let disallowed = client
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth("cherry-local-key-123")
        .json(&json!({"model":"not-selected","messages":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(disallowed.status(), StatusCode::FORBIDDEN);
    let unsupported = client
        .post(format!("{base}/v1/images/generations"))
        .bearer_auth("cherry-local-key-123")
        .json(&json!({"model":"fixture-model"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unsupported.status(), StatusCode::NOT_FOUND);
    proxy.stop().await.unwrap();
    fixture.abort();
}
