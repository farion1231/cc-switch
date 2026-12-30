use cc_switch_lib::{
    AppType, McpApps, McpServer, McpService, Prompt, PromptService, Provider, ProviderService,
};
use serde_json::json;
use std::fs;

use crate::support::{create_test_state, ensure_test_home, reset_test_fs, test_mutex};

fn sample_stepcode_provider(id: &str) -> Provider {
    Provider::with_id(
        id.into(),
        "StepFun Custom".into(),
        json!({
            "baseUrl": "https://api.stepfun.com/v1",
            "apiKey": "sk-step-test",
            "api": "openai-completions",
            "models": [{ "id": "step-5-preview", "name": "Step 5 Preview" }]
        }),
        None,
    )
}

#[test]
fn stepcode_provider_lifecycle_and_reserved_step_key() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let models_path = ensure_test_home().join(".stepcode/models.json");

    // Reserved "step" key is rejected case-insensitively and never creates models.json.
    for reserved in ["step", "STEP"] {
        assert!(ProviderService::add(
            &state,
            AppType::StepCode,
            sample_stepcode_provider(reserved),
            true
        )
        .is_err());
    }
    assert!(!models_path.exists());

    // Add live provider writes ~/.stepcode/models.json.
    ProviderService::add(
        &state,
        AppType::StepCode,
        sample_stepcode_provider("stepfun"),
        true,
    )
    .unwrap();
    assert!(models_path.exists());
    // The only declared ID belongs to the built-in Step account.
    assert!(!models_path.with_file_name("config.toml").exists());
    let live: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&models_path).unwrap()).unwrap();
    assert_eq!(
        live["providers"]["stepfun"]["baseUrl"],
        "https://api.stepfun.com/v1"
    );

    // Removing from live keeps DB record; deleting removes both.
    ProviderService::remove_from_live_config(&state, AppType::StepCode, "stepfun").unwrap();
    let live_after_remove: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&models_path).unwrap()).unwrap();
    assert!(live_after_remove["providers"].get("stepfun").is_none());
    assert!(state
        .db
        .get_provider_by_id("stepfun", &AppType::StepCode)
        .unwrap()
        .is_some());

    ProviderService::delete(&state, AppType::StepCode, "stepfun").unwrap();
    assert!(state
        .db
        .get_provider_by_id("stepfun", &AppType::StepCode)
        .unwrap()
        .is_none());
}

