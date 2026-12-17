use serde_json::json;

use cc_switch_lib::{
    get_claude_settings_path, import_default_config_test_hook, read_json_file,
    write_codex_live_atomic, AppError, AppType, McpApps, McpServer, MultiAppConfig, Provider,
    ProviderMeta, ProviderService,
};

use crate::support::{
    create_test_state, create_test_state_with_config, enable_codex_official_auth_preservation,
    ensure_test_home, reset_test_fs, test_mutex,
};

fn sanitize_provider_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            _ => c,
        })
        .collect::<String>()
        .to_lowercase()
}

#[test]
fn migrate_legacy_common_config_usage_marks_historical_provider_enabled() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Claude)
            .expect("claude manager");
        manager.current = "legacy-provider".to_string();
        manager.providers.insert(
            "legacy-provider".to_string(),
            Provider::with_id(
                "legacy-provider".to_string(),
                "Legacy".to_string(),
                json!({
                    "includeCoAuthoredBy": false,
                    "env": {
                        "ANTHROPIC_API_KEY": "legacy-key"
                    }
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&config).expect("create test state");
    state
        .db
        .set_config_snippet(
            &AppType::Claude,
            Some(r#"{ "includeCoAuthoredBy": false }"#.to_string()),
        )
        .expect("set common config snippet");

    ProviderService::migrate_legacy_common_config_usage_if_needed(&state, AppType::Claude)
        .expect("migrate legacy common config");

    let providers = state
        .db
        .get_all_providers(&AppType::Claude)
        .expect("get providers after migration");
    let provider = providers
        .get("legacy-provider")
        .expect("legacy provider exists");

    assert_eq!(
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.common_config_enabled),
        Some(true),
        "historical provider should be explicitly marked as using common config"
    );
    assert!(
        provider
            .settings_config
            .get("includeCoAuthoredBy")
            .is_none(),
        "common config fields should be stripped from provider storage after migration"
    );
    assert_eq!(
        provider
            .settings_config
            .get("env")
            .and_then(|v| v.get("ANTHROPIC_API_KEY"))
            .and_then(|v| v.as_str()),
        Some("legacy-key"),
        "provider-specific auth should remain untouched"
    );
}

#[test]
/// 第三方路由一律写成 `custom`：行里用什么 id 都一样，行本身不改写。
fn provider_service_switch_codex_writes_every_third_party_route_as_custom() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let legacy_auth = json!({ "OPENAI_API_KEY": "rightcode-key" });
    let legacy_config = r#"model_provider = "rightcode"
model = "gpt-5.4"

[model_providers.rightcode]
name = "RightCode"
base_url = "https://rightcode.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#;
    write_codex_live_atomic(&legacy_auth, Some(legacy_config))
        .expect("seed existing codex live config");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "old-provider".to_string();
        manager.providers.insert(
            "old-provider".to_string(),
            Provider::with_id(
                "old-provider".to_string(),
                "RightCode".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "stale"},
                    "config": legacy_config
                }),
                None,
            ),
        );
        manager.providers.insert(
            "new-provider".to_string(),
            Provider::with_id(
                "new-provider".to_string(),
                "AiHubMix".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "fresh-key"},
                    "config": r#"model_provider = "aihubmix"
model = "gpt-5.4"

[model_providers.aihubmix]
name = "AiHubMix"
base_url = "https://aihubmix.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "new-provider")
        .expect("switch provider should succeed");

    let config_text =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    let parsed: toml::Value = toml::from_str(&config_text).expect("parse config.toml");

    assert_eq!(
        parsed.get("model_provider").and_then(|v| v.as_str()),
        Some("custom"),
        "every third-party route is written as the custom table"
    );

    let model_providers = parsed
        .get("model_providers")
        .and_then(|v| v.as_table())
        .expect("model_providers table exists");
    assert_eq!(
        model_providers
            .get("custom")
            .and_then(|v| v.get("base_url"))
            .and_then(|v| v.as_str()),
        Some("https://aihubmix.example/v1"),
        "the custom table points at the newly selected supplier endpoint"
    );
    assert!(
        model_providers.get("aihubmix").is_none(),
        "the row's own table id is not written"
    );
    assert!(
        model_providers.get("rightcode").is_none(),
        "the old version's table for old-provider (same id and address as its row) is retired"
    );

    let providers = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("read providers after switch");
    let new_config_text = providers
        .get("new-provider")
        .expect("new provider exists")
        .settings_config
        .get("config")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    assert!(
        new_config_text.contains("[model_providers.aihubmix]"),
        "stored provider template stays as it was"
    );
}

#[test]
fn provider_service_switch_codex_preserves_oauth_and_keeps_rows_untouched() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    enable_codex_official_auth_preservation();
    let _home = ensure_test_home();

    let live_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "access_token": "oauth-token",
            "account_id": "acct-1"
        }
    });
    let legacy_config = r#"model_provider = "rightcode"
model = "gpt-5.4"

[model_providers.rightcode]
name = "RightCode"
base_url = "https://rightcode.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#;
    write_codex_live_atomic(&live_auth, Some(legacy_config))
        .expect("seed existing Codex OAuth live config");

    let bridge_provider = Provider::with_id(
        "bridge-provider".to_string(),
        "Bridge Provider".to_string(),
        json!({
            "auth": {"OPENAI_API_KEY": "bridge-key"},
            "config": r#"model_provider = "aihubmix"
model = "gpt-5.4"

[model_providers.aihubmix]
name = "AiHubMix"
base_url = "https://aihubmix.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#
        }),
        None,
    );

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "legacy-provider".to_string();
        manager.providers.insert(
            "legacy-provider".to_string(),
            Provider::with_id(
                "legacy-provider".to_string(),
                "RightCode".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "rightcode-key"},
                    "config": legacy_config
                }),
                None,
            ),
        );
        manager
            .providers
            .insert("bridge-provider".to_string(), bridge_provider);
        manager.providers.insert(
            "plain-provider".to_string(),
            Provider::with_id(
                "plain-provider".to_string(),
                "Plain Provider".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "plain-key"},
                    "config": r#"model_provider = "plain"
model = "gpt-5.4"

[model_providers.plain]
name = "Plain"
base_url = "https://plain.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");
    let bridge_before = state
        .db
        .get_provider_by_id("bridge-provider", &AppType::Codex)
        .expect("read bridge row")
        .expect("bridge row");

    ProviderService::switch(&state, AppType::Codex, "bridge-provider")
        .expect("switch to bridge provider should succeed");

    let auth_value: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read auth.json");
    assert_eq!(
        auth_value.get("auth_mode").and_then(|v| v.as_str()),
        Some("chatgpt")
    );
    assert!(
        auth_value
            .get("OPENAI_API_KEY")
            .is_some_and(|v| v.is_null()),
        "provider switching should keep OPENAI_API_KEY null in live auth.json"
    );
    assert_eq!(
        auth_value
            .pointer("/tokens/access_token")
            .and_then(|v| v.as_str()),
        Some("oauth-token"),
        "existing ChatGPT OAuth token should be preserved"
    );

    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    let parsed_live: toml::Value = toml::from_str(&live_config).expect("parse live config");
    assert_eq!(
        parsed_live.get("model_provider").and_then(|v| v.as_str()),
        Some("custom"),
        "third-party routes are always written as the custom table"
    );
    assert_eq!(
        parsed_live
            .get("model_providers")
            .and_then(|v| v.get("custom"))
            .and_then(|v| v.get("experimental_bearer_token"))
            .and_then(|v| v.as_str()),
        Some("bridge-key"),
        "third-party key should be injected into the selected live provider table"
    );
    assert_eq!(
        parsed_live
            .get("model_providers")
            .and_then(|v| v.get("custom"))
            .and_then(|v| v.get("requires_openai_auth"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );

    // 旧版按行的 id 写进 live 的表（id 和地址都对得上 legacy-provider 的投影）被清掉，
    // 里面的真实 Key 不再留在 live 里。
    assert!(
        parsed_live
            .get("model_providers")
            .and_then(|v| v.get("rightcode"))
            .is_none(),
        "the table an old version wrote for legacy-provider is retired: {live_config}"
    );

    ProviderService::switch(&state, AppType::Codex, "plain-provider")
        .expect("switch away from the bridge provider");
    let bridge_after = state
        .db
        .get_provider_by_id("bridge-provider", &AppType::Codex)
        .expect("read bridge row")
        .expect("bridge row");
    assert_eq!(
        bridge_after.settings_config, bridge_before.settings_config,
        "switching away never writes live content back into the row"
    );
}

/// 当前是直连第三方时关掉「非接管切换时保留官方登录」：立即把官方登录暂存走、
/// `requires_openai_auth` 改成 false，不必先切回官方卡再切回来（#9367）。
#[test]
fn turning_off_login_preservation_reapplies_the_current_third_party_codex_provider() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    enable_codex_official_auth_preservation();
    let _home = ensure_test_home();

    let live_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "access_token": "oauth-token",
            "account_id": "acct-1"
        }
    });
    write_codex_live_atomic(&live_auth, Some("model = \"gpt-5.4\"\n"))
        .expect("seed Codex OAuth live config");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "third-party".to_string(),
            Provider::with_id(
                "third-party".to_string(),
                "Third Party".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "third-party-key"},
                    "config": r#"model_provider = "custom"
model = "gpt-5.4"

[model_providers.custom]
name = "Third Party"
base_url = "https://third-party.example/v1"
wire_api = "responses"
"#
                }),
                None,
            ),
        );
    }
    let state = create_test_state_with_config(&initial_config).expect("create test state");
    ProviderService::switch(&state, AppType::Codex, "third-party")
        .expect("switch to the third-party provider");

    let requires_openai_auth = || {
        let text = std::fs::read_to_string(cc_switch_lib::get_codex_config_path())
            .expect("read config.toml");
        let doc: toml::Value = toml::from_str(&text).expect("parse live config");
        doc.get("model_providers")
            .and_then(|v| v.get("custom"))
            .and_then(|v| v.get("requires_openai_auth"))
            .and_then(|v| v.as_bool())
    };
    assert_eq!(requires_openai_auth(), Some(true));
    assert!(cc_switch_lib::get_codex_auth_path().exists());

    cc_switch_lib::update_settings(cc_switch_lib::AppSettings::default())
        .expect("turn login preservation off");
    let reapplied = cc_switch_lib::reapply_current_codex_third_party_live(&state)
        .expect("reapply the current third-party provider");

    assert!(
        reapplied,
        "the current direct third-party provider is rewritten"
    );
    assert_eq!(requires_openai_auth(), Some(false));
    assert!(
        !cc_switch_lib::get_codex_auth_path().exists(),
        "the official login is stashed away instead of staying next to the third-party route"
    );
}

#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "this integration-style test must serialize global test HOME and settings mutations across async takeover calls"
)]
async fn codex_official_to_deepseek_then_takeover_enters_and_restores_proxy_managed_live_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    enable_codex_official_auth_preservation();
    let _home = ensure_test_home();

    let oauth_auth = json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "access_token": "oauth-access",
            "id_token": "oauth-id"
        }
    });
    let official_config = r#"model_provider = "openai"
model = "gpt-5"

[model_providers.openai]
name = "OpenAI"
wire_api = "responses"
"#;
    write_codex_live_atomic(&oauth_auth, Some(official_config))
        .expect("seed official Codex OAuth live config");

    let deepseek_provider_config = r#"model_provider = "deepseek"
model = "deepseek-chat"

[model_providers.deepseek]
name = "DeepSeek"
base_url = "https://api.deepseek.com/v1"
wire_api = "responses"
"#;
    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "official-provider".to_string();

        let mut official_provider = Provider::with_id(
            "official-provider".to_string(),
            "OpenAI Official".to_string(),
            json!({
                "auth": oauth_auth,
                "config": official_config
            }),
            None,
        );
        official_provider.category = Some("official".to_string());
        manager
            .providers
            .insert("official-provider".to_string(), official_provider);

        let mut deepseek_provider = Provider::with_id(
            "deepseek-provider".to_string(),
            "DeepSeek".to_string(),
            json!({
                "auth": {"OPENAI_API_KEY": "deepseek-key"},
                "config": deepseek_provider_config
            }),
            None,
        );
        deepseek_provider.category = Some("custom".to_string());
        manager
            .providers
            .insert("deepseek-provider".to_string(), deepseek_provider);
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    let mut proxy_config = state
        .db
        .get_global_proxy_config()
        .await
        .expect("get proxy config");
    proxy_config.listen_port = 0;
    state
        .db
        .update_global_proxy_config(proxy_config)
        .await
        .expect("use ephemeral proxy port");

    ProviderService::switch(&state, AppType::Codex, "deepseek-provider")
        .expect("switch from official subscription to DeepSeek");

    let auth_after_switch: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read auth after switch");
    assert_eq!(
        auth_after_switch, oauth_auth,
        "normal provider switch with Codex preservation enabled must keep OAuth auth.json"
    );

    let config_after_switch =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config");
    assert!(
        config_after_switch.contains("https://api.deepseek.com/v1"),
        "normal switch should write the DeepSeek endpoint before takeover"
    );
    assert!(
        config_after_switch.contains("deepseek-key"),
        "normal switch should inject the DeepSeek key into config.toml"
    );

    cc_switch_lib::mode::controller::enter(&state, &AppType::Codex, false)
        .await
        .expect("enter Codex routing mode");
    let proxy_status = state
        .proxy_service
        .get_status()
        .await
        .expect("read proxy status after takeover");
    let codex_proxy_base_url = format!("http://127.0.0.1:{}/v1", proxy_status.port);

    let auth_after_takeover: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read auth after takeover");
    assert_eq!(
        auth_after_takeover, oauth_auth,
        "enabling takeover must not rewrite Codex OAuth auth.json"
    );

    let config_after_takeover =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config");
    assert!(
        config_after_takeover.contains(&codex_proxy_base_url),
        "enabling takeover should point Codex config.toml at the local proxy"
    );
    assert!(
        config_after_takeover.contains("PROXY_MANAGED"),
        "enabling takeover should move the proxy placeholder into config.toml"
    );
    assert!(
        !config_after_takeover.contains("https://api.deepseek.com/v1"),
        "takeover live config should not keep the upstream DeepSeek endpoint"
    );

    cc_switch_lib::mode::controller::exit(&state, &AppType::Codex)
        .await
        .expect("leave Codex routing mode");

    let restored_auth: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read restored auth");
    assert_eq!(
        restored_auth, oauth_auth,
        "disabling takeover should restore without replacing OAuth auth.json"
    );

    let restored_config = std::fs::read_to_string(cc_switch_lib::get_codex_config_path())
        .expect("read restored config");
    assert!(
        restored_config.contains("https://api.deepseek.com/v1")
            && restored_config.contains("deepseek-key"),
        "disabling takeover should restore the selected DeepSeek live config"
    );
    assert!(
        !restored_config.contains("PROXY_MANAGED"),
        "restored live config must not keep the proxy placeholder"
    );
}

#[test]
fn provider_service_switch_codex_default_removes_auth_json_when_preservation_off() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    // Intentionally do NOT enable preservation: this locks the default opt-out
    // behavior where a third-party switch deletes auth.json outright — the
    // official OAuth login is not preserved, and the third-party key never
    // lands there either (it travels as the provider-scoped bearer token in
    // config.toml). It is the dual of
    // `provider_service_switch_codex_preserves_oauth_and_backfills_api_key_from_live_token`.
    let _home = ensure_test_home();

    let live_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "access_token": "official-oauth-token",
            "account_id": "acct-1"
        }
    });
    let legacy_config = r#"model_provider = "rightcode"
model = "gpt-5.4"

[model_providers.rightcode]
name = "RightCode"
base_url = "https://rightcode.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#;
    write_codex_live_atomic(&live_auth, Some(legacy_config))
        .expect("seed existing Codex OAuth live config");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "legacy-provider".to_string();
        manager.providers.insert(
            "legacy-provider".to_string(),
            Provider::with_id(
                "legacy-provider".to_string(),
                "RightCode".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "rightcode-key"},
                    "config": legacy_config
                }),
                None,
            ),
        );
        manager.providers.insert(
            "third-party".to_string(),
            Provider::with_id(
                "third-party".to_string(),
                "AiHubMix".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "third-party-key"},
                    "config": r#"model_provider = "aihubmix"
model = "gpt-5.4"

[model_providers.aihubmix]
name = "AiHubMix"
base_url = "https://aihubmix.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "third-party")
        .expect("switch to third-party provider should succeed");

    assert!(
        !cc_switch_lib::get_codex_auth_path().exists(),
        "default (preservation off) must delete auth.json on a third-party switch — \
         the official login goes away and the key rides in config.toml instead"
    );
    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        live_config.contains("experimental_bearer_token = \"third-party-key\""),
        "the third-party key must be injected as the provider-scoped bearer token; got:\n{live_config}"
    );
}

