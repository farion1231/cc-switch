use cc_switch_lib::{AppType, McpApps, McpServer, McpService, Provider, ProviderService};
use serde_json::json;
use std::{ffi::OsString, fs, path::PathBuf};

use crate::support::{create_test_state, reset_test_fs, test_mutex};

struct DshHome {
    directory: tempfile::TempDir,
    previous: Option<OsString>,
}
impl DshHome {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let previous = std::env::var_os("DSH_HOME");
        std::env::set_var("DSH_HOME", directory.path());
        fs::create_dir_all(directory.path().join("profiles/web")).unwrap();
        Self {
            directory,
            previous,
        }
    }
    fn config(&self) -> PathBuf {
        self.directory.path().join("profiles/web/cordis.patch.yml")
    }
}
impl Drop for DshHome {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var("DSH_HOME", value),
            None => std::env::remove_var("DSH_HOME"),
        }
    }
}
fn provider(id: &str) -> Provider {
    Provider::with_id(
        id.into(),
        id.into(),
        json!({"api":"openai-completions","options":{"baseURL":"https://example.com/v1","apiKey":"test-value"},"models":{"model":{"limit":{"context":100000}}}}),
        None,
    )
}

#[test]
fn dsh_provider_lifecycle_preserves_native_plugins_and_reusable_profiles() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();
    let native = "# native\n- id: llm-pi-ai\n  config:\n    providers:\n      native: {api: openai-completions, baseURL: 'https://native.example/v1', apiKeyEnv: NATIVE_KEY, models: [{id: native-model}]}\n- id: other\n  config: {value: !!js process.env.USER_VALUE}\n";
    fs::write(home.config(), native).unwrap();
    let imported = ProviderService::list(&state, AppType::Dsh).unwrap();
    assert_eq!(
        imported["native"]
            .meta
            .as_ref()
            .unwrap()
            .live_config_managed,
        Some(true)
    );
    ProviderService::add(&state, AppType::Dsh, provider("draft"), false).unwrap();
    assert_eq!(fs::read_to_string(home.config()).unwrap(), native);
    ProviderService::switch(&state, AppType::Dsh, "draft").unwrap();
    let entries = ProviderService::list(&state, AppType::Dsh).unwrap();
    assert_eq!(
        entries["draft"].meta.as_ref().unwrap().live_config_managed,
        Some(true)
    );
    let mut edited = entries["draft"].clone();
    edited.settings_config["options"]["baseURL"] = json!("https://updated.example/v1");
    ProviderService::update(&state, AppType::Dsh, None, edited).unwrap();
    assert!(fs::read_to_string(home.config())
        .unwrap()
        .contains("https://updated.example/v1"));
    assert!(ProviderService::add(&state, AppType::Dsh, provider("native"), true).is_err());
    ProviderService::remove_from_live_config(&state, AppType::Dsh, "draft").unwrap();
    let entries = ProviderService::list(&state, AppType::Dsh).unwrap();
    assert_eq!(
        entries["draft"].meta.as_ref().unwrap().live_config_managed,
        Some(false)
    );
    assert!(fs::read_to_string(home.config())
        .unwrap()
        .contains("value: !!js process.env.USER_VALUE"));
    assert!(entries.contains_key("native"));
    ProviderService::delete(&state, AppType::Dsh, "draft").unwrap();
    assert!(state
        .db
        .get_provider_by_id("draft", &AppType::Dsh)
        .unwrap()
        .is_none());
}

