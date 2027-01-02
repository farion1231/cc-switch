use std::sync::Arc;

use cc_switch_lib::{
    import_provider_from_deeplink, parse_deeplink_url, AppState, AppType, Database,
};

use crate::support::{ensure_test_home, reset_test_fs, test_mutex};

#[test]
fn deeplink_import_opencode_generates_editable_ids_and_preserves_display_names() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();
    let db = Arc::new(Database::memory().expect("create memory db"));
    let state = AppState::new(db.clone());
    let key_pattern = regex::Regex::new(r"^[a-z0-9]+(-[a-z0-9]+)*$").unwrap();
    let mut ids = std::collections::HashSet::new();

    for name in ["中文供应商", "公司 AI", "Test_Provider", "---", "🚀"] {
        // Repeated imports must still create distinct records, even in the same millisecond.
        for _ in 0..2 {
            let mut url = url::Url::parse("ccswitch://v1/import").unwrap();
            url.query_pairs_mut().extend_pairs([
                ("resource", "provider"),
                ("app", "opencode"),
                ("name", name),
                ("endpoint", "https://example.com/v1"),
                ("apiKey", "public-test-key"),
                ("model", "example-model"),
            ]);
            let request = parse_deeplink_url(url.as_str()).unwrap();
            let id = import_provider_from_deeplink(&state, request).unwrap().id;
            assert!(key_pattern.is_match(&id), "uneditable provider ID: {id}");
            assert!(ids.insert(id.clone()), "duplicate provider ID: {id}");
            let providers = db.get_all_providers(&AppType::OpenCode).unwrap();
            let provider = providers.get(&id).unwrap();
            assert_eq!(provider.name, name);
            let live: serde_json::Value = serde_json::from_slice(
                &std::fs::read(_home.join(".config/opencode/opencode.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(live["provider"][&id], provider.settings_config);
        }
    }
    assert_eq!(
        db.get_all_providers(&AppType::OpenCode).unwrap().len(),
        ids.len()
    );
}

#[test]
fn deeplink_import_claude_provider_persists_to_db() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let url = "ccswitch://v1/import?resource=provider&app=claude&name=DeepLink%20Claude&homepage=https%3A%2F%2Fexample.com&endpoint=https%3A%2F%2Fapi.example.com%2Fv1&apiKey=sk-test-claude-key&model=claude-sonnet-4&icon=claude";
    let request = parse_deeplink_url(url).expect("parse deeplink url");

    let db = Arc::new(Database::memory().expect("create memory db"));
    let state = AppState::new(db.clone());

    let provider_id = import_provider_from_deeplink(&state, request.clone())
        .expect("import provider from deeplink")
        .id;

    // Verify DB state
    let providers = db
        .get_all_providers(&AppType::Claude)
        .expect("get providers");
    let provider = providers
        .get(&provider_id)
        .expect("provider created via deeplink");

    assert_eq!(provider.name, request.name.clone().unwrap());
    assert_eq!(provider.website_url.as_deref(), request.homepage.as_deref());
    assert_eq!(provider.icon.as_deref(), Some("claude"));
    let auth_token = provider
        .settings_config
        .pointer("/env/ANTHROPIC_AUTH_TOKEN")
        .and_then(|v| v.as_str());
    let base_url = provider
        .settings_config
        .pointer("/env/ANTHROPIC_BASE_URL")
        .and_then(|v| v.as_str());
    assert_eq!(auth_token, request.api_key.as_deref());
    assert_eq!(base_url, request.endpoint.as_deref());
}

#[test]
fn deeplink_import_codex_provider_builds_auth_and_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let url = "ccswitch://v1/import?resource=provider&app=codex&name=DeepLink%20Codex&homepage=https%3A%2F%2Fopenai.example&endpoint=https%3A%2F%2Fapi.openai.example%2Fv1&apiKey=sk-test-codex-key&model=gpt-4o&icon=openai";
    let request = parse_deeplink_url(url).expect("parse deeplink url");

    let db = Arc::new(Database::memory().expect("create memory db"));
    let state = AppState::new(db.clone());

    let provider_id = import_provider_from_deeplink(&state, request.clone())
        .expect("import provider from deeplink")
        .id;

    let providers = db
        .get_all_providers(&AppType::Codex)
        .expect("get providers");
    let provider = providers
        .get(&provider_id)
        .expect("provider created via deeplink");

    assert_eq!(provider.name, request.name.clone().unwrap());
    assert_eq!(provider.website_url.as_deref(), request.homepage.as_deref());
    assert_eq!(provider.icon.as_deref(), Some("openai"));
    let auth_value = provider
        .settings_config
        .pointer("/auth/OPENAI_API_KEY")
        .and_then(|v| v.as_str());
    let config_text = provider
        .settings_config
        .get("config")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    assert_eq!(auth_value, request.api_key.as_deref());
    assert!(
        config_text.contains(request.endpoint.as_deref().unwrap()),
        "config.toml content should contain endpoint"
    );
    assert!(
        config_text.contains("model = \"gpt-4o\""),
        "config.toml content should contain model setting"
    );
}