#[test]
fn provider_service_switch_codex_remote_catalog_writes_url_and_skips_auth_and_json_catalog() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let third_party_config = r#"model_provider = "custom"
model = "gpt-5.4"

[model_providers.custom]
name = "Relay"
base_url = "https://api.relay.example/v1"
wire_api = "responses"
requires_openai_auth = false
"#;

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "third-party".to_string(),
            Provider::with_id(
                "third-party".to_string(),
                "Relay".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "third-party-key"},
                    "config": third_party_config,
                    "modelCatalog": { "useRemoteCatalogUrl": true }
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "third-party")
        .expect("switch to third-party with remote catalog should succeed");

    assert!(
        !cc_switch_lib::get_codex_auth_path().exists(),
        "remote catalog mode must not write the third-party key into auth.json"
    );

    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        live_config
            .contains("model_catalog_url = \"https://api.relay.example/v1/models?format=codex\""),
        "model_catalog_url must be written; got:\n{live_config}"
    );
    assert!(
        live_config.contains("experimental_bearer_token = \"third-party-key\""),
        "experimental_bearer_token must be set; got:\n{live_config}"
    );
    let catalog_path = cc_switch_lib::get_codex_config_path()
        .parent()
        .expect("codex config dir")
        .join("cc-switch-model-catalog.json");
    assert!(
        !catalog_path.exists(),
        "remote catalog mode must not write cc-switch-model-catalog.json"
    );
    assert!(
        !live_config.contains("model_catalog_json"),
        "live must not point at a local catalog file; got:\n{live_config}"
    );
}

/// 开关打开保存、再关掉保存：投影生成的 `model_catalog_url` 不进行，关掉后 live 也不再有；
/// 行里本来就写着的地址（深链接导入、手写）关掉开关照样留着。
#[test]
fn codex_editor_remote_catalog_toggle_off_drops_only_the_generated_url() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let config = |extra: &str| {
        format!(
            "model_provider = \"custom\"\nmodel = \"gpt-5.4\"\n\n[model_providers.custom]\nname = \"Relay\"\nbase_url = \"https://api.relay.example/v1\"\nwire_api = \"responses\"\n{extra}"
        )
    };
    let generated = "model_catalog_url = \"https://api.relay.example/v1/models?format=codex\"\n";
    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        for (id, extra) in [("generated", ""), ("own-url", generated)] {
            manager.providers.insert(
                id.to_string(),
                Provider::with_id(
                    id.to_string(),
                    "Relay".to_string(),
                    json!({
                        "auth": {"OPENAI_API_KEY": "third-party-key"},
                        "config": config(extra),
                        "modelCatalog": { "useRemoteCatalogUrl": true }
                    }),
                    None,
                ),
            );
        }
    }
    let state = create_test_state_with_config(&initial_config).expect("create test state");

    let save = |id: &str, remote: bool| {
        let row = state
            .db
            .get_provider_by_id(id, &AppType::Codex)
            .expect("read provider")
            .expect("provider exists");
        let view = ProviderService::editor_view(&state, AppType::Codex, &row.settings_config, None)
            .expect("editor view");
        let mut edited = view.settings.clone();
        edited["modelCatalog"] = if remote {
            json!({ "useRemoteCatalogUrl": true })
        } else {
            json!({})
        };
        let mut provider = row.clone();
        provider.settings_config = edited;
        ProviderService::update_from_editor(
            &state,
            AppType::Codex,
            None,
            provider,
            Some(editor_save(&view.settings, "refuse")),
        )
        .expect("save editor");
        state
            .db
            .get_provider_by_id(id, &AppType::Codex)
            .expect("read provider")
            .expect("provider exists")
            .settings_config["config"]
            .as_str()
            .expect("config text")
            .to_string()
    };
    let live = || {
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml")
    };

    ProviderService::switch(&state, AppType::Codex, "generated").expect("switch");
    assert!(live().contains("model_catalog_url"), "{}", live());
    let row = save("generated", true);
    assert!(
        !row.contains("model_catalog_url"),
        "generated URL stays out of the row:\n{row}"
    );
    assert!(live().contains("model_catalog_url"), "{}", live());
    let row = save("generated", false);
    assert!(!row.contains("model_catalog_url"), "{row}");
    assert!(
        !live().contains("model_catalog_url"),
        "turning the switch off stops the remote catalog:\n{}",
        live()
    );

    ProviderService::switch(&state, AppType::Codex, "own-url").expect("switch");
    let row = save("own-url", false);
    assert!(
        row.contains("model_catalog_url"),
        "the row's own URL is kept:\n{row}"
    );
    assert!(live().contains("model_catalog_url"), "{}", live());
}

#[test]
fn provider_service_switch_codex_default_injects_bearer_token_into_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    // Preservation stays OFF (default). Since Codex 0.149 (openai/codex#39214)
    // custom providers no longer inherit ambient auth, so third-party switches
    // are config-only on every path: the key travels as a provider-scoped
    // `experimental_bearer_token` and auth.json is removed.
    let _home = ensure_test_home();

    let third_party_config = r#"model_provider = "aihubmix"
model = "gpt-5.4"

[model_providers.aihubmix]
name = "AiHubMix"
base_url = "https://aihubmix.example/v1"
wire_api = "responses"
requires_openai_auth = false
"#;

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "third-party".to_string(),
            Provider::with_id(
                "third-party".to_string(),
                "AiHubMix".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "third-party-key"},
                    "config": third_party_config
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "third-party")
        .expect("switch to third-party provider should succeed");

    assert!(
        !cc_switch_lib::get_codex_auth_path().exists(),
        "third-party switches are config-only: no auth.json is written"
    );

    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        live_config.contains("experimental_bearer_token = \"third-party-key\""),
        "default switch must inject the API key into config.toml so Codex >= 0.149 \
         custom providers authenticate (openai/codex#39214); got:\n{live_config}"
    );
}

#[test]
fn provider_service_switch_codex_preserved_login_rejects_empty_third_party_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    // Preservation ON + third-party provider with an empty config: auth.json is
    // not written, and an empty config.toml has no provider table to carry the
    // bearer token, so the API key has nowhere to land while the official
    // OAuth login stays live — Codex would silently fall back to the official
    // provider and bill the ChatGPT account. The switch must be refused, as it
    // was before the bearer-token injection change.
    let _home = ensure_test_home();
    enable_codex_official_auth_preservation();

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "empty-config".to_string(),
            Provider::with_id(
                "empty-config".to_string(),
                "EmptyConfig".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "third-party-key"},
                    "config": ""
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    let err = ProviderService::switch(&state, AppType::Codex, "empty-config").expect_err(
        "switching to an empty-config third-party provider with preservation on must fail",
    );
    assert!(
        err.to_string().contains("config.toml"),
        "error should explain the missing config.toml, got: {err}"
    );
}

#[test]
fn provider_service_switch_codex_preserved_login_normalizes_legacy_reroute_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    // Preservation ON + a legacy-shape third-party config (top-level
    // openai_base_url rerouting the built-in `openai` provider): the shape
    // has no provider table to carry the bearer token — since 0.149 the
    // built-in provider would keep using the preserved official OAuth from
    // auth.json and send it to the third-party base URL. The switch must
    // normalize the config into the custom table with the key
    // injected, leaving the official login untouched.
    let _home = ensure_test_home();
    enable_codex_official_auth_preservation();

    let live_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "access_token": "official-oauth-token",
            "account_id": "acct-1"
        }
    });
    write_codex_live_atomic(&live_auth, Some("")).expect("seed official OAuth live config");

    let legacy_shape_config = r#"model_provider = "openai"
model = "gpt-5.4"
openai_base_url = "https://relay.example/v1"
"#;

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "legacy-shape".to_string(),
            Provider::with_id(
                "legacy-shape".to_string(),
                "LegacyShape".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "third-party-key"},
                    "config": legacy_shape_config
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "legacy-shape")
        .expect("legacy reroute shape must be normalized, not rejected");

    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        !live_config.contains("openai_base_url"),
        "the top-level reroute must be rewritten away; got:\n{live_config}"
    );
    assert!(
        live_config.contains("[model_providers.custom]")
            && live_config.contains("base_url = \"https://relay.example/v1\"")
            && live_config.contains("experimental_bearer_token = \"third-party-key\""),
        "routing and key must move into the custom provider table; got:\n{live_config}"
    );

    let auth_value: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read auth.json");
    assert_eq!(
        auth_value
            .pointer("/tokens/access_token")
            .and_then(|v| v.as_str()),
        Some("official-oauth-token"),
        "the preserved official OAuth login must stay untouched"
    );
}

#[test]
fn provider_service_switch_codex_preserved_login_normalizes_config_carried_token() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    // Same legacy reroute shape, but the key sits in the config text itself
    // (raw-edited provider with `auth = {}`): normalization must see
    // config-carried tokens too, not only auth.OPENAI_API_KEY, and the
    // injected token must land inside the rewritten provider table.
    let _home = ensure_test_home();
    enable_codex_official_auth_preservation();

    let raw_edited_config = r#"model_provider = "openai"
model = "gpt-5.4"
openai_base_url = "https://relay.example/v1"
experimental_bearer_token = "config-carried-key"
"#;

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "raw-edited".to_string(),
            Provider::with_id(
                "raw-edited".to_string(),
                "RawEdited".to_string(),
                json!({
                    "auth": {},
                    "config": raw_edited_config
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "raw-edited")
        .expect("legacy reroute with a config-carried token must be normalized");

    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        !live_config.contains("openai_base_url"),
        "the top-level reroute must be rewritten away; got:\n{live_config}"
    );
    assert!(
        live_config.contains("[model_providers.custom]"),
        "the custom provider table must be created; got:\n{live_config}"
    );
    assert_eq!(
        cc_switch_lib::extract_codex_experimental_bearer_token(&live_config).as_deref(),
        Some("config-carried-key"),
        "the config-carried key must resolve for the rewritten provider; got:\n{live_config}"
    );
}

#[test]
fn provider_service_switch_codex_default_normalizes_legacy_reroute_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    // Same legacy shape with preservation OFF (default): the switch is
    // config-only on every path, so instead of feeding the built-in
    // provider's ambient auth through auth.json the shape is normalized into
    // a custom table and auth.json is removed.
    let _home = ensure_test_home();

    let legacy_shape_config = r#"model_provider = "openai"
model = "gpt-5.4"
openai_base_url = "https://relay.example/v1"
"#;

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "legacy-shape".to_string(),
            Provider::with_id(
                "legacy-shape".to_string(),
                "LegacyShape".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "third-party-key"},
                    "config": legacy_shape_config
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "legacy-shape")
        .expect("default-path switch must normalize the legacy ambient-auth shape");

    assert!(
        !cc_switch_lib::get_codex_auth_path().exists(),
        "third-party switches are config-only: no auth.json is written"
    );
    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        !live_config.contains("openai_base_url")
            && live_config.contains("[model_providers.custom]")
            && live_config.contains("experimental_bearer_token = \"third-party-key\""),
        "routing and key must move into the custom provider table; got:\n{live_config}"
    );
}

#[test]
fn provider_service_switch_codex_preserved_login_rejects_keyless_official_auth_fallback() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    // Preservation ON + a header-auth card with NO API key anywhere
    // (`auth = {}`) whose config also sets `requires_openai_auth = true`:
    // there is no token to inject, so Codex 0.149 resolves auth from the
    // preserved official OAuth in auth.json and applies it AFTER provider
    // headers — the explicit Authorization header is overwritten and the
    // ChatGPT access token + account id go to the third-party endpoint.
    // The switch must be refused (fail closed).
    let _home = ensure_test_home();
    enable_codex_official_auth_preservation();

    let header_auth_with_fallback = r#"model_provider = "custom"
model = "gpt-5.4"

[model_providers.custom]
name = "Custom"
base_url = "https://relay.example/v1"
wire_api = "responses"
requires_openai_auth = true
http_headers = { Authorization = "Bearer explicit-header-token" }
"#;

    let good_config = r#"model_provider = "good"
model = "gpt-5.4"

[model_providers.good]
name = "Good"
base_url = "https://good.example/v1"
wire_api = "responses"
"#;

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "good".to_string(),
            Provider::with_id(
                "good".to_string(),
                "Good".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "sk-good"},
                    "config": good_config
                }),
                None,
            ),
        );
        manager.providers.insert(
            "header-auth".to_string(),
            Provider::with_id(
                "header-auth".to_string(),
                "HeaderAuth".to_string(),
                json!({
                    "auth": {},
                    "config": header_auth_with_fallback
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "good").expect("switch to the good provider");

    ProviderService::switch(&state, AppType::Codex, "header-auth").expect_err(
        "preservation-on switch must fail when a keyless config falls back to the official auth",
    );

    // The refusal happens in the pre-commit preflight: current must not move,
    // otherwise the next switch would backfill the good provider's live
    // config into the refused card's DB row.
    let current = state
        .db
        .get_current_provider(&AppType::Codex)
        .expect("read current provider");
    assert_eq!(
        current.as_deref(),
        Some("good"),
        "a refused switch must leave current on the previous provider"
    );
}

#[test]
fn provider_service_switch_codex_preserved_login_allows_keyless_header_auth_provider() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    // Same keyless header-auth card WITHOUT the fallback flag: 0.149 resolves
    // this provider as unauthenticated, provider headers survive untouched,
    // and the third-party key in http_headers.Authorization does the auth.
    // This legitimate shape must keep switching under preservation.
    let _home = ensure_test_home();
    enable_codex_official_auth_preservation();

    let header_auth_config = r#"model_provider = "custom"
model = "gpt-5.4"

[model_providers.custom]
name = "Custom"
base_url = "https://relay.example/v1"
wire_api = "responses"
http_headers = { Authorization = "Bearer explicit-header-token" }
"#;

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "header-auth".to_string(),
            Provider::with_id(
                "header-auth".to_string(),
                "HeaderAuth".to_string(),
                json!({
                    "auth": {},
                    "config": header_auth_config
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "header-auth")
        .expect("preservation-on switch must keep supporting keyless header-auth providers");

    let config_text =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        config_text.contains("Authorization = \"Bearer explicit-header-token\""),
        "the provider's own Authorization header must be written verbatim; got:\n{config_text}"
    );
    assert!(
        !config_text.contains("experimental_bearer_token"),
        "no token exists, nothing must be injected; got:\n{config_text}"
    );
}

#[test]
fn provider_service_switch_codex_supports_official_login_provider_without_auth_write() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let live_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "access_token": "official-oauth-token",
            "account_id": "acct-official"
        }
    });
    write_codex_live_atomic(&live_auth, Some("")).expect("seed official OAuth live config");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "legacy-provider".to_string();
        manager.providers.insert(
            "legacy-provider".to_string(),
            Provider::with_id(
                "legacy-provider".to_string(),
                "Legacy".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "legacy-key"},
                    "config": r#"model_provider = "legacy"

[model_providers.legacy]
name = "Legacy"
base_url = "https://legacy.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#
                }),
                None,
            ),
        );
        let official_provider = Provider::with_id(
            "codex-official".to_string(),
            "OpenAI Official".to_string(),
            json!({
                "auth": {},
                "config": ""
            }),
            None,
        );
        manager
            .providers
            .insert("codex-official".to_string(), official_provider);
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "codex-official")
        .expect("switch to official provider should succeed without API key");

    let auth_value: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read auth.json");
    assert_eq!(
        auth_value.get("auth_mode").and_then(|v| v.as_str()),
        Some("chatgpt")
    );
    assert!(
        auth_value
            .get("OPENAI_API_KEY")
            .is_some_and(|v| v.is_null()),
        "official provider switching should keep OPENAI_API_KEY null"
    );
    assert_eq!(
        auth_value
            .pointer("/tokens/access_token")
            .and_then(|v| v.as_str()),
        Some("official-oauth-token"),
        "official provider should preserve the existing ChatGPT OAuth token"
    );

    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        !live_config.contains("experimental_bearer_token"),
        "official login provider has no API key to inject"
    );
}

#[test]
fn provider_service_switch_codex_official_clears_stale_third_party_auth() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    // preservation stays OFF (default). Versions before the key moved into
    // config.toml wrote the third-party key into live auth.json; that residue
    // is what this test expects the official switch to clean up.
    let _home = ensure_test_home();

    let third_party_config = r#"model_provider = "aihubmix"
model = "gpt-5.4"