#[test]
fn dsh_directory_setting_takes_precedence_over_dsh_home() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = DshHome::new();
    let configured = home.directory.path().join("configured-dsh");
    cc_switch_lib::update_settings(cc_switch_lib::AppSettings {
        dsh_config_dir: Some(configured.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    let state = create_test_state().unwrap();

    ProviderService::add(&state, AppType::Dsh, provider("draft"), true).unwrap();

    let written = configured.join("profiles/web/cordis.patch.yml");
    assert!(fs::read_to_string(&written)
        .unwrap()
        .contains("https://example.com/v1"));
    assert!(!home.config().exists());
    reset_test_fs();
}

#[test]
fn dsh_mcp_failure_leaves_native_file_and_managed_flags_unchanged() {
    let _guard = test_mutex().lock().unwrap();
    let _versions = cc_switch_lib::dsh_versions_test_guard(Some("0.3.0-rc.2"), Some("0.3.0-rc.2"));
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();
    let server = McpServer {
        id: "test".into(),
        name: "Test".into(),
        server: json!({"type":"stdio","command":"node","args":["server.js"]}),
        apps: McpApps {
            dsh: true,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    McpService::upsert_server(&state, server.clone()).unwrap();
    let original = fs::read(home.config()).unwrap();
    let patches: serde_yaml::Value = serde_yaml::from_slice(&original).unwrap();
    assert_eq!(patches[0]["insert"][0]["config"]["serverName"], "test");
    let mut invalid = server.clone();
    invalid.server = json!({"type":"sse","url":"https://example.com/sse"});
    assert!(McpService::upsert_server(&state, invalid).is_err());
    assert_eq!(fs::read(home.config()).unwrap(), original);
    assert_eq!(
        state.db.get_all_mcp_servers().unwrap()["test"].server,
        server.server
    );
    McpService::toggle_app(&state, "test", AppType::Dsh, false).unwrap();
    assert!(!state.db.get_all_mcp_servers().unwrap()["test"].apps.dsh);
    let disabled: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(home.config()).unwrap()).unwrap();
    assert_eq!(
        disabled[0]["insert"][0]["name"],
        "@deepseek-ai/dsh-mcp-manager/server"
    );
    assert_eq!(disabled[0]["insert"][0]["disabled"], true);
    assert_eq!(disabled[0]["insert"][0]["config"]["serverName"], "test");
    assert!(McpService::delete_server(&state, "test").unwrap());
    let empty: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(home.config()).unwrap()).unwrap();
    assert_eq!(empty, serde_yaml::Value::Sequence(vec![]));
}

#[test]
fn dsh_mcp_disable_preserves_dsh_side_adjustments_across_re_enable_and_delete() {
    let _guard = test_mutex().lock().unwrap();
    let _versions = cc_switch_lib::dsh_versions_test_guard(Some("0.3.0-rc.2"), Some("0.3.0-rc.2"));
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();
    let server = McpServer {
        id: "github".into(),
        name: "GitHub".into(),
        server: json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "github-mcp"],
            "env": {"GITHUB_TOKEN": "ghp_secret"}
        }),
        apps: McpApps {
            dsh: true,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    McpService::upsert_server(&state, server.clone()).unwrap();

    // Simulate a DSH-side customization on both web and desktop profiles.
    for profile in ["web", "desktop"] {
        let path = home
            .directory
            .path()
            .join(format!("profiles/{profile}/cordis.patch.yml"));
        let mut patches: serde_yaml::Value =
            serde_yaml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        patches[0]["insert"][0]["config"]["toolCallTimeoutMs"] = serde_yaml::Value::from(15000);
        fs::write(&path, serde_yaml::to_string(&patches).unwrap()).unwrap();
    }

    // Disabling in CC Switch keeps the row and DSH-side adjustments, only setting `disabled: true`.
    McpService::toggle_app(&state, "github", AppType::Dsh, false).unwrap();
    assert!(!state.db.get_all_mcp_servers().unwrap()["github"].apps.dsh);
    let after_disable: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(home.config()).unwrap()).unwrap();
    let entry = &after_disable[0]["insert"][0];
    assert_eq!(entry["disabled"], true);
    assert_eq!(entry["config"]["toolCallTimeoutMs"], 15000);
    assert_eq!(
        entry["config"]["env"]["GITHUB_TOKEN"],
        "${credential:MCP_GITHUB_ENV_GITHUB_TOKEN}"
    );

    // Deleting the server in CC Switch while disabled preserves the DSH-customized row.
    assert!(McpService::delete_server(&state, "github").unwrap());
    assert!(fs::read_to_string(home.config())
        .unwrap()
        .contains("toolCallTimeoutMs"));

    // Re-importing brings it back disabled, and re-enabling clears `disabled` while keeping tweaks.
    assert_eq!(
        McpService::import_from_app(&state, &AppType::Dsh).unwrap(),
        1
    );
    let imported = &state.db.get_all_mcp_servers().unwrap()["github"];
    assert!(!imported.apps.dsh);
    assert_eq!(imported.server["env"]["GITHUB_TOKEN"], "ghp_secret");

    McpService::toggle_app(&state, "github", AppType::Dsh, true).unwrap();
    let reenabled: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(home.config()).unwrap()).unwrap();
    assert!(reenabled[0]["insert"][0].get("disabled").is_none());
    assert_eq!(
        reenabled[0]["insert"][0]["config"]["toolCallTimeoutMs"],
        15000
    );
}