#[test]
fn agy_deeplink_disabled_provider_does_not_write_native_files() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let request = parse_deeplink_url("ccswitch://v1/import?resource=provider&app=agy&name=Agy&endpoint=https://relay.example&apiKey=fixture&model=test-model&enabled=false").unwrap();
    let db = Arc::new(Database::memory().unwrap());
    let state = AppState::new(db.clone());
    let id = import_provider_from_deeplink(&state, request).unwrap().id;
    let rows = db.get_all_providers(&AppType::Agy).unwrap();
    assert_eq!(
        rows[&id].settings_config["gateway"]["defaultModel"],
        "test-model"
    );
    assert!(db.get_current_provider(&AppType::Agy).unwrap().is_none());
    assert!(!home.join(".gemini/antigravity-cli/settings.json").exists());
    assert!(!home.join(".gemini/antigravity-cli/bin/agy").exists());
}

#[test]
fn codex_deeplink_with_model_catalog_writes_live_catalog_on_switch() {
    use base64::Engine;
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let embedded = serde_json::json!({
        "modelCatalog": {
            "models": [
                {
                    "model": "glm-5.3",
                    "displayName": "GLM-5.3",
                    "contextWindow": 128000,
                    "reasoningLevels": ["low", "medium", "high"],
                    "defaultReasoningLevel": "high"
                },
                {
                    "model": "deepseek-v4-pro",
                    "displayName": "DeepSeek V4 Pro"
                }
            ]
        }
    });
    let encoded = base64::prelude::BASE64_STANDARD.encode(embedded.to_string());
    let mut url = url::Url::parse("ccswitch://v1/import").unwrap();
    url.query_pairs_mut().extend_pairs([
        ("resource", "provider"),
        ("app", "codex"),
        ("name", "Zoy Codex"),
        ("endpoint", "https://api.relay.example/v1"),
        ("apiKey", "sk-codex-catalog"),
        ("enabled", "true"),
        ("config", encoded.as_str()),
    ]);

    let parsed = parse_deeplink_url(url.as_str()).expect("parse codex catalog deeplink");
    let db = Arc::new(Database::memory().expect("create memory db"));
    let state = AppState::new(db.clone());
    let id = import_provider_from_deeplink(&state, parsed)
        .expect("import codex provider")
        .id;

    let providers = db.get_all_providers(&AppType::Codex).unwrap();
    assert_eq!(
        providers[&id].settings_config["modelCatalog"]["models"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let live_toml = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(live_toml.contains("model = \"glm-5.3\""), "{live_toml}");
    assert!(
        live_toml.contains("cc-switch-model-catalog.json"),
        "{live_toml}"
    );
    let live_catalog: serde_json::Value = serde_json::from_slice(
        &std::fs::read(home.join(".codex/cc-switch-model-catalog.json")).unwrap(),
    )
    .unwrap();
    let slugs: Vec<&str> = live_catalog["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m.get("slug").and_then(|s| s.as_str()))
        .collect();
    assert_eq!(slugs, vec!["glm-5.3", "deepseek-v4-pro"]);
}