[model_providers.aihubmix]
name = "AiHubMix"
base_url = "https://aihubmix.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#;
    // The residue is the row's own key: only a key some third-party row
    // carries is provably CC Switch's to delete (a user's own
    // `codex login --api-key` login is left alone).
    let live_auth = json!({ "OPENAI_API_KEY": "old-db-key" });
    write_codex_live_atomic(&live_auth, Some(third_party_config))
        .expect("seed third-party live config");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "third-party".to_string();
        manager.providers.insert(
            "third-party".to_string(),
            Provider::with_id(
                "third-party".to_string(),
                "AiHubMix".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "old-db-key"},
                    "config": third_party_config
                }),
                None,
            ),
        );
        let mut official_provider = Provider::with_id(
            "official-provider".to_string(),
            "OpenAI Official".to_string(),
            json!({
                "auth": {},
                "config": ""
            }),
            None,
        );
        official_provider.category = Some("official".to_string());
        manager
            .providers
            .insert("official-provider".to_string(), official_provider);
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "official-provider")
        .expect("switch to official provider should succeed");

    assert!(
        !cc_switch_lib::get_codex_auth_path().exists(),
        "switching to a material-less official provider must delete the stale \
         third-party auth.json so Codex shows its login screen"
    );

    let providers = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("read providers after switch");
    assert_eq!(
        providers
            .get("third-party")
            .expect("third-party provider exists")
            .settings_config
            .pointer("/auth/OPENAI_API_KEY")
            .and_then(|v| v.as_str()),
        Some("old-db-key"),
        "the outgoing row is never rewritten from live"
    );

    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        !live_config.contains("experimental_bearer_token"),
        "official provider has no API key to inject"
    );
}

/// #10195: a login made with `codex login --with-api-key` is imported as the
/// non-official `default` row. Its key is the user's own login, not a key a
/// third-party route ever wrote, so the first switch to a relay must stash it
/// (or keep it with preservation on) and switching back to the official card
/// must restore it.
fn seed_api_key_login_and_switch_to_relay(preserve: bool) -> cc_switch_lib::AppState {
    let live_auth = json!({ "OPENAI_API_KEY": "sk-user-own-login" });
    write_codex_live_atomic(&live_auth, Some("model = \"gpt-5.4\"\n")).expect("seed API-key login");
    if preserve {
        enable_codex_official_auth_preservation();
    }

    let state = create_test_state().expect("create test state");
    assert!(import_default_config_test_hook(&state, AppType::Codex).expect("import live"));
    let imported = state
        .db
        .get_provider_by_id("default", &AppType::Codex)
        .expect("read default row")
        .expect("default row imported");
    assert_eq!(imported.category.as_deref(), Some("custom"));

    let relay = Provider::with_id(
        "relay".to_string(),
        "Relay".to_string(),
        json!({
            "auth": {"OPENAI_API_KEY": "sk-relay"},
            "config": "model_provider = \"relay\"\nmodel = \"gpt-5.4\"\n\n[model_providers.relay]\nname = \"Relay\"\nbase_url = \"https://relay.example/v1\"\nwire_api = \"responses\"\n"
        }),
        None,
    );
    state
        .db
        .save_provider(&AppType::Codex, &relay)
        .expect("save relay");
    let mut official = Provider::with_id(
        "official-provider".to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "" }),
        None,
    );
    official.category = Some("official".to_string());
    state
        .db
        .save_provider(&AppType::Codex, &official)
        .expect("save official");

    ProviderService::switch(&state, AppType::Codex, "relay").expect("switch to relay");
    state
}

fn live_codex_api_key() -> Option<String> {
    let path = cc_switch_lib::get_codex_auth_path();
    if !path.exists() {
        return None;
    }
    let auth: serde_json::Value = read_json_file(&path).expect("read auth.json");
    auth.get("OPENAI_API_KEY")
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

#[test]
fn provider_service_codex_api_key_login_is_stashed_and_restored() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let state = seed_api_key_login_and_switch_to_relay(false);
    assert_eq!(
        live_codex_api_key(),
        None,
        "preservation off: no auth.json next to the third-party route"
    );

    ProviderService::switch(&state, AppType::Codex, "official-provider")
        .expect("switch to official");
    assert_eq!(
        live_codex_api_key().as_deref(),
        Some("sk-user-own-login"),
        "the stashed API-key login comes back on the official card"
    );
}

#[test]
fn provider_service_switch_codex_official_clears_legacy_reroute_residue() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    // A row that reroutes the built-in provider through a top-level
    // `openai_base_url` is a third-party route too: older versions wrote its
    // key into auth.json, so that key is residue, not the user's login.
    let legacy_config = "model = \"gpt-5.4\"\nopenai_base_url = \"https://relay.example/v1\"\n";
    write_codex_live_atomic(
        &json!({ "OPENAI_API_KEY": "legacy-key" }),
        Some(legacy_config),
    )
    .expect("seed legacy live config");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "legacy".to_string();
        manager.providers.insert(
            "legacy".to_string(),
            Provider::with_id(
                "legacy".to_string(),
                "Legacy relay".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "legacy-key"},
                    "config": legacy_config
                }),
                None,
            ),
        );
        let mut official = Provider::with_id(
            "official-provider".to_string(),
            "OpenAI Official".to_string(),
            json!({ "auth": {}, "config": "" }),
            None,
        );
        official.category = Some("official".to_string());
        manager
            .providers
            .insert("official-provider".to_string(), official);
    }
    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "official-provider")
        .expect("switch to official");
    assert_eq!(
        live_codex_api_key(),
        None,
        "the legacy relay key must not be kept as the official login"
    );
}

#[test]
fn provider_service_codex_api_key_login_survives_relay_switch_with_preservation() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let _state = seed_api_key_login_and_switch_to_relay(true);
    assert_eq!(
        live_codex_api_key().as_deref(),
        Some("sk-user-own-login"),
        "preservation on: the user's own login stays in place"
    );
}

#[test]
fn provider_service_reswitch_current_official_keeps_live_auth() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    // Re-selecting the already-current provider performs no backfill, so the
    // cleanup must not run either: without a fresh DB copy of whatever sits
    // in live auth.json, deleting it would destroy the only copy.
    let live_auth = json!({ "OPENAI_API_KEY": "residue-key" });
    write_codex_live_atomic(&live_auth, Some("")).expect("seed live config");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "official-provider".to_string();
        let mut official_provider = Provider::with_id(
            "official-provider".to_string(),
            "OpenAI Official".to_string(),
            json!({
                "auth": {},
                "config": ""
            }),
            None,
        );
        official_provider.category = Some("official".to_string());
        manager
            .providers
            .insert("official-provider".to_string(), official_provider);
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "official-provider")
        .expect("re-switch to current official provider should succeed");

    let auth_value: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("auth.json must survive");
    assert_eq!(
        auth_value.get("OPENAI_API_KEY").and_then(|v| v.as_str()),
        Some("residue-key"),
        "no backfill happened, so live auth.json must be left untouched"
    );
}

#[test]
fn read_codex_live_settings_tolerates_missing_auth_when_config_file_exists() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    assert!(
        cc_switch_lib::read_codex_live_settings().is_err(),
        "both files missing is still 'no live install'"
    );

    // auth.json deleted + empty config.toml is the exact state the official
    // switch cleanup leaves behind; it must stay readable or the next
    // backfill / hot switch would treat Codex as uninstalled.
    let config_path = cc_switch_lib::get_codex_config_path();
    std::fs::create_dir_all(config_path.parent().expect("codex dir")).expect("create codex dir");
    std::fs::write(&config_path, "").expect("write empty config.toml");

    let live = cc_switch_lib::read_codex_live_settings()
        .expect("config file present but empty must be readable");
    assert_eq!(live.get("auth"), Some(&json!({})));
    assert_eq!(live.get("config").and_then(|v| v.as_str()), Some(""));
}

#[test]
fn reapply_codex_official_live_rewrites_only_the_session_routing() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let live_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": { "access_token": "official-oauth-token", "account_id": "acct" }
    });
    // live 里已有用户的 MCP 和其他设置：开关只改选路，其余字节不碰。
    let user_part =
        "approval_policy = \"on-request\"\n\n[mcp_servers.echo-server]\ncommand = \"echo\"\n";
    write_codex_live_atomic(&live_auth, Some(user_part)).expect("seed official live");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        let mut official = Provider::with_id(
            "official-provider".to_string(),
            "Official".to_string(),
            json!({ "auth": {}, "config": "" }),
            None,
        );
        official.category = Some("official".to_string());
        manager
            .providers
            .insert("official-provider".to_string(), official);
    }
    let state = create_test_state_with_config(&initial_config).expect("create test state");
    ProviderService::switch(&state, AppType::Codex, "official-provider")
        .expect("switch to official provider");

    // 坏掉的 ~/.claude.json 和 Codex 无关，不能挡住开关，也不能被碰。
    let claude_json = cc_switch_lib::get_claude_mcp_path();
    std::fs::write(&claude_json, "{ not valid json").expect("seed broken claude json");

    let set_unify = |on: bool| {
        cc_switch_lib::update_settings(cc_switch_lib::AppSettings {
            unify_codex_session_history: on,
            ..Default::default()
        })
        .expect("update settings");
    };
    let read_live = || {
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml")
    };

    set_unify(true);
    assert!(cc_switch_lib::reapply_current_codex_official_live(&state).expect("reapply"));
    let unified = read_live();
    let doc: toml::Value = toml::from_str(&unified).expect("parse");
    assert_eq!(doc["model_provider"].as_str(), Some("custom"), "{unified}");
    assert_eq!(
        doc["model_providers"]["custom"]["requires_openai_auth"].as_bool(),
        Some(true),
        "the unified bucket is the official mirror: {unified}"
    );
    assert!(
        unified.contains("[mcp_servers.echo-server]") && unified.contains("approval_policy"),
        "{unified}"
    );

    set_unify(false);
    assert!(cc_switch_lib::reapply_current_codex_official_live(&state).expect("reapply"));
    let direct = read_live();
    let doc: toml::Value = toml::from_str(&direct).expect("parse");
    assert!(doc.get("model_provider").is_none(), "{direct}");
    assert!(direct.contains("[mcp_servers.echo-server]"), "{direct}");

    assert_eq!(
        std::fs::read_to_string(&claude_json).expect("read claude json"),
        "{ not valid json"
    );
    assert_eq!(
        read_json_file::<serde_json::Value>(&cc_switch_lib::get_codex_auth_path())
            .expect("read auth.json"),
        live_auth,
        "the official login is never touched"
    );
}

/// 切换供应商与 reapply 是同一类场景：live 整体重写后只需重投影本应用
/// 的 MCP。历史实现走全量 sync_all_enabled + `?`，损坏的 ~/.claude.json
/// 会让"切 Codex"直接报切换失败——而此时 DB is_current 与 live 都已
/// 落盘，切换事实上成功，报错只制造分裂假象。
#[test]
fn switch_codex_ignores_a_broken_claude_json() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    write_codex_live_atomic(&json!({ "OPENAI_API_KEY": "sk-old" }), Some(""))
        .expect("seed codex live");

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "p".to_string(),
            Provider::with_id(
                "p".to_string(),
                "P".to_string(),
                json!({
                    "auth": { "OPENAI_API_KEY": "sk-p" },
                    "config": "model = \"gpt-5.5\"\n"
                }),
                None,
            ),
        );
    }
    let servers = config.mcp.servers.get_or_insert_with(Default::default);
    servers.insert(
        "echo-server".into(),
        McpServer {
            id: "echo-server".into(),
            name: "Echo Server".into(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: false,
                codex: true,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                mcode: false,
                kimi: false,
                copilot: false,
                codebuddy: false,
                zcode: false,
                qoder: false,
                stepcode: false,
                dsh: false,
                workbuddy: false,
                pi: false,
                omp: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    );

    let state = create_test_state_with_config(&config).expect("create test state");

    // 坏 JSON 能通过 should_sync_claude_mcp 门控（文件存在即过），
    // 但 read_mcp_servers_map 解析必然报错；codex-only 服务器也会
    // 触发 claude 的 remove 分支去读这个文件。
    let claude_json = cc_switch_lib::get_claude_mcp_path();
    std::fs::write(&claude_json, "{ not valid json").expect("seed broken claude json");

    ProviderService::switch(&state, AppType::Codex, "p")
        .expect("broken ~/.claude.json must not fail an unrelated codex switch");

    let live = std::fs::read_to_string(cc_switch_lib::get_codex_config_path())
        .expect("read config.toml after switch");
    assert!(live.contains("gpt-5.5"), "{live}");

    let claude_after = std::fs::read_to_string(&claude_json).expect("read claude json");
    assert_eq!(
        claude_after, "{ not valid json",
        "a Codex switch must not touch claude's live file"
    );
}

/// sync_all_enabled 的全量语义（配置导入 / 云同步恢复）：单个应用的
/// live 损坏不阻断其余应用的投影，但失败必须聚合上报——调用方需要
/// 知道结果不完整。历史实现按 AppType::all() 顺序 `?` 短路，Claude
/// 排在 Codex 前面，一份坏 ~/.claude.json 会让所有后续应用的 MCP
/// 状态永远陈旧。
#[test]
fn sync_all_enabled_reports_broken_app_but_projects_the_rest() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    write_codex_live_atomic(&json!({ "OPENAI_API_KEY": "sk" }), Some("")).expect("seed codex live");

    let mut config = MultiAppConfig::default();
    let servers = config.mcp.servers.get_or_insert_with(Default::default);
    servers.insert(
        "echo-server".into(),
        McpServer {
            id: "echo-server".into(),
            name: "Echo Server".into(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: false,
                codex: true,
                gemini: false,
                grokbuild: false,
                opencode: false,
                hermes: false,
                mcode: false,
                kimi: false,
                copilot: false,
                codebuddy: false,
                zcode: false,
                qoder: false,
                stepcode: false,
                dsh: false,
                workbuddy: false,
                pi: false,
                omp: false,
            },
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        },
    );

    let state = create_test_state_with_config(&config).expect("create test state");

    let claude_json = cc_switch_lib::get_claude_mcp_path();
    std::fs::write(&claude_json, "{ not valid json").expect("seed broken claude json");

    let err = cc_switch_lib::McpService::sync_all_enabled(&state)
        .expect_err("broken claude live must surface as an aggregated error");
    let message = err.to_string();
    assert!(
        message.contains("claude"),
        "aggregated error should name the failing app, got: {message}"
    );

    // Claude 的失败不能阻断 Codex：best-effort 必须继续投影其余应用。
    let live = std::fs::read_to_string(cc_switch_lib::get_codex_config_path())
        .expect("read config.toml after sync_all_enabled");
    assert!(
        live.contains("mcp_servers.echo-server"),
        "codex projection must proceed despite the broken claude file, got: {live}"
    );
}

#[test]
fn provider_service_switch_codex_official_accounts_write_auth_json() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let live_auth_a = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "access_token": "official-a-live-token",
            "account_id": "acct-a"
        }
    });
    write_codex_live_atomic(&live_auth_a, Some("")).expect("seed official account A live auth");

    let mut official_a = Provider::with_id(
        "official-a".to_string(),
        "Official A".to_string(),
        json!({
            "auth": {
                "auth_mode": "chatgpt",
                "OPENAI_API_KEY": null,
                "tokens": {
                    "access_token": "stale-a-token",
                    "account_id": "acct-a"
                }
            },
            "config": ""
        }),
        None,
    );
    official_a.category = Some("official".to_string());

    let mut official_b = Provider::with_id(
        "official-b".to_string(),
        "Official B".to_string(),
        json!({
            "auth": {
                "auth_mode": "chatgpt",
                "OPENAI_API_KEY": null,
                "tokens": {
                    "access_token": "official-b-token",
                    "account_id": "acct-b"
                }
            },
            "config": ""
        }),
        None,
    );
    official_b.category = Some("official".to_string());

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "official-a".to_string();
        manager
            .providers
            .insert("official-a".to_string(), official_a);
        manager
            .providers
            .insert("official-b".to_string(), official_b);
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "official-b")
        .expect("switch to official account B should write auth.json");
    let auth_b: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read auth B");
    assert_eq!(
        auth_b
            .pointer("/tokens/access_token")
            .and_then(|v| v.as_str()),
        Some("official-b-token"),
        "switching official accounts must replace auth.json with the selected account"
    );

    ProviderService::switch(&state, AppType::Codex, "official-a")
        .expect("switch back to official account A should use backfilled live auth");
    let auth_a: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read auth A");
    assert_eq!(
        auth_a
            .pointer("/tokens/access_token")
            .and_then(|v| v.as_str()),
        Some("official-a-live-token"),
        "backfill should preserve account A's latest live token for later official switches"
    );
}