#[test]
fn dsh_mcp_delete_while_disabled_cleans_unmodified_managed_entry_only() {
    let _guard = test_mutex().lock().unwrap();
    let _versions = cc_switch_lib::dsh_versions_test_guard(Some("0.3.0-rc.2"), Some("0.3.0-rc.2"));
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();
    let server = McpServer {
        id: "clean".into(),
        name: "Clean".into(),
        server: json!({"type": "stdio", "command": "node", "env": {"KEY": "val"}}),
        apps: McpApps {
            dsh: true,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    McpService::upsert_server(&state, server).unwrap();
    McpService::toggle_app(&state, "clean", AppType::Dsh, false).unwrap();
    assert!(McpService::delete_server(&state, "clean").unwrap());
    let empty: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(home.config()).unwrap()).unwrap();
    assert_eq!(empty, serde_yaml::Value::Sequence(vec![]));
}

#[test]
fn dsh_mcp_startup_migrates_legacy_rows_even_after_profile_receipt_exists() {
    let _guard = test_mutex().lock().unwrap();
    let _versions = cc_switch_lib::dsh_versions_test_guard(Some("0.3.0-rc.2"), Some("0.3.0-rc.2"));
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();

    fs::write(
        home.directory.path().join(".cc-switch-profile-sync.json"),
        "[\"web\",\"desktop\"]",
    )
    .unwrap();
    fs::create_dir_all(home.directory.path().join("profiles/desktop")).unwrap();
    let legacy = concat!(
        "- insert:\n",
        "  - id: cc-switch-mcp-legacy\n",
        "    name: '@deepseek-ai/dsh-mcp-client'\n",
        "    config:\n",
        "      serverName: legacy\n",
        "      transport: stdio\n",
        "      command: node\n",
        "      env:\n",
        "        API_TOKEN: secret-legacy\n",
    );
    fs::write(home.config(), legacy).unwrap();
    fs::write(
        home.directory
            .path()
            .join("profiles/desktop/cordis.patch.yml"),
        legacy,
    )
    .unwrap();

    ProviderService::sync_current_to_live(&state).unwrap();

    for profile in ["web", "desktop"] {
        let patch: serde_yaml::Value = serde_yaml::from_str(
            &fs::read_to_string(
                home.directory
                    .path()
                    .join(format!("profiles/{profile}/cordis.patch.yml")),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            patch[0]["insert"][0]["name"],
            "@deepseek-ai/dsh-mcp-manager/server"
        );
        assert_eq!(
            patch[0]["insert"][0]["config"]["env"]["API_TOKEN"],
            "${credential:MCP_LEGACY_ENV_API_TOKEN}"
        );
    }
    let discovery = McpService::scan_unmanaged(&state).unwrap();
    assert!(discovery.servers.iter().any(|s| s.id == "legacy"));
    assert_eq!(
        McpService::import_from_app(&state, &AppType::Dsh).unwrap(),
        1
    );
    assert_eq!(
        state.db.get_all_mcp_servers().unwrap()["legacy"].server["env"]["API_TOKEN"],
        "secret-legacy"
    );
    // Re-importing is idempotent even if DB server lacked explicit `"type"`.
    assert_eq!(
        McpService::import_from_app(&state, &AppType::Dsh).unwrap(),
        0
    );
}

#[test]
fn dsh_and_omp_mcp_writes_roll_back_together() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = DshHome::new();
    let omp_dir = home.directory.path().join("omp");
    fs::create_dir_all(&omp_dir).unwrap();
    let omp_path = omp_dir.join("mcp.json");
    cc_switch_lib::update_settings(cc_switch_lib::AppSettings {
        omp_config_dir: Some(omp_dir.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    let state = create_test_state().unwrap();
    let server: McpServer = serde_json::from_value(json!({
        "id": "shared", "name": "Shared MCP",
        "server": {"type": "stdio", "command": "node", "args": ["server.js"]},
        "apps": {"dsh": true, "omp": true}
    }))
    .unwrap();

    McpService::upsert_server(&state, server.clone()).unwrap();
    let saved = state.db.get_all_mcp_servers().unwrap()["shared"].clone();
    assert!(saved.apps.dsh && saved.apps.omp);
    let dsh_before = fs::read(home.config()).unwrap();
    let omp_before = fs::read(&omp_path).unwrap();

    fs::write(&omp_path, "invalid json").unwrap();
    let mut edited = server.clone();
    edited.server["args"] = json!(["updated.js"]);
    assert!(McpService::upsert_server(&state, edited).is_err());
    assert_eq!(fs::read(home.config()).unwrap(), dsh_before);
    assert_eq!(fs::read_to_string(&omp_path).unwrap(), "invalid json");
    assert_eq!(
        state.db.get_all_mcp_servers().unwrap()["shared"].server,
        server.server
    );
    assert!(McpService::delete_server(&state, "shared").is_err());
    assert_eq!(fs::read(home.config()).unwrap(), dsh_before);
    assert!(state
        .db
        .get_all_mcp_servers()
        .unwrap()
        .contains_key("shared"));

    fs::write(&omp_path, &omp_before).unwrap();
    fs::write(home.config(), "[").unwrap();
    assert!(McpService::delete_server(&state, "shared").is_err());
    assert_eq!(fs::read(&omp_path).unwrap(), omp_before);
    assert!(state
        .db
        .get_all_mcp_servers()
        .unwrap()
        .contains_key("shared"));

    fs::write(home.config(), &dsh_before).unwrap();
    assert!(McpService::delete_server(&state, "shared").unwrap());
    assert!(!state
        .db
        .get_all_mcp_servers()
        .unwrap()
        .contains_key("shared"));
    assert!(!fs::read_to_string(home.config())
        .unwrap()
        .contains("server.js"));
    let omp: serde_json::Value = serde_json::from_slice(&fs::read(&omp_path).unwrap()).unwrap();
    assert!(omp["mcpServers"].get("shared").is_none());
}

#[test]
fn dsh_mcp_old_and_unknown_versions_skip_migration_and_write_client_rows() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();

    fs::write(
        home.directory.path().join(".cc-switch-profile-sync.json"),
        "[\"web\",\"desktop\"]",
    )
    .unwrap();
    fs::create_dir_all(home.directory.path().join("profiles/desktop")).unwrap();
    let legacy = concat!(
        "- insert:\n",
        "  - id: cc-switch-mcp-legacy\n",
        "    name: '@deepseek-ai/dsh-mcp-client'\n",
        "    config:\n",
        "      serverName: legacy\n",
        "      transport: stdio\n",
        "      command: node\n",
        "      env:\n",
        "        API_TOKEN: secret-legacy\n",
    );
    fs::write(home.config(), legacy).unwrap();
    fs::write(
        home.directory
            .path()
            .join("profiles/desktop/cordis.patch.yml"),
        legacy,
    )
    .unwrap();

    for (cli, desktop) in [(Some("0.2.1-rc.5"), Some("0.2.2-rc.5")), (None, None)] {
        let _versions = cc_switch_lib::dsh_versions_test_guard(cli, desktop);
        ProviderService::sync_current_to_live(&state).unwrap();
        for profile in ["web", "desktop"] {
            let patch: serde_yaml::Value = serde_yaml::from_str(
                &fs::read_to_string(
                    home.directory
                        .path()
                        .join(format!("profiles/{profile}/cordis.patch.yml")),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(patch[0]["insert"][0]["name"], "@deepseek-ai/dsh-mcp-client");
            assert_eq!(
                patch[0]["insert"][0]["config"]["env"]["API_TOKEN"],
                "secret-legacy"
            );
        }
    }

    let _versions = cc_switch_lib::dsh_versions_test_guard(Some("0.2.1-rc.5"), Some("0.2.1-rc.5"));
    let server = McpServer {
        id: "demo".into(),
        name: "Demo".into(),
        server: json!({"type": "stdio", "command": "npx", "env": {"KEY": "val"}}),
        apps: McpApps {
            dsh: true,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    McpService::upsert_server(&state, server).unwrap();
    let patch: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(home.config()).unwrap()).unwrap();
    let demo = patch
        .as_sequence()
        .unwrap()
        .iter()
        .flat_map(|p| p["insert"].as_sequence().unwrap())
        .find(|e| e["config"]["serverName"] == "demo")
        .unwrap();
    assert_eq!(demo["name"], "@deepseek-ai/dsh-mcp-client");
    assert_eq!(demo["config"]["env"]["KEY"], "val");
}

#[test]
fn dsh_mcp_headless_and_acp_keep_client_rows_alongside_manager_web_and_desktop() {
    let _guard = test_mutex().lock().unwrap();
    let _versions = cc_switch_lib::dsh_versions_test_guard(Some("0.3.0-rc.2"), Some("0.3.0-rc.2"));
    reset_test_fs();
    let home = DshHome::new();
    for profile in ["desktop", "headless", "acp"] {
        let dir = home.directory.path().join(format!("profiles/{profile}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("cordis.patch.yml"), "[]\n").unwrap();
    }
    let state = create_test_state().unwrap();
    let server = McpServer {
        id: "demo".into(),
        name: "Demo".into(),
        server: json!({"type": "stdio", "command": "npx", "env": {"SECRET": "tok"}}),
        apps: McpApps {
            dsh: true,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    McpService::upsert_server(&state, server).unwrap();

    for profile in ["web", "desktop"] {
        let patch: serde_yaml::Value = serde_yaml::from_str(
            &fs::read_to_string(
                home.directory
                    .path()
                    .join(format!("profiles/{profile}/cordis.patch.yml")),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            patch[0]["insert"][0]["name"],
            "@deepseek-ai/dsh-mcp-manager/server"
        );
        assert_eq!(
            patch[0]["insert"][0]["config"]["env"]["SECRET"],
            "${credential:MCP_DEMO_ENV_SECRET}"
        );
    }
    for profile in ["headless", "acp"] {
        let patch: serde_yaml::Value = serde_yaml::from_str(
            &fs::read_to_string(
                home.directory
                    .path()
                    .join(format!("profiles/{profile}/cordis.patch.yml")),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(patch[0]["insert"][0]["name"], "@deepseek-ai/dsh-mcp-client");
        assert_eq!(patch[0]["insert"][0]["config"]["env"]["SECRET"], "tok");
    }
}

#[test]
fn dsh_mcp_edit_while_disabled_keeps_unmodified_tombstone_cleanable_on_delete() {
    let _guard = test_mutex().lock().unwrap();
    let _versions = cc_switch_lib::dsh_versions_test_guard(Some("0.3.0-rc.2"), Some("0.3.0-rc.2"));
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();

    let server = McpServer {
        id: "svc".into(),
        name: "Service".into(),
        server: json!({
            "type": "stdio",
            "command": "node",
            "toolCallTimeoutMs": 12000,
            "env": {"KEY": "v1"}
        }),
        apps: McpApps {
            dsh: true,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    McpService::upsert_server(&state, server.clone()).unwrap();
    McpService::toggle_app(&state, "svc", AppType::Dsh, false).unwrap();

    // Edit in CC Switch while DSH remains unchecked.
    let mut updated = server;
    updated.apps.dsh = false;
    updated.server = json!({
        "type": "stdio",
        "command": "npx",
        "toolCallTimeoutMs": 18000,
        "env": {"KEY": "v2"}
    });
    McpService::upsert_server(&state, updated).unwrap();

    let patch: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(home.config()).unwrap()).unwrap();
    assert_eq!(patch[0]["insert"][0]["disabled"], true);
    assert_eq!(patch[0]["insert"][0]["config"]["command"], "npx");
    assert_eq!(patch[0]["insert"][0]["config"]["toolCallTimeoutMs"], 18000);

    // Deleting the server cleans the updated disabled tombstone and its unused credential.
    assert!(McpService::delete_server(&state, "svc").unwrap());
    let empty: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(home.config()).unwrap()).unwrap();
    assert_eq!(empty, serde_yaml::Value::Sequence(vec![]));
    let creds: serde_yaml::Value = serde_yaml::from_str(
        &fs::read_to_string(home.directory.path().join(".credentials.yaml")).unwrap(),
    )
    .unwrap();
    assert!(creds["refs"].get("MCP_SVC_ENV_KEY").is_none());
}