#[test]
fn stepcode_directory_override_keeps_provider_and_prompt_in_the_same_tree() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let root = tempfile::tempdir().unwrap();
    cc_switch_lib::update_settings(cc_switch_lib::AppSettings {
        stepcode_config_dir: Some(root.path().to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    let mut custom = sample_stepcode_provider("custom");
    custom.settings_config["models"] = json!([{"id": "step-5-preview"}, {"id": "step-5"}]);
    ProviderService::add(&state, AppType::StepCode, custom, true).unwrap();
    let prompt: Prompt = serde_json::from_value(json!({
        "id": "p1", "name": "Default", "content": "Custom root", "enabled": true
    }))
    .unwrap();
    PromptService::upsert_prompt(&state, AppType::StepCode, "p1", prompt).unwrap();
    assert!(root.path().join("models.json").exists());
    let config: toml::Value =
        toml::from_str(&fs::read_to_string(root.path().join("config.toml")).unwrap()).unwrap();
    assert_eq!(config["defaultProvider"].as_str(), Some("custom"));
    assert_eq!(config["defaultModel"].as_str(), Some("step-5"));
    assert_eq!(
        fs::read_to_string(root.path().join("agent/AGENTS.md")).unwrap(),
        "Custom root"
    );
    assert!(!ensure_test_home().join(".stepcode").exists());
    cc_switch_lib::update_settings(Default::default()).unwrap();
}

#[test]
fn stepcode_mcp_sync_preserves_toml_and_writes_sse() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let config_path = ensure_test_home().join(".stepcode/config.toml");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        &config_path,
        "# user comment\ndefaultProvider = \"stepfun\"\ndefaultModel = \"step-5-preview\"\n",
    )
    .unwrap();

    let apps = McpApps {
        stepcode: true,
        ..Default::default()
    };

    let stdio_server = McpServer {
        id: "fs".into(),
        name: "Filesystem".into(),
        server: json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]
        }),
        apps: apps.clone(),
        description: None,
        homepage: None,
        docs: None,
        notes: None,
        tags: vec![],
    };
    McpService::upsert_server(&state, stdio_server).unwrap();

    let toml_text = fs::read_to_string(&config_path).unwrap();
    assert!(toml_text.contains("# user comment"));
    assert!(toml_text.contains("defaultProvider = \"stepfun\""));
    assert!(toml_text.contains("[mcp_servers.fs]"));

    let sse_server = McpServer {
        id: "legacy-sse".into(),
        name: "Legacy SSE".into(),
        server: json!({
            "type": "sse",
            "url": "https://example.com/sse"
        }),
        apps: apps.clone(),
        description: None,
        homepage: None,
        docs: None,
        notes: None,
        tags: vec![],
    };
    McpService::upsert_server(&state, sse_server).unwrap();
    let config: toml::Value = toml::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
    let sse = &config["mcp_servers"]["legacy-sse"];
    assert_eq!(sse["url"].as_str(), Some("https://example.com/sse"));
    assert_eq!(sse["transport"].as_str(), Some("sse"));
    assert!(sse.get("type").is_none());
    assert_eq!(config["defaultProvider"].as_str(), Some("stepfun"));

    let unknown = McpServer {
        id: "unknown".into(),
        name: "Unknown".into(),
        server: json!({ "type": "websocket", "url": "https://example.com/ws" }),
        apps,
        description: None,
        homepage: None,
        docs: None,
        notes: None,
        tags: vec![],
    };
    assert!(McpService::upsert_server(&state, unknown).is_err());
}

#[test]
fn stepcode_mcp_import_conflict_preserves_native_server_on_resync() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let config_path = ensure_test_home().join(".stepcode/config.toml");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();

    // Another app already registered a server named "shared" in the DB.
    state
        .db
        .save_mcp_server(&McpServer {
            id: "shared".into(),
            name: "Shared Claude".into(),
            server: json!({
                "type": "stdio",
                "command": "npx",
                "args": ["-y", "claude-shared"]
            }),
            apps: McpApps {
                claude: true,
                ..Default::default()
            },
            description: None,
            homepage: None,
            docs: None,
            notes: None,
            tags: vec![],
        })
        .unwrap();

    // Step Code's native config.toml defines a different server under the same id.
    let native_toml = concat!(
        "[mcp_servers.shared]\n",
        "command = \"uvx\"\n",
        "args = [\"stepcode-shared\"]\n",
        "enabled = true\n",
    );
    fs::write(&config_path, native_toml).unwrap();

    // Import reports the conflict and leaves Step Code disabled on the DB record.
    let err = McpService::import_from_app(&state, &AppType::StepCode).unwrap_err();
    assert!(err.to_string().contains("'shared'"), "{err}");
    let stored = McpService::get_all_servers(&state).unwrap();
    assert!(!stored["shared"].apps.stepcode);

    // Resyncing Step Code must keep Step Code's native server untouched.
    McpService::sync_enabled_for_app(&state, &AppType::StepCode).unwrap();
    let after = fs::read_to_string(&config_path).unwrap();
    assert!(after.contains("command = \"uvx\""), "{after}");
    assert!(after.contains("stepcode-shared"), "{after}");
    assert!(!after.contains("claude-shared"), "{after}");
}

#[test]
fn stepcode_prompt_writes_to_agent_agents_md() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let prompt_path = ensure_test_home().join(".stepcode/agent/AGENTS.md");
    let prompt: Prompt = serde_json::from_value(json!({
        "id": "p1",
        "name": "Default",
        "content": "Step Code instructions",
        "enabled": true
    }))
    .unwrap();

    PromptService::upsert_prompt(&state, AppType::StepCode, "p1", prompt).unwrap();
    assert_eq!(
        fs::read_to_string(&prompt_path).unwrap(),
        "Step Code instructions"
    );
}