#[test]
fn provider_service_switch_codex_backfill_keeps_provider_specific_model_provider_id() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let legacy_auth = json!({ "OPENAI_API_KEY": "rightcode-key" });
    let provider_a_config = r#"model_provider = "rightcode"
model = "gpt-5.4"

[model_providers.rightcode]
name = "RightCode"
base_url = "https://rightcode.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#;
    write_codex_live_atomic(&legacy_auth, Some(provider_a_config))
        .expect("seed existing codex live config");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "provider-a".to_string();
        manager.providers.insert(
            "provider-a".to_string(),
            Provider::with_id(
                "provider-a".to_string(),
                "RightCode".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "rightcode-key"},
                    "config": provider_a_config
                }),
                None,
            ),
        );
        manager.providers.insert(
            "provider-b".to_string(),
            Provider::with_id(
                "provider-b".to_string(),
                "AiHubMix".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "aihubmix-key"},
                    "config": r#"model_provider = "aihubmix"
model = "gpt-5.4"
profile = "work"

[model_providers.aihubmix]
name = "AiHubMix"
base_url = "https://aihubmix.example/v1"
wire_api = "responses"
requires_openai_auth = true

[profiles.work]
model_provider = "aihubmix"
model = "gpt-5.4"
"#
                }),
                None,
            ),
        );
        manager.providers.insert(
            "provider-c".to_string(),
            Provider::with_id(
                "provider-c".to_string(),
                "Vendor C".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "vendor-c-key"},
                    "config": r#"model_provider = "vendor_c"
model = "gpt-5.4"

[model_providers.vendor_c]
name = "Vendor C"
base_url = "https://vendor-c.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#
                }),
                None,
            ),
        );
    }

    let state = create_test_state_with_config(&initial_config).expect("create test state");

    ProviderService::switch(&state, AppType::Codex, "provider-b")
        .expect("switch to provider b should succeed");
    ProviderService::switch(&state, AppType::Codex, "provider-c")
        .expect("switch to provider c should succeed");

    let providers = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("read providers after switches");
    let provider_b_config = providers
        .get("provider-b")
        .expect("provider b exists")
        .settings_config
        .get("config")
        .and_then(|v| v.as_str())
        .expect("provider b config");
    let parsed: toml::Value = toml::from_str(provider_b_config).expect("parse provider b config");

    assert_eq!(
        parsed.get("model_provider").and_then(|v| v.as_str()),
        Some("aihubmix"),
        "backfill should restore provider b's storage-specific model_provider id"
    );
    assert!(
        parsed
            .get("model_providers")
            .and_then(|v| v.get("aihubmix"))
            .is_some(),
        "provider b should keep its own model_providers table after backfill"
    );
    assert_eq!(
        parsed
            .get("profiles")
            .and_then(|v| v.get("work"))
            .and_then(|v| v.get("model_provider"))
            .and_then(|v| v.as_str()),
        Some("aihubmix"),
        "profile overrides should be restored to provider b's storage-specific id"
    );
}

#[test]
fn sync_current_provider_for_app_leaves_the_proxy_contract_alone() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Claude)
            .expect("claude manager");
        manager.current = "current-provider".to_string();

        let mut provider = Provider::with_id(
            "current-provider".to_string(),
            "Current".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_AUTH_TOKEN": "real-token",
                    "ANTHROPIC_BASE_URL": "https://claude.example"
                }
            }),
            None,
        );
        provider.meta = Some(ProviderMeta {
            common_config_enabled: Some(true),
            ..Default::default()
        });

        manager
            .providers
            .insert("current-provider".to_string(), provider);
    }

    let state = create_test_state_with_config(&config).expect("create test state");
    state
        .db
        .set_config_snippet(
            &AppType::Claude,
            Some(r#"{ "includeCoAuthoredBy": false }"#.to_string()),
        )
        .expect("set common config snippet");

    let settings_path = get_claude_settings_path();
    std::fs::create_dir_all(settings_path.parent().expect("settings dir")).expect("create dir");
    std::fs::write(
        &settings_path,
        r#"{"env":{"ANTHROPIC_BASE_URL":"https://claude.example","ANTHROPIC_AUTH_TOKEN":"real-token"}}"#,
    )
    .expect("seed live settings");

    let rt = tokio::runtime::Runtime::new().expect("create tokio runtime");
    rt.block_on(async {
        let mut proxy_config = state
            .db
            .get_global_proxy_config()
            .await
            .expect("get proxy config");
        proxy_config.listen_port = 0;
        state
            .db
            .update_global_proxy_config(proxy_config)
            .await
            .expect("use ephemeral proxy port");
        cc_switch_lib::mode::controller::enter(&state, &AppType::Claude, false)
            .await
            .expect("enter routing mode");
    });
    let contract_bytes = std::fs::read(&settings_path).expect("read proxy contract");

    ProviderService::sync_current_provider_for_app(&state, AppType::Claude)
        .expect("sync current provider should succeed");

    assert_eq!(
        std::fs::read(&settings_path).expect("read live settings after sync"),
        contract_bytes,
        "routing mode: syncing the routed provider must not rewrite live with its direct projection"
    );
    rt.block_on(cc_switch_lib::mode::controller::exit(
        &state,
        &AppType::Claude,
    ))
    .expect("leave routing mode");
}

#[test]
fn switch_codex_in_direct_mode_replaces_leftover_proxy_placeholders() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    enable_codex_official_auth_preservation();
    let _home = ensure_test_home();

    let oauth_auth = json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "access_token": "oauth-access",
            "id_token": "oauth-id"
        }
    });
    let old_provider_config = r#"model_provider = "deepseek"
model = "deepseek-chat"

[model_providers.deepseek]
name = "DeepSeek"
base_url = "https://api.deepseek.com/v1"
wire_api = "responses"
experimental_bearer_token = "old-key"
"#;
    let proxy_live_config = r#"model_provider = "deepseek"
model = "deepseek-chat"

[model_providers.deepseek]
name = "DeepSeek"
base_url = "http://127.0.0.1:15721/v1"
wire_api = "responses"
experimental_bearer_token = "PROXY_MANAGED"
"#;
    write_codex_live_atomic(&oauth_auth, Some(proxy_live_config))
        .expect("seed taken-over Codex live config");

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "old-provider".to_string();

        let mut old_provider = Provider::with_id(
            "old-provider".to_string(),
            "DeepSeek Old".to_string(),
            json!({
                "auth": {"OPENAI_API_KEY": "old-key"},
                "config": old_provider_config
            }),
            None,
        );
        old_provider.category = Some("custom".to_string());
        manager
            .providers
            .insert("old-provider".to_string(), old_provider);

        let mut new_provider = Provider::with_id(
            "new-provider".to_string(),
            "DeepSeek New".to_string(),
            json!({
                "auth": {"OPENAI_API_KEY": "new-key"},
                "config": r#"model_provider = "deepseek-new"
model = "deepseek-reasoner"

[model_providers.deepseek-new]
name = "DeepSeek New"
base_url = "https://new.deepseek.example/v1"
wire_api = "responses"
"#
            }),
            None,
        );
        new_provider.category = Some("custom".to_string());
        manager
            .providers
            .insert("new-provider".to_string(), new_provider);
    }

    let state = create_test_state_with_config(&config).expect("create test state");
    assert!(!cc_switch_lib::mode::current::is_proxy(&AppType::Codex));

    ProviderService::switch(&state, AppType::Codex, "new-provider")
        .expect("switch in direct mode writes the new provider");

    let auth_after: serde_json::Value =
        read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read auth.json");
    assert_eq!(
        auth_after, oauth_auth,
        "preserving the official login keeps OAuth auth.json"
    );

    let live_config =
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml");
    assert!(
        live_config.contains("https://new.deepseek.example/v1")
            && !live_config.contains("PROXY_MANAGED"),
        "a direct switch replaces leftover proxy placeholders: {live_config}"
    );
    let old_row = state
        .db
        .get_provider_by_id("old-provider", &AppType::Codex)
        .expect("read old provider")
        .expect("old provider exists");
    assert!(
        !old_row
            .settings_config
            .to_string()
            .contains("PROXY_MANAGED"),
        "leftover placeholders must not be backfilled into the outgoing provider"
    );
}

#[test]
fn explicitly_cleared_common_snippet_is_not_auto_extracted() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let state = create_test_state().expect("create test state");
    state
        .db
        .set_config_snippet_cleared(&AppType::Claude, true)
        .expect("mark snippet explicitly cleared");

    assert!(
        !state
            .db
            .should_auto_extract_config_snippet(&AppType::Claude)
            .expect("check auto-extract eligibility"),
        "explicitly cleared snippets should block auto-extraction"
    );

    state
        .db
        .set_config_snippet(&AppType::Claude, Some("{}".to_string()))
        .expect("set snippet");
    state
        .db
        .set_config_snippet_cleared(&AppType::Claude, false)
        .expect("clear explicit-empty marker");

    assert!(
        !state
            .db
            .should_auto_extract_config_snippet(&AppType::Claude)
            .expect("check auto-extract after snippet saved"),
        "existing snippets should also block auto-extraction"
    );
}

#[test]
fn legacy_common_config_migration_flag_roundtrip() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let state = create_test_state().expect("create test state");

    assert!(
        !state
            .db
            .is_legacy_common_config_migrated()
            .expect("initial migration flag"),
        "migration flag should default to false"
    );

    state
        .db
        .set_legacy_common_config_migrated(true)
        .expect("set migration flag");
    assert!(
        state
            .db
            .is_legacy_common_config_migrated()
            .expect("read migration flag"),
        "migration flag should persist once set"
    );

    state
        .db
        .set_legacy_common_config_migrated(false)
        .expect("clear migration flag");
    assert!(
        !state
            .db
            .is_legacy_common_config_migrated()
            .expect("read migration flag after clear"),
        "migration flag should be removable for tests/debugging"
    );
}

#[test]
fn switch_packycode_gemini_updates_security_selected_type() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Gemini)
            .expect("gemini manager");
        manager.current = "packy-gemini".to_string();
        manager.providers.insert(
            "packy-gemini".to_string(),
            Provider::with_id(
                "packy-gemini".to_string(),
                "PackyCode".to_string(),
                json!({
                    "env": {
                        "GEMINI_API_KEY": "pk-key",
                        "GOOGLE_GEMINI_BASE_URL": "https://www.packyapi.com"
                    }
                }),
                Some("https://www.packyapi.com".to_string()),
            ),
        );
    }

    let state = create_test_state_with_config(&config).expect("create test state");

    ProviderService::switch(&state, AppType::Gemini, "packy-gemini")
        .expect("switching to PackyCode Gemini should succeed");

    // Gemini security settings are written to ~/.gemini/settings.json, not ~/.cc-switch/settings.json
    let settings_path = home.join(".gemini").join("settings.json");
    assert!(
        settings_path.exists(),
        "Gemini settings.json should exist at {}",
        settings_path.display()
    );
    let raw = std::fs::read_to_string(&settings_path).expect("read gemini settings.json");
    let value: serde_json::Value =
        serde_json::from_str(&raw).expect("parse gemini settings.json after switch");

    assert_eq!(
        value
            .pointer("/security/auth/selectedType")
            .and_then(|v| v.as_str()),
        Some("gemini-api-key"),
        "PackyCode Gemini should set security.auth.selectedType"
    );
}

#[test]
fn packycode_partner_meta_triggers_security_flag_even_without_keywords() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Gemini)
            .expect("gemini manager");
        manager.current = "packy-meta".to_string();
        let mut provider = Provider::with_id(
            "packy-meta".to_string(),
            "Generic Gemini".to_string(),
            json!({
                "env": {
                    "GEMINI_API_KEY": "pk-meta",
                    "GOOGLE_GEMINI_BASE_URL": "https://generativelanguage.googleapis.com"
                }
            }),
            Some("https://example.com".to_string()),
        );
        provider.meta = Some(ProviderMeta {
            partner_promotion_key: Some("packycode".to_string()),
            ..ProviderMeta::default()
        });
        manager.providers.insert("packy-meta".to_string(), provider);
    }

    let state = create_test_state_with_config(&config).expect("create test state");

    ProviderService::switch(&state, AppType::Gemini, "packy-meta")
        .expect("switching to partner meta provider should succeed");

    // Gemini security settings are written to ~/.gemini/settings.json, not ~/.cc-switch/settings.json
    let settings_path = home.join(".gemini").join("settings.json");
    assert!(
        settings_path.exists(),
        "Gemini settings.json should exist at {}",
        settings_path.display()
    );
    let raw = std::fs::read_to_string(&settings_path).expect("read gemini settings.json");
    let value: serde_json::Value =
        serde_json::from_str(&raw).expect("parse gemini settings.json after switch");

    assert_eq!(
        value
            .pointer("/security/auth/selectedType")
            .and_then(|v| v.as_str()),
        Some("gemini-api-key"),
        "Partner meta should set security.auth.selectedType even without packy keywords"
    );
}

#[test]
fn switching_back_to_imported_gemini_default_keeps_an_export_line_key() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let env_path = ensure_test_home().join(".gemini").join(".env");
    std::fs::create_dir_all(env_path.parent().expect("env dir")).expect("create ~/.gemini");
    std::fs::write(&env_path, "export GEMINI_API_KEY=AIza-user-key\n").expect("write .env");

    let state = create_test_state().expect("create test state");
    import_default_config_test_hook(&state, AppType::Gemini).expect("import live .env");
    let relay = Provider::with_id(
        "relay".to_string(),
        "Relay".to_string(),
        json!({
            "env": {
                "GEMINI_API_KEY": "relay-key",
                "GOOGLE_GEMINI_BASE_URL": "https://relay.example"
            }
        }),
        None,
    );
    state
        .db
        .save_provider(&AppType::Gemini, &relay)
        .expect("save relay");

    ProviderService::switch(&state, AppType::Gemini, "relay").expect("switch to relay");
    ProviderService::switch(&state, AppType::Gemini, "default").expect("switch back");

    assert_eq!(
        std::fs::read_to_string(&env_path).expect("read .env"),
        "export GEMINI_API_KEY=AIza-user-key\n"
    );
}

#[test]
fn imported_gemini_default_reads_quoted_env_values_without_the_quotes() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let env_path = ensure_test_home().join(".gemini").join(".env");
    std::fs::create_dir_all(env_path.parent().expect("env dir")).expect("create ~/.gemini");
    std::fs::write(
        &env_path,
        "GEMINI_API_KEY=\"AIza-user-key\"\nGOOGLE_GEMINI_BASE_URL='https://relay.example' # relay\n",
    )
    .expect("write .env");

    let state = create_test_state().expect("create test state");
    import_default_config_test_hook(&state, AppType::Gemini).expect("import live .env");

    let default = state
        .db
        .get_provider_by_id("default", &AppType::Gemini)
        .expect("read default")
        .expect("default provider");
    assert_eq!(
        default.settings_config["env"],
        json!({
            "GEMINI_API_KEY": "AIza-user-key",
            "GOOGLE_GEMINI_BASE_URL": "https://relay.example"
        })
    );
}

#[test]
fn switch_google_official_gemini_preserves_env_vars() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Gemini)
            .expect("gemini manager");
        manager.current = "google-official".to_string();
        let mut provider = Provider::with_id(
            "google-official".to_string(),
            "Google".to_string(),
            json!({
                "env": {
                    "GEMINI_MODEL": "gemini-2.5-pro"
                }
            }),
            Some("https://ai.google.dev".to_string()),
        );
        provider.meta = Some(ProviderMeta {
            partner_promotion_key: Some("google-official".to_string()),
            ..ProviderMeta::default()
        });
        manager
            .providers
            .insert("google-official".to_string(), provider);
    }

    let state = create_test_state_with_config(&config).expect("create test state");

    ProviderService::switch(&state, AppType::Gemini, "google-official")
        .expect("switching to Google official Gemini should succeed");

    // Verify env vars are preserved in ~/.gemini/.env
    let env_path = home.join(".gemini").join(".env");
    assert!(
        env_path.exists(),
        "Gemini .env should exist at {}",
        env_path.display()
    );
    let env_content = std::fs::read_to_string(&env_path).expect("read gemini .env");
    assert!(
        env_content.contains("GEMINI_MODEL=gemini-2.5-pro"),
        "GEMINI_MODEL should be preserved in .env, got: {env_content}"
    );

    // Verify OAuth security flag is still set correctly
    let gemini_settings = home.join(".gemini").join("settings.json");
    let gemini_raw = std::fs::read_to_string(&gemini_settings).expect("read gemini settings");
    let gemini_value: serde_json::Value =
        serde_json::from_str(&gemini_raw).expect("parse gemini settings");
    assert_eq!(
        gemini_value
            .pointer("/security/auth/selectedType")
            .and_then(|v| v.as_str()),
        Some("oauth-personal"),
        "OAuth security flag should still be set"
    );
}

/// Claude 供应商都勾选了通用配置，`current` 的 live 是原样的 `live` 文本。
fn seed_claude_switch_state(
    providers: &[(&str, serde_json::Value)],
    current: &str,
    live: &str,
) -> cc_switch_lib::AppState {
    let settings_path = get_claude_settings_path();
    std::fs::create_dir_all(settings_path.parent().expect("settings dir"))
        .expect("create claude settings dir");
    std::fs::write(&settings_path, live).expect("seed claude live config");

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Claude)
            .expect("claude manager");
        manager.current = current.to_string();
        for (id, settings) in providers {
            let mut provider =
                Provider::with_id(id.to_string(), id.to_string(), settings.clone(), None);
            provider.meta = Some(ProviderMeta {
                common_config_enabled: Some(true),
                ..Default::default()
            });
            manager.providers.insert(id.to_string(), provider);
        }
    }
    create_test_state_with_config(&config).expect("create test state")
}

fn claude_row(state: &cc_switch_lib::AppState, id: &str) -> serde_json::Value {
    state
        .db
        .get_provider_by_id(id, &AppType::Claude)
        .expect("read provider")
        .expect("provider exists")
        .settings_config
}

/// 落定后的 Claude live：切换给开着的会话写的空值墓碑几秒后才删，先删完再读。
fn claude_live_text() -> String {
    cc_switch_lib::settle_claude_tombstones().expect("settle claude tombstones");
    std::fs::read_to_string(get_claude_settings_path()).expect("read claude live")
}

fn claude_live() -> serde_json::Value {
    cc_switch_lib::settle_claude_tombstones().expect("settle claude tombstones");
    read_json_file(&get_claude_settings_path()).expect("read claude live")
}

/// 切换只替换关键字段：hooks、插件、权限、状态栏和用户自己的 env 键原样留在 live，
/// 顺序不变；A→B→A 之后整份文件和切换前逐字节相同。不回填，也不碰通用配置片段。
#[test]
fn switch_claude_only_replaces_key_fields() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let live = r#"{
  "env": {
    "ANTHROPIC_BASE_URL": "https://a.example",
    "OPENROUTER_API_KEY": "sk-or-user",
    "ANTHROPIC_AUTH_TOKEN": "sk-a",
    "CLAUDE_CODE_USE_POWERSHELL_TOOL": "1"
  },
  "permissions": {
    "allow": [
      "Bash(git status)"
    ]
  },
  "hooks": {
    "Stop": []
  },
  "enabledPlugins": {
    "example@marketplace": true
  },
  "statusLine": {
    "type": "command",
    "command": "~/.claude/statusline.sh"
  }
}
"#;
    let a = json!({ "env": {
        "ANTHROPIC_BASE_URL": "https://a.example",
        "ANTHROPIC_AUTH_TOKEN": "sk-a"
    }});
    let b = json!({ "env": {
        "ANTHROPIC_BASE_URL": "https://b.example",
        "ANTHROPIC_AUTH_TOKEN": "sk-b"
    }});
    let state = seed_claude_switch_state(&[("a", a.clone()), ("b", b.clone())], "a", live);
    let snippet = r#"{"theme":"dark"}"#;
    state
        .db
        .set_config_snippet(&AppType::Claude, Some(snippet.to_string()))
        .expect("seed snippet");

    ProviderService::switch(&state, AppType::Claude, "b").expect("switch to b");
    let after = claude_live_text();
    assert_eq!(
        after,
        live.replace("https://a.example", "https://b.example")
            .replace("sk-a", "sk-b"),
        "only the key fields change, in place"
    );
    assert_eq!(
        claude_row(&state, "a"),
        a,
        "no backfill into the previous row"
    );
    assert_eq!(
        state
            .db
            .get_config_snippet(&AppType::Claude)
            .expect("read snippet")
            .as_deref(),
        Some(snippet),
        "the frozen snippet is neither read nor written"
    );
    assert!(
        claude_live().get("theme").is_none(),
        "the snippet is not merged into live"
    );

    ProviderService::switch(&state, AppType::Claude, "a").expect("switch back to a");
    assert_eq!(claude_live_text(), live, "A→B→A is byte-identical");
}

/// 独有字段跟着供应商走：切入时写，切走时只删上一家带进来、值没被改过的。
#[test]
fn switch_claude_moves_compat_switches_with_their_provider() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let deepseek = json!({ "env": {
        "ANTHROPIC_BASE_URL": "https://api.deepseek.example/anthropic",
        "ANTHROPIC_AUTH_TOKEN": "sk-ds",
        "CLAUDE_CODE_DISABLE_ARTIFACT": "1"
    }});
    let state = seed_claude_switch_state(
        &[
            ("deepseek", deepseek.clone()),
            ("claude-official", json!({ "env": {} })),
        ],
        "deepseek",
        &serde_json::to_string_pretty(&deepseek).expect("serialize"),
    );

    ProviderService::switch(&state, AppType::Claude, "claude-official").expect("to official");
    assert_eq!(claude_live(), json!({ "env": {} }));

    ProviderService::switch(&state, AppType::Claude, "deepseek").expect("back to deepseek");
    assert_eq!(claude_live(), deepseek);

    // 用户在 live 里手动改成了 0：不是 CC Switch 写的，切走时保留。
    let mut edited = claude_live();
    edited["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"] = json!("0");
    std::fs::write(get_claude_settings_path(), edited.to_string()).expect("edit live");
    ProviderService::switch(&state, AppType::Claude, "claude-official").expect("to official");
    assert_eq!(
        claude_live(),
        json!({ "env": { "CLAUDE_CODE_DISABLE_ARTIFACT": "0" } })
    );
}

/// 窗口值按供应商走：千问 → Kimi 换值，Kimi → 官方删掉；旧版给 Kimi 注入、行里
/// 没有的值由残留清理兜住。
#[test]
fn switch_claude_window_values_follow_the_provider() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let qwen = json!({ "env": {
        "ANTHROPIC_BASE_URL": "https://qwen.example",
        "ANTHROPIC_AUTH_TOKEN": "sk-qwen",
        "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "983616"
    }});
    let kimi = json!({ "env": {
        "ANTHROPIC_BASE_URL": "https://api.kimi.com/coding/",
        "ANTHROPIC_AUTH_TOKEN": "sk-kimi",
        "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "262144"
    }});
    let old_kimi = json!({ "env": {
        "ANTHROPIC_BASE_URL": "https://api.kimi.com/coding/",
        "ANTHROPIC_AUTH_TOKEN": "sk-old-kimi"
    }});
    let state = seed_claude_switch_state(
        &[
            ("qwen", qwen.clone()),
            ("kimi", kimi),
            ("old-kimi", old_kimi),
            ("claude-official", json!({ "env": {} })),
        ],
        "qwen",
        &serde_json::to_string_pretty(&qwen).expect("serialize"),
    );

    ProviderService::switch(&state, AppType::Claude, "kimi").expect("to kimi");
    assert_eq!(
        claude_live()["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
        json!("262144")
    );
    ProviderService::switch(&state, AppType::Claude, "claude-official").expect("to official");
    assert_eq!(claude_live(), json!({ "env": {} }));

    // 旧版切到早期的 Kimi 行时注入的默认值：上一家的行里查不到。
    ProviderService::switch(&state, AppType::Claude, "old-kimi").expect("to old kimi");
    let mut live = claude_live();
    live["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"] = json!("262144");
    live["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"] = json!("262144");
    std::fs::write(get_claude_settings_path(), live.to_string()).expect("seed injected");
    ProviderService::switch(&state, AppType::Claude, "claude-official").expect("to official");
    assert_eq!(claude_live(), json!({ "env": {} }));
}

/// live 解析不了：切换报错，文件字节、mtime 和当前供应商都不变。
#[test]
fn switch_claude_refuses_a_settings_file_it_cannot_parse() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let broken = "{\n  \"env\": {\n    \"ANTHROPIC_BASE_URL\": \"https://a.example\",\n}\n";
    let state = seed_claude_switch_state(
        &[
            (
                "a",
                json!({ "env": { "ANTHROPIC_BASE_URL": "https://a.example" } }),
            ),
            (
                "b",
                json!({ "env": { "ANTHROPIC_BASE_URL": "https://b.example" } }),
            ),
        ],
        "a",
        broken,
    );
    let path = get_claude_settings_path();
    let before = std::fs::metadata(&path)
        .expect("stat")
        .modified()
        .expect("mtime");

    let err = ProviderService::switch(&state, AppType::Claude, "b").expect_err("must refuse");
    assert!(err.to_string().contains("第 4 行"), "{err}");
    assert_eq!(claude_live_text(), broken);
    assert_eq!(
        std::fs::metadata(&path)
            .expect("stat")
            .modified()
            .expect("mtime"),
        before
    );
    assert_eq!(
        state
            .db
            .get_current_provider(&AppType::Claude)
            .expect("current")
            .as_deref(),
        Some("a")
    );
}

#[test]
fn provider_service_delete_codex_removes_provider_and_files() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "keep".to_string();
        manager.providers.insert(
            "keep".to_string(),
            Provider::with_id(
                "keep".to_string(),
                "Keep".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "keep-key"},
                    "config": ""
                }),
                None,
            ),
        );
        manager.providers.insert(
            "to-delete".to_string(),
            Provider::with_id(
                "to-delete".to_string(),
                "DeleteCodex".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "delete-key"},
                    "config": ""
                }),
                None,
            ),
        );
    }

    let sanitized = sanitize_provider_name("DeleteCodex");
    let codex_dir = home.join(".codex");
    std::fs::create_dir_all(&codex_dir).expect("create codex dir");
    let auth_path = codex_dir.join(format!("auth-{sanitized}.json"));
    let cfg_path = codex_dir.join(format!("config-{sanitized}.toml"));
    std::fs::write(&auth_path, "{}").expect("seed auth file");
    std::fs::write(&cfg_path, "base_url = \"https://example\"").expect("seed config file");

    let app_state = create_test_state_with_config(&config).expect("create test state");

    ProviderService::delete(&app_state, AppType::Codex, "to-delete")
        .expect("delete provider should succeed");

    let providers = app_state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("get all providers");
    assert!(
        !providers.contains_key("to-delete"),
        "provider entry should be removed"
    );
    // v3.7.0+ 不再使用供应商特定文件（如 auth-*.json, config-*.toml）
    // 删除供应商只影响数据库记录，不清理这些旧格式文件
}

#[test]
fn provider_service_delete_claude_removes_provider_files() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Claude)
            .expect("claude manager");
        manager.current = "keep".to_string();
        manager.providers.insert(
            "keep".to_string(),
            Provider::with_id(
                "keep".to_string(),
                "Keep".to_string(),
                json!({
                    "env": { "ANTHROPIC_API_KEY": "keep-key" }
                }),
                None,
            ),
        );
        manager.providers.insert(
            "delete".to_string(),
            Provider::with_id(
                "delete".to_string(),
                "DeleteClaude".to_string(),
                json!({
                    "env": { "ANTHROPIC_API_KEY": "delete-key" }
                }),
                None,
            ),
        );
    }

    let sanitized = sanitize_provider_name("DeleteClaude");
    let claude_dir = home.join(".claude");
    std::fs::create_dir_all(&claude_dir).expect("create claude dir");
    let by_name = claude_dir.join(format!("settings-{sanitized}.json"));
    let by_id = claude_dir.join("settings-delete.json");
    std::fs::write(&by_name, "{}").expect("seed settings by name");
    std::fs::write(&by_id, "{}").expect("seed settings by id");

    let app_state = create_test_state_with_config(&config).expect("create test state");

    ProviderService::delete(&app_state, AppType::Claude, "delete").expect("delete claude provider");

    let providers = app_state
        .db
        .get_all_providers(&AppType::Claude)
        .expect("get all providers");
    assert!(
        !providers.contains_key("delete"),
        "claude provider should be removed"
    );
    // v3.7.0+ 不再使用供应商特定文件（如 settings-*.json）
    // 删除供应商只影响数据库记录，不清理这些旧格式文件
}

#[test]
fn provider_service_delete_current_provider_returns_error() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Claude)
            .expect("claude manager");
        manager.current = "keep".to_string();
        manager.providers.insert(
            "keep".to_string(),
            Provider::with_id(
                "keep".to_string(),
                "Keep".to_string(),
                json!({
                    "env": { "ANTHROPIC_API_KEY": "keep-key" }
                }),
                None,
            ),
        );
    }

    let app_state = create_test_state_with_config(&config).expect("create test state");

    let err = ProviderService::delete(&app_state, AppType::Claude, "keep")
        .expect_err("deleting current provider should fail");
    match err {
        AppError::Localized { zh, .. } => assert!(
            zh.contains("不能删除当前正在使用的供应商")
                || zh.contains("无法删除当前正在使用的供应商"),
            "unexpected message: {zh}"
        ),
        AppError::Config(msg) => assert!(
            msg.contains("不能删除当前正在使用的供应商")
                || msg.contains("无法删除当前正在使用的供应商"),
            "unexpected message: {msg}"
        ),
        AppError::Message(msg) => assert!(
            msg.contains("不能删除当前正在使用的供应商")
                || msg.contains("无法删除当前正在使用的供应商"),
            "unexpected message: {msg}"
        ),
        other => panic!("expected Config/Message error, got {other:?}"),
    }
}

#[test]
fn recover_from_crash_without_backup_cleans_placeholder_instead_of_writing_it_back() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    // 接管态 Claude Live，且 DB 中无备份（模拟切换 app_config_dir 后新库首启的场景）
    let taken_over_live = json!({
        "env": {
            "ANTHROPIC_BASE_URL": "http://127.0.0.1:15721",
            "ANTHROPIC_AUTH_TOKEN": "PROXY_MANAGED"
        }
    });
    let settings_path = get_claude_settings_path();
    std::fs::create_dir_all(settings_path.parent().expect("settings dir")).expect("create dir");
    std::fs::write(
        &settings_path,
        serde_json::to_string_pretty(&taken_over_live).expect("serialize taken over live"),
    )
    .expect("write taken over live");

    let state = create_test_state().expect("create test state");

    // 模拟历史异常：接管态 Live 已被导入成 current provider（SSOT 被污染）
    let provider = Provider::with_id(
        "default".to_string(),
        "default".to_string(),
        taken_over_live.clone(),
        None,
    );
    state
        .db
        .save_provider(&AppType::Claude, &provider)
        .expect("save placeholder provider");
    state
        .db
        .set_current_provider(&AppType::Claude, "default")
        .expect("set current provider");

    // 启动时处理旧版遗留的接管态：没开代理（enabled=0），写回直连。
    futures::executor::block_on(cc_switch_lib::mode::controller::startup(&state));

    let live_after: serde_json::Value =
        read_json_file(&settings_path).expect("read live settings after recovery");
    let env = live_after.get("env").cloned().unwrap_or_else(|| json!({}));
    assert_ne!(
        env.get("ANTHROPIC_AUTH_TOKEN").and_then(|v| v.as_str()),
        Some("PROXY_MANAGED"),
        "recovery must not write the placeholder back to live"
    );
    assert!(
        env.get("ANTHROPIC_BASE_URL")
            .and_then(|v| v.as_str())
            .map(|url| !url.starts_with("http://127.0.0.1"))
            .unwrap_or(true),
        "recovery must drop the local proxy base URL"
    );
}

/// 切换写出的 live 文件里有 Key（Codex 的 auth.json 与 config.toml、Claude Code 的
/// settings.json、Grok Build 的 config.toml），新建或替换时都只给本人读写：普通写入
/// 新建文件按 umask 落成 0644，同机其他用户就能读到 Key。
#[cfg(unix)]
#[test]
fn switch_writes_credential_files_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    for dir in [".claude", ".codex", ".grok"] {
        std::fs::create_dir_all(home.join(dir)).expect("create client dir");
    }
    // 已有的 settings.json 是 0644：替换写入后也收紧。
    let claude_settings = get_claude_settings_path();
    std::fs::write(&claude_settings, "{}").expect("seed claude settings");
    std::fs::set_permissions(&claude_settings, std::fs::Permissions::from_mode(0o644))
        .expect("chmod 644");

    let mut config = MultiAppConfig::default();
    {
        let claude = config
            .get_manager_mut(&AppType::Claude)
            .expect("claude manager");
        claude.current = "claude-a".to_string();
        for (id, key) in [("claude-a", "sk-a"), ("claude-b", "sk-b")] {
            claude.providers.insert(
                id.to_string(),
                Provider::with_id(
                    id.to_string(),
                    id.to_string(),
                    json!({ "env": { "ANTHROPIC_AUTH_TOKEN": key } }),
                    None,
                ),
            );
        }
    }
    {
        let codex = config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        codex.current = "codex-official".to_string();
        let mut official = Provider::with_id(
            "codex-official".to_string(),
            "OpenAI".to_string(),
            json!({ "auth": { "OPENAI_API_KEY": "sk-official" }, "config": "" }),
            None,
        );
        official.category = Some("official".to_string());
        codex
            .providers
            .insert("codex-official".to_string(), official);
        codex.providers.insert(
            "codex-relay".to_string(),
            Provider::with_id(
                "codex-relay".to_string(),
                "Relay".to_string(),
                json!({
                    "auth": { "OPENAI_API_KEY": "sk-relay" },
                    "config": "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"Relay\"\nbase_url = \"https://relay.example/v1\"\nwire_api = \"responses\"\n"
                }),
                None,
            ),
        );
    }
    let state = create_test_state_with_config(&config).expect("create test state");
    state
        .db
        .save_provider(
            &AppType::GrokBuild,
            &Provider::with_id(
                "grok-relay".to_string(),
                "Relay".to_string(),
                json!({ "config": "[models]\ndefault = \"grok-4.5\"\n\n[model.\"grok-4.5\"]\nmodel = \"grok-4.5\"\nbase_url = \"https://relay.example/v1\"\nname = \"Relay\"\napi_key = \"xai-relay\"\napi_backend = \"responses\"\ncontext_window = 500000\n" }),
                None,
            ),
        )
        .expect("save grok provider");

    let mode = |path: &std::path::Path| {
        std::fs::metadata(path)
            .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()))
            .permissions()
            .mode()
            & 0o777
    };

    ProviderService::switch(&state, AppType::Codex, "codex-official").expect("codex official");
    assert_eq!(mode(&cc_switch_lib::get_codex_auth_path()), 0o600);
    ProviderService::switch(&state, AppType::Codex, "codex-relay").expect("codex relay");
    assert_eq!(mode(&cc_switch_lib::get_codex_config_path()), 0o600);
    ProviderService::switch(&state, AppType::Claude, "claude-b").expect("claude b");
    assert_eq!(mode(&claude_settings), 0o600);
    ProviderService::switch(&state, AppType::GrokBuild, "grok-relay").expect("grok relay");
    assert_eq!(mode(&cc_switch_lib::get_grok_config_path()), 0o600);
}

fn editor_save(base: &serde_json::Value, on_conflict: &str) -> cc_switch_lib::EditorSave {
    serde_json::from_value(json!({ "base": base, "onConflict": on_conflict })).expect("editor save")
}

/// 打开编辑器：显示的就是切到这个供应商之后的 settings.json。
fn open_claude_editor(state: &cc_switch_lib::AppState, id: &str) -> (Provider, serde_json::Value) {
    let row = state
        .db
        .get_provider_by_id(id, &AppType::Claude)
        .expect("read provider")
        .expect("provider exists");
    let view = ProviderService::editor_view(state, AppType::Claude, &row.settings_config, None)
        .expect("editor view");
    (row, view.settings)
}

fn save_claude_editor(
    state: &cc_switch_lib::AppState,
    row: &Provider,
    base: &serde_json::Value,
    edited: serde_json::Value,
    on_conflict: &str,
) -> Result<serde_json::Value, AppError> {
    let mut provider = row.clone();
    provider.settings_config = edited;
    ProviderService::update_from_editor(
        state,
        AppType::Claude,
        None,
        provider,
        Some(editor_save(base, on_conflict)),
    )
}

/// 编辑器里改全局设置（加 hook、写 `alwaysThinkingEnabled: false`）：保存后立刻进 live，
/// 切换到别的供应商后仍在；供应商行里不会多出这些键。编辑的是非当前供应商也一样。
#[test]
fn claude_editor_global_settings_go_to_live() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let a = json!({ "env": { "ANTHROPIC_BASE_URL": "https://a.example" } });
    let b = json!({ "env": { "ANTHROPIC_BASE_URL": "https://b.example" } });
    let state = seed_claude_switch_state(
        &[("a", a.clone()), ("b", b.clone())],
        "a",
        &serde_json::to_string_pretty(&a).expect("serialize"),
    );

    let (row, base) = open_claude_editor(&state, "b");
    assert_eq!(base, b, "b's key fields over the live file");
    let mut edited = base.clone();
    edited["hooks"] =
        json!({ "Stop": [{ "hooks": [{ "type": "command", "command": "say done" }] }] });
    edited["alwaysThinkingEnabled"] = json!(false);
    save_claude_editor(&state, &row, &base, edited, "refuse").expect("save");

    let live = claude_live();
    assert_eq!(
        live["env"]["ANTHROPIC_BASE_URL"],
        json!("https://a.example")
    );
    assert_eq!(live["alwaysThinkingEnabled"], json!(false));
    assert!(live.get("hooks").is_some());
    assert_eq!(
        claude_row(&state, "b"),
        b,
        "global settings stay out of the row"
    );

    ProviderService::switch(&state, AppType::Claude, "b").expect("switch");
    let live = claude_live();
    assert_eq!(
        live["env"]["ANTHROPIC_BASE_URL"],
        json!("https://b.example")
    );
    assert!(live.get("hooks").is_some(), "the hook survives the switch");
}

/// 编辑器里改的全局设置也要到 Claude 官方账号的目录：账号目录里的 settings.json 是默认
/// settings.json 的镜像，写入之后要再同步一次，不能等到下次切换。
#[test]
fn claude_editor_global_settings_reach_account_dirs() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let a = json!({ "env": { "ANTHROPIC_BASE_URL": "https://a.example" } });
    let state = seed_claude_switch_state(
        &[("a", a.clone())],
        "a",
        &serde_json::to_string_pretty(&a).expect("serialize"),
    );

    // 本机账号表里有一个账号，目录已经建好
    let app_dir = home.join(".cc-switch");
    let local_id = "0123456789abcdef0123456789abcdef";
    let config_dir = app_dir
        .join("claude-accounts")
        .join(local_id)
        .join("config");
    std::fs::create_dir_all(&config_dir).expect("account dir");
    std::fs::write(
        app_dir.join("claude_accounts.json"),
        serde_json::to_vec(&json!({
            "version": 1,
            "accounts": { "acc:org": { "localId": local_id, "addedAt": 1 } }
        }))
        .expect("serialize"),
    )
    .expect("write account store");

    let (row, base) = open_claude_editor(&state, "a");
    let mut edited = base.clone();
    edited["hooks"] =
        json!({ "Stop": [{ "hooks": [{ "type": "command", "command": "say done" }] }] });
    save_claude_editor(&state, &row, &base, edited, "refuse").expect("save");

    let mirrored: serde_json::Value = serde_json::from_slice(
        &std::fs::read(config_dir.join("settings.json")).expect("account settings"),
    )
    .expect("parse account settings");
    assert!(
        mirrored.get("hooks").is_some(),
        "the account dir sees the hook right after saving: {mirrored}"
    );
}

/// 关键字段、独有字段存进供应商行：非当前供应商改地址、写窗口值，live 不变；
/// 切过去之后才生效。当前供应商取消「禁用 Artifact」，live 里立刻删掉。
#[test]
fn claude_editor_provider_fields_go_to_the_row() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let deepseek = json!({ "env": {
        "ANTHROPIC_BASE_URL": "https://api.deepseek.example/anthropic",
        "CLAUDE_CODE_DISABLE_ARTIFACT": "1"
    }});
    let qwen = json!({ "env": { "ANTHROPIC_BASE_URL": "https://qwen.example" } });
    let state = seed_claude_switch_state(
        &[("deepseek", deepseek.clone()), ("qwen", qwen)],
        "deepseek",
        &serde_json::to_string_pretty(&deepseek).expect("serialize"),
    );

    // 当前带着禁用 Artifact，编辑另一家：不显示这个键。
    let (row, base) = open_claude_editor(&state, "qwen");
    assert!(base["env"].get("CLAUDE_CODE_DISABLE_ARTIFACT").is_none());
    let mut edited = base.clone();
    edited["env"]["ANTHROPIC_BASE_URL"] = json!("https://qwen-new.example");
    edited["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"] = json!("983616");
    save_claude_editor(&state, &row, &base, edited, "refuse").expect("save qwen");
    assert_eq!(
        claude_live(),
        deepseek,
        "a non-current edit leaves live alone"
    );
    assert_eq!(
        claude_row(&state, "qwen"),
        json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://qwen-new.example",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "983616"
        }})
    );

    let (row, base) = open_claude_editor(&state, "deepseek");
    let mut edited = base.clone();
    edited["env"]
        .as_object_mut()
        .expect("env")
        .remove("CLAUDE_CODE_DISABLE_ARTIFACT");
    save_claude_editor(&state, &row, &base, edited, "refuse").expect("save deepseek");
    assert_eq!(
        claude_live(),
        json!({ "env": { "ANTHROPIC_BASE_URL": "https://api.deepseek.example/anthropic" } })
    );

    ProviderService::switch(&state, AppType::Claude, "qwen").expect("switch");
    assert_eq!(
        claude_live()["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
        json!("983616")
    );
}

/// 深链带进来的非关键字段：编辑器提示它不随切换生效；加进全局设置后写进 live，
/// 行里的原值还在。
#[test]
fn claude_editor_lists_row_fields_that_never_reach_live() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let imported = json!({ "env": {
        "ANTHROPIC_BASE_URL": "https://relay.example",
        "API_TIMEOUT_MS": "3000000"
    }});
    let state = seed_claude_switch_state(
        &[("relay", imported.clone())],
        "relay",
        r#"{ "env": { "ANTHROPIC_BASE_URL": "https://relay.example" } }"#,
    );

    let view =
        ProviderService::editor_view(&state, AppType::Claude, &imported, None).expect("view");
    assert_eq!(
        serde_json::to_value(&view.inactive).expect("serialize"),
        json!([{ "path": ["env", "API_TIMEOUT_MS"], "value": "3000000" }])
    );

    let row = state
        .db
        .get_provider_by_id("relay", &AppType::Claude)
        .expect("read")
        .expect("row");
    let mut edited = view.settings.clone();
    edited["env"]["API_TIMEOUT_MS"] = json!("3000000");
    save_claude_editor(&state, &row, &view.settings, edited, "refuse").expect("save");
    assert_eq!(claude_live()["env"]["API_TIMEOUT_MS"], json!("3000000"));
    assert_eq!(claude_row(&state, "relay"), imported);
}

/// 窗口打开后外部把某个键从 1 改成 3，用户在窗口里改成 2：保存报冲突、什么都不写；
/// 选「用我的」覆盖成 2，选「保留外部的」留着 3，其余改动照常写。
#[test]
fn claude_editor_refuses_to_silently_overwrite_external_edits() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let a = json!({ "env": { "ANTHROPIC_BASE_URL": "https://a.example" } });
    let state = seed_claude_switch_state(
        &[("a", a.clone())],
        "a",
        r#"{ "env": { "ANTHROPIC_BASE_URL": "https://a.example" }, "x": 1 }"#,
    );
    let (row, base) = open_claude_editor(&state, "a");

    let mut external = claude_live();
    external["x"] = json!(3);
    std::fs::write(get_claude_settings_path(), external.to_string()).expect("external edit");
    let untouched = claude_live_text();

    let mut edited = base.clone();
    edited["x"] = json!(2);
    edited["y"] = json!("mine");
    let err =
        save_claude_editor(&state, &row, &base, edited.clone(), "refuse").expect_err("conflict");
    let detail: serde_json::Value =
        serde_json::from_str(&err.to_string()).expect("structured error");
    assert_eq!(detail["code"], json!("LIVE_EDIT_CONFLICT"));
    assert_eq!(detail["keys"], json!(["x"]));
    assert_eq!(claude_live_text(), untouched, "nothing written");

    save_claude_editor(&state, &row, &base, edited.clone(), "keepTheirs").expect("theirs");
    assert_eq!(claude_live()["x"], json!(3));
    assert_eq!(claude_live()["y"], json!("mine"));

    save_claude_editor(&state, &row, &base, edited, "keepMine").expect("mine");
    assert_eq!(claude_live()["x"], json!(2));
}

/// 新增第一个供应商：用户已有的 settings.json 不被覆盖，只写关键字段，并设为当前。
#[test]
fn claude_editor_first_provider_keeps_the_existing_settings() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let settings_path = get_claude_settings_path();
    std::fs::create_dir_all(settings_path.parent().expect("dir")).expect("mkdir");
    let existing = r#"{
  "permissions": {
    "allow": [
      "Bash(git status)"
    ]
  },
  "model": "opus"
}"#;
    std::fs::write(&settings_path, existing).expect("seed live");
    let state = create_test_state().expect("state");

    let base = ProviderService::editor_view(&state, AppType::Claude, &json!({}), None)
        .expect("view")
        .settings;
    assert_eq!(
        base,
        json!({ "permissions": { "allow": ["Bash(git status)"] } }),
        "a new provider starts from live without the key fields"
    );
    let mut edited = base.clone();
    edited["env"] = json!({
        "ANTHROPIC_BASE_URL": "https://relay.example",
        "ANTHROPIC_AUTH_TOKEN": "sk-relay"
    });
    let provider = Provider::with_id("relay".into(), "Relay".into(), edited, None);
    ProviderService::add_from_editor(
        &state,
        AppType::Claude,
        provider,
        true,
        Some(editor_save(&base, "refuse")),
    )
    .expect("add");

    assert_eq!(
        claude_live(),
        json!({
            "permissions": { "allow": ["Bash(git status)"] },
            "env": {
                "ANTHROPIC_BASE_URL": "https://relay.example",
                "ANTHROPIC_AUTH_TOKEN": "sk-relay"
            }
        })
    );
    let row = state
        .db
        .get_provider_by_id("relay", &AppType::Claude)
        .expect("read")
        .expect("row");
    assert_eq!(
        row.settings_config,
        json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://relay.example",
            "ANTHROPIC_AUTH_TOKEN": "sk-relay"
        }})
    );
    assert_eq!(
        row.meta.and_then(|meta| meta.common_config_enabled),
        Some(true)
    );
    assert_eq!(
        state
            .db
            .get_current_provider(&AppType::Claude)
            .expect("current")
            .as_deref(),
        Some("relay")
    );
}

/// live 里用户自己写的独有字段（`ENABLE_TOOL_SEARCH` 这类）不归当前供应商：原样保存不会
/// 把它收进行，切走时也就不会删掉；在编辑器里删掉它就从 live 删；新加的独有字段归供应商。
#[test]
fn claude_editor_leaves_exclusive_fields_from_live_to_the_user() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let a = json!({ "env": { "ANTHROPIC_BASE_URL": "https://a.example" } });
    let b = json!({ "env": { "ANTHROPIC_BASE_URL": "https://b.example" } });
    let state = seed_claude_switch_state(
        &[("a", a.clone()), ("b", b)],
        "a",
        r#"{ "env": { "ANTHROPIC_BASE_URL": "https://a.example", "ENABLE_TOOL_SEARCH": "true", "DISABLE_INTERLEAVED_THINKING": "1" } }"#,
    );

    // 只改名、配置原样保存。
    let (mut row, base) = open_claude_editor(&state, "a");
    assert_eq!(base["env"]["ENABLE_TOOL_SEARCH"], json!("true"));
    row.name = "renamed".into();
    save_claude_editor(&state, &row, &base, base.clone(), "refuse").expect("save as is");
    assert_eq!(
        claude_row(&state, "a"),
        a,
        "live's exclusive fields stay out of the row"
    );

    // 删掉一个从 live 带进来的，再加一个供应商自己的。
    let (row, base) = open_claude_editor(&state, "a");
    let mut edited = base.clone();
    edited["env"]
        .as_object_mut()
        .unwrap()
        .remove("DISABLE_INTERLEAVED_THINKING");
    edited["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"] = json!("1");
    save_claude_editor(&state, &row, &base, edited, "refuse").expect("save edits");
    let live = claude_live();
    assert!(
        live["env"].get("DISABLE_INTERLEAVED_THINKING").is_none(),
        "{live}"
    );
    assert_eq!(live["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"], json!("1"));
    let a_row = claude_row(&state, "a");
    assert_eq!(a_row["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"], json!("1"));
    assert!(a_row["env"].get("ENABLE_TOOL_SEARCH").is_none(), "{a_row}");

    ProviderService::switch(&state, AppType::Claude, "b").expect("switch to b");
    let live = claude_live();
    assert_eq!(live["env"]["ENABLE_TOOL_SEARCH"], json!("true"), "{live}");
    assert!(
        live["env"].get("CLAUDE_CODE_DISABLE_ARTIFACT").is_none(),
        "{live}"
    );
}

/// 存量 Bedrock API Key 行在编辑器里保存后，Key 还在顶层 `apiKey`：旧版的代理只从那里
/// 读，降级后照样能用。
#[test]
fn claude_editor_keeps_a_legacy_bedrock_key_where_older_versions_read_it() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let legacy = json!({
        "apiKey": "bedrock-key",
        "env": { "CLAUDE_CODE_USE_BEDROCK": "1", "AWS_REGION": "us-east-1" }
    });
    let state = seed_claude_switch_state(&[("bedrock", legacy.clone())], "bedrock", "{}");
    ProviderService::switch(&state, AppType::Claude, "bedrock").expect("switch");

    let (row, base) = open_claude_editor(&state, "bedrock");
    assert_eq!(
        base["env"]["AWS_BEARER_TOKEN_BEDROCK"],
        json!("bedrock-key")
    );
    save_claude_editor(&state, &row, &base, base.clone(), "refuse").expect("save as is");
    assert_eq!(claude_row(&state, "bedrock"), legacy);

    let (row, base) = open_claude_editor(&state, "bedrock");
    let mut edited = base.clone();
    edited["env"]["AWS_BEARER_TOKEN_BEDROCK"] = json!("rotated-key");
    save_claude_editor(&state, &row, &base, edited, "refuse").expect("rotate the key");
    let stored = claude_row(&state, "bedrock");
    assert_eq!(stored["apiKey"], json!("rotated-key"), "{stored}");
    assert!(stored["env"].get("AWS_BEARER_TOKEN_BEDROCK").is_none());
    assert_eq!(
        claude_live()["env"]["AWS_BEARER_TOKEN_BEDROCK"],
        json!("rotated-key")
    );
}

/// 旧版没有 `category` 的 Google 卡：编辑器按库里那一行认出官方卡，预览的登录方式和切换
/// 写的相同；新增时没有行，只看草稿的 `category`。
#[test]
fn gemini_editor_recognizes_a_legacy_google_card_like_switching_does() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let state = create_test_state().expect("create test state");
    let mut google = Provider::with_id(
        "google".to_string(),
        "Google".to_string(),
        json!({ "env": {} }),
        None,
    );
    google.category = None;
    state
        .db
        .save_provider(&AppType::Gemini, &google)
        .expect("save legacy google card");

    let category = ProviderService::editor_category(&state, &AppType::Gemini, Some("google"), None)
        .expect("category");
    assert_eq!(category.as_deref(), Some("official"));
    let shown = ProviderService::editor_view(
        &state,
        AppType::Gemini,
        &google.settings_config,
        category.as_deref(),
    )
    .expect("view")
    .settings;
    ProviderService::switch(&state, AppType::Gemini, "google").expect("switch");
    let live = read_json_file::<serde_json::Value>(&home.join(".gemini/settings.json"))
        .expect("read gemini settings");
    assert_eq!(
        shown.pointer("/config/security/auth/selectedType"),
        live.pointer("/security/auth/selectedType"),
    );
    assert_eq!(
        live.pointer("/security/auth/selectedType"),
        Some(&json!("oauth-personal"))
    );

    assert_eq!(
        ProviderService::editor_category(&state, &AppType::Gemini, None, Some("third".into()))
            .expect("category for a draft"),
        Some("third".to_string())
    );
}

/// 新增对话框：底是还没套预设的 live，预设带的独有字段归新供应商，live 里用户自己的
/// 独有字段不归它。
#[test]
fn claude_add_dialog_keeps_the_users_exclusive_fields_out_of_the_new_row() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let a = json!({ "env": { "ANTHROPIC_BASE_URL": "https://a.example" } });
    let state = seed_claude_switch_state(
        &[("a", a)],
        "a",
        r#"{ "env": { "ANTHROPIC_BASE_URL": "https://a.example", "ENABLE_TOOL_SEARCH": "true" } }"#,
    );
    let base = ProviderService::editor_view(&state, AppType::Claude, &json!({}), None)
        .expect("view")
        .settings;
    let mut edited = base.clone();
    edited["env"]["ANTHROPIC_BASE_URL"] = json!("https://relay.example");
    edited["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"] = json!("1");
    let provider = Provider::with_id("relay".into(), "Relay".into(), edited, None);
    ProviderService::add_from_editor(
        &state,
        AppType::Claude,
        provider,
        true,
        Some(editor_save(&base, "refuse")),
    )
    .expect("add");

    let row = claude_row(&state, "relay");
    assert_eq!(row["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"], json!("1"));
    assert!(row["env"].get("ENABLE_TOOL_SEARCH").is_none(), "{row}");
}

/// 编辑当前供应商：先存行再写 live。存行失败时 live 不动；写 live 被冲突拒绝时撤回刚存
/// 的行。两种情况行和 live 都还是保存前的样子。
#[test]
fn claude_editor_never_leaves_the_row_and_live_apart() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let a = json!({ "env": { "ANTHROPIC_BASE_URL": "https://a.example", "ANTHROPIC_AUTH_TOKEN": "sk-old" } });
    let state = seed_claude_switch_state(
        &[("a", a.clone())],
        "a",
        r#"{ "env": { "ANTHROPIC_BASE_URL": "https://a.example", "ANTHROPIC_AUTH_TOKEN": "sk-old" }, "x": 1 }"#,
    );
    let before = claude_live_text();

    // 行存不进去。
    let (row, base) = open_claude_editor(&state, "a");
    let mut edited = base.clone();
    edited["env"]["ANTHROPIC_AUTH_TOKEN"] = json!("sk-new");
    let db = rusqlite::Connection::open(home.join(".cc-switch/cc-switch.db")).expect("open db");
    db.execute_batch(
        "CREATE TRIGGER fail_edit BEFORE UPDATE OF settings_config ON providers \
         BEGIN SELECT RAISE(ABORT, 'injected save failure'); END;",
    )
    .expect("trigger");
    save_claude_editor(&state, &row, &base, edited.clone(), "refuse").expect_err("save fails");
    db.execute_batch("DROP TRIGGER fail_edit;")
        .expect("drop trigger");
    assert_eq!(claude_live_text(), before, "live untouched");
    assert_eq!(claude_row(&state, "a"), a);

    // live 写不进去（外部改了同一个全局键）。
    std::fs::write(
        get_claude_settings_path(),
        before.replace("\"x\": 1", "\"x\": 3"),
    )
    .expect("external edit");
    edited["x"] = json!(2);
    save_claude_editor(&state, &row, &base, edited, "refuse").expect_err("conflict");
    assert_eq!(claude_row(&state, "a"), a, "the saved row is taken back");
    assert_eq!(
        claude_live()["env"]["ANTHROPIC_AUTH_TOKEN"],
        json!("sk-old")
    );
}

/// #7724：官方卡编辑器的后端契约。前端给 Grok Official 开配置入口后，编辑器显示的
/// 应是「切到官方之后」的 live 投影：官方态激活拿走 `models.default`，用户的其余
/// 内容（含自己的 `[model.*]` 表）原样显示；官方行的空快照不进视图。
#[test]
fn grok_editor_view_for_official_card_projects_live_without_models_default() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let grok_dir = home.join(".grok");
    std::fs::create_dir_all(&grok_dir).expect("create grok dir");
    let live = "# mine\n[ui]\ntheme = \"dark\"\n\n[models]\ndefault = \"mine\"\n\n[model.mine]\nmodel = \"m\"\nname = \"Mine\"\n";
    std::fs::write(grok_dir.join("config.toml"), live).expect("seed live config");

    let state = create_test_state().expect("create test state");
    let view = ProviderService::editor_view(
        &state,
        AppType::GrokBuild,
        &json!({ "config": "" }),
        Some("official"),
    )
    .expect("official editor view");

    let shown = view.settings["config"].as_str().expect("config text");
    assert!(
        shown.starts_with("# mine\n[ui]\ntheme = \"dark\"\n"),
        "{shown}"
    );
    assert!(shown.contains("[model.mine]"), "{shown}");
    assert!(
        !shown.contains("default"),
        "official state takes models.default away: {shown}"
    );
}

/// Generated official routing edits must fail before either the provider row or
/// live configuration is changed, even if a writable field was edited as well.
#[test]
fn codex_editor_rejects_generated_official_route_edits_before_writes() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();
    let auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": { "access_token": "test-token", "account_id": "acct-test" }
    });
    write_codex_live_atomic(&auth, Some("approval_policy = \"on-request\"\n"))
        .expect("seed synthetic login and live config");
    let mut config = MultiAppConfig::default();
    let manager = config.get_manager_mut(&AppType::Codex).unwrap();
    let mut official = Provider::with_id(
        "official-test".into(),
        "Official".into(),
        json!({ "auth": {}, "config": "model = \"gpt-a\"\n" }),
        None,
    );
    official.category = Some("official".into());
    manager.providers.insert(official.id.clone(), official);
    let state = create_test_state_with_config(&config).unwrap();
    cc_switch_lib::update_settings(cc_switch_lib::AppSettings {
        unify_codex_session_history: true,
        ..Default::default()
    })
    .unwrap();
    ProviderService::switch(&state, AppType::Codex, "official-test").unwrap();
    let read_live = || std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).unwrap();
    let row = state
        .db
        .get_provider_by_id("official-test", &AppType::Codex)
        .unwrap()
        .unwrap();
    let base = ProviderService::editor_view(
        &state,
        AppType::Codex,
        &row.settings_config,
        Some("official"),
    )
    .unwrap()
    .settings;
    let before = read_live();
    let text = base["config"].as_str().unwrap();
    assert!(text.contains("name = \"OpenAI\""));
    let mut edited = row.clone();
    edited.settings_config = base.clone();
    edited.settings_config["config"] = json!(text
        .replace("name = \"OpenAI\"", "name = \"mine\"")
        .replace(
            "approval_policy = \"on-request\"",
            "approval_policy = \"never\""
        ));
    let err = ProviderService::update_from_editor(
        &state,
        AppType::Codex,
        None,
        edited,
        Some(editor_save(&base, "refuse")),
    )
    .expect_err("generated route edit must not report success");
    assert!(err.to_string().contains("model_providers.custom.name"));
    assert_eq!(read_live(), before, "live remains byte-for-byte unchanged");
    let after = state
        .db
        .get_provider_by_id("official-test", &AppType::Codex)
        .unwrap()
        .unwrap();
    assert_eq!(
        after.settings_config, row.settings_config,
        "provider row remains unchanged"
    );

    let mut edited = row;
    edited.settings_config = base.clone();
    edited.settings_config["config"] = json!(text.replace(
        "approval_policy = \"on-request\"",
        "approval_policy = \"never\""
    ));
    ProviderService::update_from_editor(
        &state,
        AppType::Codex,
        None,
        edited,
        Some(editor_save(&base, "refuse")),
    )
    .expect("ordinary global edit saves");
    assert!(read_live().contains("approval_policy = \"never\""));
}

/// Codex 官方卡的编辑器：auth.json 框显示盘上真实的登录（Codex 轮换过 token，行里旧版
/// 回填的快照早就对不上了）；不改直接保存，行里原来的 auth 不变、盘上的登录也不动。
#[test]
fn codex_editor_official_auth_shows_disk_login_and_keeps_row_auth() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let login = |access: &str| {
        json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": {
                "access_token": access,
                "refresh_token": format!("{access}-refresh"),
                "account_id": "acct-official"
            }
        })
    };
    write_codex_live_atomic(&login("fresh"), Some("")).expect("seed live login");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "codex-official".to_string();
        for (id, auth) in [("codex-official", login("stale")), ("follow", json!({}))] {
            let mut provider = Provider::with_id(
                id.to_string(),
                id.to_string(),
                json!({ "auth": auth, "config": "" }),
                None,
            );
            provider.category = Some("official".to_string());
            manager.providers.insert(id.to_string(), provider);
        }
    }
    let state = create_test_state_with_config(&initial_config).expect("create test state");

    for (id, stored_auth) in [("codex-official", login("stale")), ("follow", json!({}))] {
        let row = state
            .db
            .get_provider_by_id(id, &AppType::Codex)
            .expect("read provider")
            .expect("provider exists");
        let view = ProviderService::editor_view(
            &state,
            AppType::Codex,
            &row.settings_config,
            Some("official"),
        )
        .expect("editor view");
        assert_eq!(
            view.settings.pointer("/auth/tokens/access_token"),
            Some(&json!("fresh")),
            "{id}: the auth.json box shows the login on disk, not the row snapshot"
        );

        let mut provider = row.clone();
        provider.settings_config = view.settings.clone();
        ProviderService::update_from_editor(
            &state,
            AppType::Codex,
            None,
            provider,
            Some(editor_save(&view.settings, "refuse")),
        )
        .expect("save unchanged editor");

        let saved = state
            .db
            .get_provider_by_id(id, &AppType::Codex)
            .expect("read provider")
            .expect("provider exists");
        assert_eq!(
            saved.settings_config.get("auth"),
            Some(&stored_auth),
            "{id}: an untouched auth box must not capture the disk login into the row"
        );
        let on_disk: serde_json::Value =
            read_json_file(&cc_switch_lib::get_codex_auth_path()).expect("read auth.json");
        assert_eq!(
            on_disk,
            login("fresh"),
            "{id}: saving leaves auth.json alone"
        );
    }
}

/// 打开 Codex 官方卡的编辑器：前端把卡的 id 和 meta 一起传进来。
fn open_codex_official_editor(
    state: &cc_switch_lib::AppState,
    id: &str,
) -> (Provider, serde_json::Value) {
    let row = state
        .db
        .get_provider_by_id(id, &AppType::Codex)
        .expect("read provider")
        .expect("provider exists");
    let view = ProviderService::editor_view_with_meta(
        state,
        AppType::Codex,
        &row.settings_config,
        Some("official"),
        Some(id),
        row.meta.as_ref(),
    )
    .expect("editor view");
    (row, view.settings)
}

/// #10969：正在用的官方卡，`/model` 选的模型和推理档位只在 config.toml 里、行里没有。
/// 重写同一张卡不是切换：没动过的不能删，动过的才存进行；切到别的卡照样清掉。
#[test]
fn saving_the_current_codex_official_card_keeps_the_model_picked_in_codex() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let login = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": { "access_token": "a", "refresh_token": "r", "account_id": "acct" }
    });
    let live = "# mine\nmodel = \"gpt-6.3-sol\" # picked\nmodel_reasoning_effort = \"high\"\napproval_policy = \"on-request\"\n\n[agents]\ndefault_subagent_model = \"gpt-6.3-luna\"\nmax_threads = 4\n\n[model_providers.openai-http]\nname = \"OpenAI HTTP\"\nsupports_websockets = false\n";
    write_codex_live_atomic(&login, Some(live)).expect("seed live");

    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "official-a".to_string();
        for id in ["official-a", "official-b"] {
            let mut provider = Provider::with_id(
                id.to_string(),
                id.to_string(),
                json!({ "auth": {}, "config": "" }),
                None,
            );
            provider.category = Some("official".to_string());
            manager.providers.insert(id.to_string(), provider);
        }
    }
    let state = create_test_state_with_config(&initial_config).expect("create test state");
    let read_live = || {
        std::fs::read_to_string(cc_switch_lib::get_codex_config_path()).expect("read config.toml")
    };
    let row_config = |id: &str| {
        let row = state
            .db
            .get_provider_by_id(id, &AppType::Codex)
            .expect("read provider")
            .expect("provider exists");
        row.settings_config["config"].as_str().unwrap().to_string()
    };
    let save = |row: &Provider, base: &serde_json::Value, config: &str| {
        let mut provider = row.clone();
        provider.name = "renamed".to_string();
        provider.settings_config = base.clone();
        provider.settings_config["config"] = json!(config);
        ProviderService::update_from_editor(
            &state,
            AppType::Codex,
            None,
            provider,
            Some(editor_save(base, "refuse")),
        )
        .expect("save");
    };

    // 正在用的这张卡显示盘上的值；没在用的那张显示切过去之后的样子。
    let (row, base) = open_codex_official_editor(&state, "official-a");
    let shown = base["config"].as_str().unwrap().to_string();
    assert_eq!(shown, live);
    let (_, other) = open_codex_official_editor(&state, "official-b");
    assert!(!other["config"].as_str().unwrap().contains("gpt-6.3"));

    // 只改名字：文件一个字节都不变，盘上的模型也不收进行。
    save(&row, &base, &shown);
    assert_eq!(read_live(), live);
    assert_eq!(row_config("official-a"), "");

    // 打开编辑器之后又在 Codex 里换了模型：没动过这一行就留着新的。
    let (row, base) = open_codex_official_editor(&state, "official-a");
    let picked = live.replace("gpt-6.3-sol", "gpt-6.3-astra");
    std::fs::write(cc_switch_lib::get_codex_config_path(), &picked).expect("pick in codex");
    save(&row, &base, &shown.replace("on-request", "never"));
    assert_eq!(read_live(), picked.replace("on-request", "never"));

    // 不经编辑器的保存、改会话历史开关时的重写也一样。
    let (row, _) = open_codex_official_editor(&state, "official-a");
    ProviderService::update(&state, AppType::Codex, None, row).expect("plain update");
    assert!(cc_switch_lib::reapply_current_codex_official_live(&state).expect("reapply"));
    assert_eq!(read_live(), picked.replace("on-request", "never"));

    // 改了模型：存进行、写进 live；删掉推理档位和子代理模型：从 live 删。
    let (row, base) = open_codex_official_editor(&state, "official-a");
    let edited = base["config"]
        .as_str()
        .unwrap()
        .replace("gpt-6.3-astra", "gpt-6.3-terra")
        .replace("model_reasoning_effort = \"high\"\n", "")
        .replace("default_subagent_model = \"gpt-6.3-luna\"\n", "");
    save(&row, &base, &edited);
    assert_eq!(read_live(), edited);
    assert_eq!(row_config("official-a").trim(), "model = \"gpt-6.3-terra\"");

    // 行里存着的模型删掉也从 live 删。
    let (row, base) = open_codex_official_editor(&state, "official-a");
    let edited = edited.replace("model = \"gpt-6.3-terra\" # picked\n", "");
    save(&row, &base, &edited);
    assert!(!read_live().contains("gpt-6.3"), "{}", read_live());
    assert_eq!(row_config("official-a").trim(), "");

    // 切到另一张官方卡是切换：上一张卡用着的模型照旧清掉。
    std::fs::write(cc_switch_lib::get_codex_config_path(), live).expect("pick in codex");
    let (row, base) = open_codex_official_editor(&state, "official-a");
    ProviderService::switch(&state, AppType::Codex, "official-b").expect("switch");
    let switched = read_live();
    assert!(!switched.contains("gpt-6.3"), "{switched}");
    assert!(!switched.contains("model_reasoning_effort"), "{switched}");
    assert!(switched.contains("max_threads = 4"), "{switched}");

    // 编辑器开着时切走了：在旧卡上删掉推理档位，不能删到现在这张卡头上。
    std::fs::write(cc_switch_lib::get_codex_config_path(), live).expect("pick in codex");
    let edited = live.replace("model_reasoning_effort = \"high\"\n", "");
    save(&row, &base, &edited);
    assert_eq!(read_live(), live);

    // 同步（如云端下载之后）不知道 live 是谁写的：照旧清空，不留下别家的模型名。
    ProviderService::sync_current_provider_for_app(&state, AppType::Codex).expect("sync");
    assert!(!read_live().contains("gpt-6.3"), "{}", read_live());
}

/// 第三方卡的行里没写推理档位时，`/model` 选的档位同样不因保存而丢；模型名照旧只看行。
#[test]
fn saving_the_current_codex_third_party_card_keeps_the_effort_picked_in_codex() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let config = |url: &str| {
        format!("model_provider = \"custom\"\nmodel = \"glm-5.4\"\n\n[model_providers.custom]\nname = \"relay\"\nbase_url = \"{url}\"\nwire_api = \"responses\"\n")
    };
    let mut initial_config = MultiAppConfig::default();
    {
        let manager = initial_config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "relay-b".to_string();
        for id in ["relay-a", "relay-b"] {
            let mut provider = Provider::with_id(
                id.to_string(),
                id.to_string(),
                json!({
                    "auth": { "OPENAI_API_KEY": format!("sk-{id}") },
                    "config": config(&format!("https://{id}.example.com/v1")),
                }),
                None,
            );
            provider.category = Some("custom".to_string());
            manager.providers.insert(id.to_string(), provider);
        }
    }
    let state = create_test_state_with_config(&initial_config).expect("create test state");
    let path = cc_switch_lib::get_codex_config_path();
    let read_live = || std::fs::read_to_string(&path).expect("read config.toml");
    let row = |id: &str| {
        state
            .db
            .get_provider_by_id(id, &AppType::Codex)
            .expect("read provider")
            .expect("provider exists")
    };
    let open = |id: &str| {
        let row = row(id);
        ProviderService::editor_view_with_meta(
            &state,
            AppType::Codex,
            &row.settings_config,
            Some("custom"),
            Some(id),
            row.meta.as_ref(),
        )
        .expect("editor view")
        .settings
    };
    let save = |id: &str, base: &serde_json::Value, config: &str| {
        let mut provider = row(id);
        provider.settings_config = base.clone();
        provider.settings_config["config"] = json!(config);
        ProviderService::update_from_editor(
            &state,
            AppType::Codex,
            None,
            provider,
            Some(editor_save(base, "refuse")),
        )
        .expect("save");
    };
    let pick = || {
        let picked = format!(
            "model_reasoning_effort = \"xhigh\"\nplan_mode_reasoning_effort = \"high\"\nreview_model = \"glm-old\"\n{}",
            read_live()
        );
        std::fs::write(&path, picked).expect("pick in codex");
    };

    ProviderService::switch(&state, AppType::Codex, "relay-a").expect("switch");
    assert!(!read_live().contains("reasoning_effort"));
    pick();

    // 编辑器显示档位、不显示行里没有的模型名；没在用的卡都不显示。
    let base = open("relay-a");
    let shown = base["config"].as_str().unwrap().to_string();
    assert!(
        shown.contains("model_reasoning_effort = \"xhigh\""),
        "{shown}"
    );
    assert!(!shown.contains("glm-old"), "{shown}");
    assert!(!open("relay-b")["config"]
        .as_str()
        .unwrap()
        .contains("xhigh"));

    // 改地址：档位留着、不收进行，行里没写的模型名照旧清掉。
    save(
        "relay-a",
        &base,
        &shown.replace("relay-a.example.com", "new.example.com"),
    );
    let live = read_live();
    assert!(live.contains("https://new.example.com/v1"), "{live}");
    assert!(
        live.contains("model_reasoning_effort = \"xhigh\""),
        "{live}"
    );
    assert!(
        live.contains("plan_mode_reasoning_effort = \"high\""),
        "{live}"
    );
    assert!(!live.contains("glm-old"), "{live}");
    let stored = row("relay-a").settings_config["config"].to_string();
    assert!(!stored.contains("reasoning_effort"), "{stored}");

    // 改了就存进行，删了就从 live 删。
    let base = open("relay-a");
    let edited = base["config"]
        .as_str()
        .unwrap()
        .replace("\"xhigh\"", "\"low\"")
        .replace("plan_mode_reasoning_effort = \"high\"\n", "");
    save("relay-a", &base, &edited);
    let live = read_live();
    assert!(live.contains("model_reasoning_effort = \"low\""), "{live}");
    assert!(!live.contains("plan_mode_reasoning_effort"), "{live}");
    let stored = row("relay-a").settings_config["config"].to_string();
    assert!(stored.contains("model_reasoning_effort"), "{stored}");

    // 切到另一家照旧清空。
    ProviderService::switch(&state, AppType::Codex, "relay-b").expect("switch");
    assert!(!read_live().contains("reasoning_effort"), "{}", read_live());
}

#[test]
fn omp_edit_save_keeps_every_byte_outside_the_edited_entry() {
    use cc_switch_lib::update_settings;
    use std::fs;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let agent_dir = home.join(".omp/agent");
    fs::create_dir_all(&agent_dir).unwrap();
    let models_path = agent_dir.join("models.yml");
    let sibling = "  # hand-written sibling\n  other:\n    baseUrl: https://other.test/v1 # keep\n";
    fs::write(
        &models_path,
        format!("# managed by me\nproviders:\n  duolalab:\n    baseUrl: https://api.duolalab.test/v1\n    api: openai-completions\n    apiKey: sk-live\n    models:\n    - id: glm-4.7\n{sibling}"),
    )
    .unwrap();
    update_settings(cc_switch_lib::AppSettings {
        omp_config_dir: Some(agent_dir.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    let state = create_test_state().expect("create test state");

    let mut edited = ProviderService::list(&state, AppType::Omp)
        .expect("list")
        .get("duolalab")
        .cloned()
        .expect("provider imported from models.yml");
    edited.settings_config["name"] = json!("Duolalab");
    ProviderService::update(&state, AppType::Omp, Some("duolalab"), edited)
        .expect("edit save must not conflict");

    let after = fs::read_to_string(&models_path).unwrap();
    assert!(
        after.starts_with("# managed by me\nproviders:\n  duolalab:\n"),
        "{after}"
    );
    assert!(after.contains("name: Duolalab"), "{after}");
    assert!(after.ends_with(sibling), "{after}");
}

const GROK_OIDC_SCOPE: &str = "https://auth.x.ai::b1a00492-073a-47ea-816f-4c329264a828";

fn grok_official(id: &str, account: Option<&str>) -> Provider {
    let mut provider = Provider::with_id(
        id.to_string(),
        "Grok Official".to_string(),
        json!({ "config": "" }),
        None,
    );
    provider.category = Some("official".to_string());
    if let Some(account) = account {
        provider.meta = Some(
            serde_json::from_value(json!({
                "authBinding": {
                    "source": "managed_account",
                    "authProvider": "xai_oauth",
                    "accountId": account
                }
            }))
            .expect("meta"),
        );
    }
    provider
}

/// 写一份 Grok CLI 登录的是 `user` 的 `auth.json`，返回路径和内容
fn write_grok_auth(user: &str) -> (std::path::PathBuf, Vec<u8>) {
    let auth_path = cc_switch_lib::get_grok_config_path()
        .parent()
        .expect("grok dir")
        .join("auth.json");
    std::fs::create_dir_all(auth_path.parent().unwrap()).unwrap();
    let auth = serde_json::to_vec_pretty(
        &json!({ GROK_OIDC_SCOPE: { "user_id": user, "key": "at", "refresh_token": "rt" } }),
    )
    .unwrap();
    std::fs::write(&auth_path, &auth).unwrap();
    (auth_path, auth)
}

#[test]
/// 切回「跟随 Grok CLI 登录」时，CLI 已经是原来的号：只删登录暂存，不动 auth.json。
fn grok_follow_cli_card_drops_the_stash_when_cli_is_already_back() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let (auth_path, auth) = write_grok_auth("native-user");
    let stash_path = home.join(".cc-switch").join("grok-login-stash.json");
    std::fs::create_dir_all(stash_path.parent().unwrap()).unwrap();
    std::fs::write(
        &stash_path,
        serde_json::to_vec(&json!({"version": 1, "user_id": "native-user", "file_existed": true}))
            .unwrap(),
    )
    .unwrap();

    let state = create_test_state().expect("state");
    state
        .db
        .save_provider(
            &AppType::GrokBuild,
            &grok_official("grokbuild-official", None),
        )
        .expect("save");
    ProviderService::switch(&state, AppType::GrokBuild, "grokbuild-official").expect("switch");

    assert!(!stash_path.exists(), "stash should be consumed");
    assert_eq!(std::fs::read(&auth_path).unwrap(), auth);
}

#[test]
/// 绑了账号的卡，Grok CLI 登录的已经是这个号：不写 auth.json，也不建暂存。
fn grok_bound_card_leaves_auth_alone_when_cli_already_uses_the_account() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let (auth_path, auth) = write_grok_auth("user-a");

    let state = create_test_state().expect("state");
    state
        .db
        .save_provider(
            &AppType::GrokBuild,
            &grok_official("grok-a", Some("user-a")),
        )
        .expect("save");
    ProviderService::switch(&state, AppType::GrokBuild, "grok-a").expect("switch");

    assert_eq!(std::fs::read(&auth_path).unwrap(), auth);
    assert!(!home
        .join(".cc-switch")
        .join("grok-login-stash.json")
        .exists());
}

#[test]
/// 第三方卡和没有暂存的「跟随 Grok CLI 登录」卡都不碰 auth.json。
fn grok_unbound_and_third_party_cards_do_not_touch_auth() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let (auth_path, auth) = write_grok_auth("someone");

    let state = create_test_state().expect("state");
    state
        .db
        .save_provider(
            &AppType::GrokBuild,
            &grok_official("grokbuild-official", None),
        )
        .expect("save official");
    state
        .db
        .save_provider(
            &AppType::GrokBuild,
            &Provider::with_id(
                "grok-relay".to_string(),
                "Relay".to_string(),
                json!({ "config": "[models]\ndefault = \"grok-4.5\"\n\n[model.\"grok-4.5\"]\nmodel = \"grok-4.5\"\nbase_url = \"https://relay.example/v1\"\nname = \"Relay\"\napi_key = \"xai-relay\"\napi_backend = \"responses\"\ncontext_window = 500000\n" }),
                None,
            ),
        )
        .expect("save relay");

    ProviderService::switch(&state, AppType::GrokBuild, "grok-relay").expect("relay");
    assert_eq!(std::fs::read(&auth_path).unwrap(), auth);
    ProviderService::switch(&state, AppType::GrokBuild, "grokbuild-official").expect("official");
    assert_eq!(std::fs::read(&auth_path).unwrap(), auth);
}

#[test]
/// 直连模式下在编辑器里把当前 Grok 官方卡解绑（改回「跟随 Grok CLI 登录」）：保存时就按暂存
/// 还原 Grok CLI 的登录，不用等下次切卡。原来没登录，就删掉托管账号那一条，其余键不动。
fn grok_editor_unbinding_current_card_restores_cli_login() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 托管账号 user-a 的登录（没有 refresh token，不用联网收进授权中心）
    let (auth_path, _) = write_grok_auth("user-a");
    std::fs::write(
        &auth_path,
        serde_json::to_vec_pretty(&json!({
            "other": { "keep": true },
            GROK_OIDC_SCOPE: { "user_id": "user-a", "key": "at" }
        }))
        .unwrap(),
    )
    .unwrap();
    let stash_path = home.join(".cc-switch").join("grok-login-stash.json");
    std::fs::create_dir_all(stash_path.parent().unwrap()).unwrap();
    std::fs::write(
        &stash_path,
        serde_json::to_vec(&json!({"version": 1, "user_id": null, "file_existed": true})).unwrap(),
    )
    .unwrap();

    let state = create_test_state().expect("state");
    state
        .db
        .save_provider(
            &AppType::GrokBuild,
            &grok_official("grok-a", Some("user-a")),
        )
        .expect("save");
    ProviderService::switch(&state, AppType::GrokBuild, "grok-a").expect("switch");
    assert!(stash_path.exists(), "the bound card keeps the stash");

    let row = state
        .db
        .get_provider_by_id("grok-a", &AppType::GrokBuild)
        .expect("read provider")
        .expect("provider exists");
    let view = ProviderService::editor_view(
        &state,
        AppType::GrokBuild,
        &row.settings_config,
        Some("official"),
    )
    .expect("editor view");
    let mut provider = row.clone();
    provider.meta = None;
    provider.settings_config = view.settings.clone();
    assert!(ProviderService::update_from_editor(
        &state,
        AppType::GrokBuild,
        None,
        provider,
        Some(editor_save(&view.settings, "refuse")),
    )
    .is_err());
    assert!(stash_path.exists(), "rejected unbind must keep the stash");

    state
        .db
        .save_provider(&AppType::GrokBuild, &grok_official("grok-unbound", None))
        .expect("save unbound card");
    ProviderService::switch(&state, AppType::GrokBuild, "grok-unbound")
        .expect("switch to unbound card");

    let auth: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&auth_path).unwrap()).unwrap();
    assert_eq!(auth, json!({ "other": { "keep": true } }));
    assert!(!stash_path.exists(), "stash should be consumed");
}

#[test]
fn provider_service_switch_missing_provider_returns_error() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let state = create_test_state().expect("create test state");

    let err = ProviderService::switch(&state, AppType::Claude, "missing")
        .expect_err("switching missing provider should fail");
    match err {
        AppError::Message(msg) => {
            assert!(
                msg.contains("不存在") || msg.contains("not found"),
                "expected provider not found message, got {msg}"
            );
        }
        other => panic!("expected Message error for provider not found, got {other:?}"),
    }
}
