use std::collections::HashMap;
use std::fs;

use serde_json::json;

use cc_switch_lib::{
    get_claude_mcp_path, get_claude_settings_path, get_grok_config_path,
    import_default_config_test_hook, update_settings, AppError, AppSettings, AppType, McpApps,
    McpServer, McpService, MultiAppConfig, ProviderService,
};

use crate::support::{
    create_test_state, create_test_state_with_config, ensure_test_home, reset_test_fs, test_mutex,
};

#[test]
fn deleting_other_app_mcp_preserves_matching_unmanaged_disabled_agy_entry() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = ensure_test_home().join(".gemini/config/mcp_config.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = r#"{"mcpServers":{"shared":{"command":"echo","args":["fixture"],"disabled":true,"timeout":12345,"description":"user-owned"}}}"#;
    fs::write(&path, original).unwrap();
    let server: McpServer = serde_json::from_value(json!({
        "id":"shared", "name":"Shared", "server":{"command":"echo","args":["fixture"]},
        "apps":{"claude":true}
    }))
    .unwrap();
    state.db.save_mcp_server(&server).unwrap();
    assert!(McpService::delete_server(&state, "shared").unwrap());
    assert!(!state
        .db
        .get_all_mcp_servers()
        .unwrap()
        .contains_key("shared"));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn deleting_enabled_agy_mcp_removes_its_native_entry() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let state = create_test_state().unwrap();
    let server: McpServer = serde_json::from_value(json!({
        "id":"managed", "name":"Managed", "server":{"command":"echo"}, "apps":{"agy":true}
    }))
    .unwrap();
    McpService::upsert_server(&state, server).unwrap();
    assert!(McpService::delete_server(&state, "managed").unwrap());
    let path = ensure_test_home().join(".gemini/config/mcp_config.json");
    let native: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert!(native["mcpServers"].get("managed").is_none());
}

#[test]
fn toggling_agy_on_codex_dynamic_auth_mcp_drops_unsupported_fields_only_from_the_native_entry() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let state = create_test_state().unwrap();
    let server: McpServer = serde_json::from_value(json!({
        "id": "codex-helper",
        "name": "Codex Helper",
        "server": {
            "url": "https://example.test/mcp",
            "http_headers_helper": "/usr/local/bin/python3 /path/to/helper.py",
            "enabled_tools": ["read"]
        },
        "apps": { "codex": true, "agy": false }
    }))
    .unwrap();
    state.db.save_mcp_server(&server).unwrap();

    McpService::toggle_app(&state, "codex-helper", AppType::Agy, true).unwrap();

    let stored = state.db.get_all_mcp_servers().unwrap();
    assert!(stored["codex-helper"].apps.agy);
    // 库里的共享规范不动，Codex 照常使用
    assert_eq!(stored["codex-helper"].server, server.server);
    let native: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(ensure_test_home().join(".gemini/config/mcp_config.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        native["mcpServers"]["codex-helper"],
        json!({
            "url": "https://example.test/mcp",
            "enabledTools": ["read"],
            "disabled": false
        })
    );
}

#[test]
fn mcode_import_ignores_native_metadata_and_continues_after_conflicts() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = ensure_test_home().join(".minimax/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    for id in ["a-conflict", "b-shared"] {
        let server: McpServer = serde_json::from_value(json!({
            "id":id, "name":id, "server":{"type":"http","url":"https://example.com/mcp"},
            "apps":{"claude":true}
        }))
        .unwrap();
        state.db.save_mcp_server(&server).unwrap();
    }
    let original = json!({"mcpServers":{
        "a-conflict":{"command":"different"},
        "b-shared":{"type":"streamable-http","url":"https://example.com/mcp","timeout":5000,"description":"native","tools":[{"name":"tool"}]},
        "c-new":{"command":"node"}
    }});
    fs::write(&path, original.to_string()).unwrap();
    let error = McpService::import_from_all_apps(&state)
        .unwrap_err()
        .to_string();
    assert!(error.contains("a-conflict"));
    assert!(!error.contains("b-shared"));
    let servers = state.db.get_all_mcp_servers().unwrap();
    assert!(!servers["a-conflict"].apps.mcode);
    assert!(servers["b-shared"].apps.mcode && servers["b-shared"].apps.claude);
    assert!(servers["c-new"].apps.mcode);
    McpService::sync_enabled_for_app(&state, &AppType::Mcode).unwrap();
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    for field in ["timeout", "description", "tools"] {
        assert_eq!(
            written["mcpServers"]["b-shared"][field],
            original["mcpServers"]["b-shared"][field]
        );
    }
    assert_eq!(
        written["mcpServers"]["a-conflict"],
        original["mcpServers"]["a-conflict"]
    );
}

#[test]
fn mcode_write_failures_keep_managed_mcp_state_for_all_write_entries() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = ensure_test_home().join(".minimax/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let server: McpServer = serde_json::from_value(json!({
        "id":"managed", "name":"Managed", "server":{"command":"node"}, "apps":{"mcode":true}
    }))
    .unwrap();
    state.db.save_mcp_server(&server).unwrap();
    fs::write(&path, "invalid json").unwrap();
    assert!(McpService::toggle_app(&state, &server.id, AppType::Mcode, false).is_err());
    let mut disabled = server.clone();
    disabled.apps.mcode = false;
    assert!(McpService::upsert_server(&state, disabled.clone()).is_err());
    let mut edited = server.clone();
    edited.server = json!({"command":"replacement"});
    assert!(McpService::upsert_server(&state, edited).is_err());
    assert!(McpService::delete_server(&state, &server.id).is_err());
    let current = &state.db.get_all_mcp_servers().unwrap()[&server.id];
    assert!(current.apps.mcode);
    assert_eq!(current.server, server.server);
    assert_eq!(fs::read_to_string(&path).unwrap(), "invalid json");
    state.db.save_mcp_server(&disabled).unwrap();
    assert!(McpService::toggle_app(&state, &server.id, AppType::Mcode, true).is_err());
    assert!(
        !state.db.get_all_mcp_servers().unwrap()[&server.id]
            .apps
            .mcode
    );
    fs::write(&path, "{}").unwrap();
    McpService::toggle_app(&state, &server.id, AppType::Mcode, true).unwrap();
    assert!(
        state.db.get_all_mcp_servers().unwrap()[&server.id]
            .apps
            .mcode
    );
    McpService::toggle_app(&state, &server.id, AppType::Mcode, false).unwrap();
    assert!(
        !state.db.get_all_mcp_servers().unwrap()[&server.id]
            .apps
            .mcode
    );
}

#[test]
fn mcode_automatic_sync_preserves_unmanaged_same_name_servers() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = ensure_test_home().join(".minimax/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let native = json!({"mcpServers":{"context7":{"command":"native-server","enabled":true}}});
    fs::write(&path, native.to_string()).unwrap();
    let server = McpServer {
        id: "context7".into(),
        name: "Context7".into(),
        server: json!({"command":"managed-server"}),
        apps: McpApps {
            claude: true,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    state.db.save_mcp_server(&server).unwrap();
    let error = McpService::import_from_all_apps(&state).unwrap_err();
    assert!(error.to_string().contains("context7"));
    assert!(
        !state.db.get_all_mcp_servers().unwrap()["context7"]
            .apps
            .mcode
    );
    McpService::sync_enabled_for_app(&state, &AppType::Mcode).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&path).unwrap()).unwrap(),
        native
    );
    McpService::toggle_app(&state, "context7", AppType::Mcode, true).unwrap();
    McpService::import_from_all_apps(&state).unwrap();
    McpService::toggle_app(&state, "context7", AppType::Mcode, false).unwrap();
    let disabled: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(disabled["mcpServers"].get("context7").is_none());
}

#[test]
fn pi_toggle_writes_its_mcp_json_and_keeps_pi_fields() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = ensure_test_home().join(".pi/agent/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        json!({"mcpServers":{"docs":{"command":"old","exposure":"direct","timeout":30}}})
            .to_string(),
    )
    .unwrap();
    let read = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
    };
    let server: McpServer = serde_json::from_value(json!({
        "id":"docs", "name":"Docs", "server":{"type":"stdio","command":"node","args":["s.js"]}, "apps":{}
    }))
    .unwrap();
    state.db.save_mcp_server(&server).unwrap();

    McpService::toggle_app(&state, "docs", AppType::Pi, true).unwrap();
    let docs = &read()["mcpServers"]["docs"];
    assert_eq!(docs["command"], "node");
    assert_eq!(docs["args"], json!(["s.js"]));
    assert_eq!(docs["exposure"], "direct");
    assert_eq!(docs["timeout"], 30);
    assert!(state.db.get_all_mcp_servers().unwrap()["docs"].apps.pi);

    // 取消勾选只在 Pi 里禁用，保留条目和 Pi 自己的设置
    McpService::toggle_app(&state, "docs", AppType::Pi, false).unwrap();
    let disabled = &read()["mcpServers"]["docs"];
    assert_eq!(disabled["enabled"], false);
    assert_eq!(disabled["exposure"], "direct");
    assert!(!state.db.get_all_mcp_servers().unwrap()["docs"].apps.pi);

    // 在 CC Switch 里删除服务器才删掉条目
    McpService::delete_server(&state, "docs").unwrap();
    assert!(read()["mcpServers"].get("docs").is_none());

    // Pi 不支持 SSE：拒绝写入，数据库也不勾选
    let sse: McpServer = serde_json::from_value(json!({
        "id":"remote", "name":"Remote", "server":{"type":"sse","url":"https://example.com/sse"}, "apps":{}
    }))
    .unwrap();
    state.db.save_mcp_server(&sse).unwrap();
    assert!(McpService::toggle_app(&state, "remote", AppType::Pi, true).is_err());
    assert!(!state.db.get_all_mcp_servers().unwrap()["remote"].apps.pi);
    assert!(read()["mcpServers"].get("remote").is_none());
}

/// 审查 #7862：导入 → 取消勾选 → 重新勾选（含批量禁用后撤销：前端逐个 toggle）
/// 不能丢掉 timeout、toolExposure、oauth 等 Pi 自己的设置
#[test]
fn pi_disable_then_enable_round_trip_keeps_pi_settings() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = ensure_test_home().join(".pi/agent/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let pi_settings = json!({
        "timeout": 30000,
        "exposure": "direct",
        "toolExposure": {"delete_*": "hidden"},
        "oauth": {"clientName": "custom-client"}
    });
    let mut servers = serde_json::Map::new();
    for id in ["a", "b"] {
        let mut entry = pi_settings.clone();
        entry["command"] = json!("node");
        entry["args"] = json!([format!("{id}.js")]);
        servers.insert(id.into(), entry);
    }
    fs::write(&path, json!({"mcpServers": servers}).to_string()).unwrap();
    McpService::import_from_all_apps(&state).unwrap();
    let read = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
    };

    for id in ["a", "b"] {
        McpService::toggle_app(&state, id, AppType::Pi, false).unwrap();
    }
    for id in ["a", "b"] {
        McpService::toggle_app(&state, id, AppType::Pi, true).unwrap();
    }
    let written = read();
    for id in ["a", "b"] {
        let entry = &written["mcpServers"][id];
        assert_eq!(entry["enabled"], true, "{id}");
        assert_eq!(entry["args"], json!([format!("{id}.js")]), "{id}");
        for field in ["timeout", "exposure", "toolExposure", "oauth"] {
            assert_eq!(entry[field], pi_settings[field], "{id}.{field}");
        }
    }

    // 条目在 Pi 里被删掉后再勾选：从导入时保存的 Pi 字段重建
    fs::write(&path, json!({"mcpServers": {}}).to_string()).unwrap();
    McpService::toggle_app(&state, "a", AppType::Pi, false).unwrap();
    McpService::toggle_app(&state, "a", AppType::Pi, true).unwrap();
    let rebuilt = &read()["mcpServers"]["a"];
    for field in ["timeout", "exposure", "toolExposure", "oauth"] {
        assert_eq!(rebuilt[field], pi_settings[field], "a.{field}");
    }
}

#[test]
fn pi_import_keeps_disabled_entries_unchecked() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = ensure_test_home().join(".pi/agent/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        json!({"mcpServers":{
            "on":{"url":"https://example.com/mcp"},
            "off":{"command":"node","enabled":false,"exposure":"deferred"}
        }})
        .to_string(),
    )
    .unwrap();
    McpService::import_from_all_apps(&state).unwrap();
    let servers = state.db.get_all_mcp_servers().unwrap();
    assert!(servers["on"].apps.pi);
    assert_eq!(servers["on"].server["type"], "http");
    assert!(!servers["off"].apps.pi);
    assert_eq!(servers["off"].server["exposure"], "deferred");
}

/// 导入按 Pi 的规则校验：SSE、非法名、只差 - 和 _ 的条目不导入，免得之后每次同步报错
#[test]
fn pi_import_skips_entries_pi_rejects() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    // 数据库里已勾选 Pi 的 api_server（比如 Pi 没装时勾上的）：文件里的 api-server 不能再导入勾上
    let ticked: McpServer = serde_json::from_value(json!({
        "id":"api_server", "name":"api_server", "server":{"type":"stdio","command":"x"},
        "apps":{"pi":true}
    }))
    .unwrap();
    state.db.save_mcp_server(&ticked).unwrap();
    let path = ensure_test_home().join(".pi/agent/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        json!({"mcpServers":{
            "ok":{"command":"node"},
            "remote":{"type":"sse","url":"https://example.com/sse"},
            "bad name":{"command":"node"},
            "dev-tools":{"command":"a"},
            "dev_tools":{"command":"b"},
            "api-server":{"command":"y"}
        }})
        .to_string(),
    )
    .unwrap();
    assert!(McpService::import_from_all_apps(&state).is_err());
    let servers = state.db.get_all_mcp_servers().unwrap();
    assert!(servers["ok"].apps.pi);
    for id in ["remote", "bad name", "dev-tools", "dev_tools", "api-server"] {
        assert!(!servers.contains_key(id), "{id}");
    }
}

/// Pi 没装（没有 Pi 配置目录）时勾选只入库，不新建 mcp.json；Pi 不接受的仍然拒绝
#[test]
fn pi_toggle_without_pi_dir_skips_the_file() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let dir = ensure_test_home().join(".pi/agent");
    let _ = fs::remove_dir_all(&dir);
    for (id, spec) in [
        ("docs", json!({"type":"stdio","command":"node"})),
        (
            "remote",
            json!({"type":"sse","url":"https://example.com/sse"}),
        ),
        ("dev-tools", json!({"type":"stdio","command":"a"})),
        ("dev_tools", json!({"type":"stdio","command":"b"})),
    ] {
        let server: McpServer = serde_json::from_value(json!({
            "id": id, "name": id, "server": spec, "apps": {}
        }))
        .unwrap();
        state.db.save_mcp_server(&server).unwrap();
    }

    McpService::toggle_app(&state, "docs", AppType::Pi, true).unwrap();
    assert!(state.db.get_all_mcp_servers().unwrap()["docs"].apps.pi);
    McpService::sync_enabled_for_app(&state, &AppType::Pi).unwrap();
    McpService::toggle_app(&state, "docs", AppType::Pi, false).unwrap();
    McpService::delete_server(&state, "docs").unwrap();
    assert!(McpService::toggle_app(&state, "remote", AppType::Pi, true).is_err());
    assert!(!state.db.get_all_mcp_servers().unwrap()["remote"].apps.pi);

    // 没有文件可对照时，只差 - 和 _ 的名字对照数据库里已勾选 Pi 的服务器拒绝
    McpService::toggle_app(&state, "dev-tools", AppType::Pi, true).unwrap();
    assert!(McpService::toggle_app(&state, "dev_tools", AppType::Pi, true).is_err());
    let mut edited = state.db.get_all_mcp_servers().unwrap()["dev_tools"].clone();
    edited.apps.pi = true;
    assert!(McpService::upsert_server(&state, edited).is_err());
    assert!(!state.db.get_all_mcp_servers().unwrap()["dev_tools"].apps.pi);
    assert!(!dir.exists());
}

/// 审查 #7888：Pi 没装时两个请求并发勾选 dev-tools 和 dev_tools，最多只能成功一个。
/// 重名检查要和提交在同一把写锁里读数据库，锁外读的快照会让两个都通过
#[test]
fn pi_concurrent_toggles_of_colliding_names_enable_at_most_one() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    for round in 0..20 {
        for (id, enable) in [("dev-tools", "toggle"), ("dev_tools", "upsert")] {
            let server: McpServer = serde_json::from_value(json!({
                "id": id, "name": id, "server": {"type":"stdio","command": enable}, "apps": {}
            }))
            .unwrap();
            state.db.save_mcp_server(&server).unwrap();
        }
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                barrier.wait();
                let _ = McpService::toggle_app(&state, "dev-tools", AppType::Pi, true);
            });
            scope.spawn(|| {
                let mut server = state.db.get_all_mcp_servers().unwrap()["dev_tools"].clone();
                server.apps.pi = true;
                barrier.wait();
                let _ = McpService::upsert_server(&state, server);
            });
        });
        let servers = state.db.get_all_mcp_servers().unwrap();
        let enabled = ["dev-tools", "dev_tools"]
            .iter()
            .filter(|id| servers[**id].apps.pi)
            .count();
        assert_eq!(enabled, 1, "round {round}");
    }
    assert!(!ensure_test_home().join(".pi").exists());
}

#[test]
fn import_default_config_claude_persists_provider() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let settings_path = get_claude_settings_path();
    if let Some(parent) = settings_path.parent() {
        fs::create_dir_all(parent).expect("create claude settings dir");
    }
    let settings = json!({
        "env": {
            "ANTHROPIC_AUTH_TOKEN": "test-key",
            "ANTHROPIC_BASE_URL": "https://api.test"
        }
    });
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&settings).expect("serialize settings"),
    )
    .expect("seed claude settings.json");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::Claude);
    let state = create_test_state_with_config(&config).expect("create test state");

    import_default_config_test_hook(&state, AppType::Claude)
        .expect("import default config succeeds");

    // 验证内存状态
    let providers = state
        .db
        .get_all_providers(&AppType::Claude)
        .expect("get all providers");
    let current_id = state
        .db
        .get_current_provider(&AppType::Claude)
        .expect("get current provider");
    assert_eq!(current_id.as_deref(), Some("default"));
    let default_provider = providers.get("default").expect("default provider");
    assert_eq!(
        default_provider.settings_config, settings,
        "default provider should capture live settings"
    );

    // 验证数据已持久化到数据库（v3.7.0+ 使用 SQLite 而非 config.json）
    let db_path = home.join(".cc-switch").join("cc-switch.db");
    assert!(
        db_path.exists(),
        "importing default config should persist to cc-switch.db"
    );
}

#[test]
fn import_default_config_grokbuild_seeds_official_alongside_default() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let config_path = get_grok_config_path();
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("create grok config dir");
    }
    fs::write(
        &config_path,
        r#"[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "grok-4.5"
base_url = "https://example.com/v1"
name = "Example"
api_key = "secret"
api_backend = "responses"
context_window = 500000
"#,
    )
    .expect("seed grok config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::GrokBuild);
    let state = create_test_state_with_config(&config).expect("create test state");

    import_default_config_test_hook(&state, AppType::GrokBuild)
        .expect("import default config succeeds");

    let providers = state
        .db
        .get_all_providers(&AppType::GrokBuild)
        .expect("get all providers");
    assert!(
        providers.get("default").is_some(),
        "live imported as default"
    );

    // 初次导入已有配置时应同时补出官方入口（其它应用靠首启动主播种，
    // grokbuild 种子晚于该 flag，挂在导入动作上）
    let official = providers
        .get("grokbuild-official")
        .expect("official seed ensured alongside import");
    assert_eq!(official.category.as_deref(), Some("official"));

    // 激活的仍是导入的原配置，官方入口只是备选
    let current_id = state
        .db
        .get_current_provider(&AppType::GrokBuild)
        .expect("get current provider");
    assert_eq!(current_id.as_deref(), Some("default"));
}

#[test]
fn import_default_config_grokbuild_official_live_imports_official_as_current() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    // 官方登录态的 live：无自定义模型表（允许 MCP 等其它内容）。
    // 导入的正确结果 = Grok Official 成为当前供应商，而非报错。
    let config_path = get_grok_config_path();
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("create grok config dir");
    }
    fs::write(&config_path, "[mcp_servers.echo]\ncommand = \"echo\"\n")
        .expect("seed official-mode grok config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::GrokBuild);
    let state = create_test_state_with_config(&config).expect("create test state");

    let imported = import_default_config_test_hook(&state, AppType::GrokBuild)
        .expect("official-mode live imports as the official provider");
    assert!(imported, "official-mode import should report success");

    let providers = state
        .db
        .get_all_providers(&AppType::GrokBuild)
        .expect("get all providers");
    let official = providers
        .get("grokbuild-official")
        .expect("official entry ensured by import");
    assert_eq!(official.category.as_deref(), Some("official"));
    assert!(
        providers.get("default").is_none(),
        "official-mode live must not be imported as a custom default"
    );

    let current_id = state
        .db
        .get_current_provider(&AppType::GrokBuild)
        .expect("get current provider");
    assert_eq!(
        current_id.as_deref(),
        Some("grokbuild-official"),
        "official entry should become current to mirror the live state"
    );
}

#[test]
fn startup_import_grokbuild_official_live_does_not_resurrect_official() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    // 启动自动导入走 service 层（lib.rs 启动循环直接调用它）：官方态 live
    // 必须报错且不产出任何条目——全项目惯例是启动自动导入只产出 default、
    // 从不产出官方条目，否则删掉的官方条目每次重启都会复活。
    // 官方态的成功导入只挂在手动导入的命令层。
    let config_path = get_grok_config_path();
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("create grok config dir");
    }
    fs::write(&config_path, "").expect("seed empty official-mode grok config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::GrokBuild);
    let state = create_test_state_with_config(&config).expect("create test state");

    ProviderService::import_default_config(&state, AppType::GrokBuild)
        .expect_err("startup auto-import must not import official-mode live");

    let providers = state
        .db
        .get_all_providers(&AppType::GrokBuild)
        .expect("get all providers");
    assert!(
        providers.is_empty(),
        "startup auto-import must not create any provider from official-mode live"
    );
}

#[test]
fn import_default_config_grokbuild_broken_custom_live_still_errors() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    // 有自定义痕迹但残缺（[models] 存在、缺 [model.*]）：必须报真实错误，
    // 不能被误判成官方态静默吞掉；官方入口仍由命令层前置 ensure 补出。
    let config_path = get_grok_config_path();
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("create grok config dir");
    }
    fs::write(&config_path, "[models]\ndefault = \"grok-4.5\"\n")
        .expect("seed broken custom grok config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::GrokBuild);
    let state = create_test_state_with_config(&config).expect("create test state");

    import_default_config_test_hook(&state, AppType::GrokBuild)
        .expect_err("broken custom config should surface a validation error");

    let providers = state
        .db
        .get_all_providers(&AppType::GrokBuild)
        .expect("get all providers");
    assert!(
        providers.get("grokbuild-official").is_some(),
        "official entry still appears via the pre-import ensure"
    );
    assert!(providers.get("default").is_none(), "nothing was imported");
    let current_id = state
        .db
        .get_current_provider(&AppType::GrokBuild)
        .expect("get current provider");
    assert_ne!(
        current_id.as_deref(),
        Some("grokbuild-official"),
        "failed import must not silently activate the official entry"
    );
}

#[test]
fn import_default_config_without_live_file_returns_error() {
    use crate::support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let state = create_test_state().expect("create test state");

    let err = import_default_config_test_hook(&state, AppType::Claude)
        .expect_err("missing live file should error");
    match err {
        AppError::Localized { zh, .. } => assert!(
            zh.contains("Claude Code 配置文件不存在"),
            "unexpected error message: {zh}"
        ),
        AppError::Message(msg) => assert!(
            msg.contains("Claude Code 配置文件不存在"),
            "unexpected error message: {msg}"
        ),
        other => panic!("unexpected error variant: {other:?}"),
    }

    // 使用数据库架构，不再检查 config.json
    // 失败的导入不应该向数据库写入任何供应商
    let providers = state
        .db
        .get_all_providers(&AppType::Claude)
        .expect("get all providers");
    assert!(
        providers.is_empty(),
        "failed import should not create any providers in database"
    );
}

#[test]
fn import_mcp_from_claude_creates_config_and_enables_servers() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let mcp_path = get_claude_mcp_path();
    let claude_json = json!({
        "mcpServers": {
            "echo": {
                "type": "stdio",
                "command": "echo"
            }
        }
    });
    fs::write(
        &mcp_path,
        serde_json::to_string_pretty(&claude_json).expect("serialize claude mcp"),
    )
    .expect("seed ~/.claude.json");

    let config = MultiAppConfig::default();
    let state = create_test_state_with_config(&config).expect("create test state");

    let changed = McpService::import_from_app(&state, &AppType::Claude)
        .expect("import mcp from claude succeeds");
    assert!(
        changed > 0,
        "import should report inserted or normalized entries"
    );

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers
        .get("echo")
        .expect("server imported into unified structure");
    assert!(
        entry.apps.claude,
        "imported server should have Claude app enabled"
    );

    // 验证数据已持久化到数据库
    let db_path = home.join(".cc-switch").join("cc-switch.db");
    assert!(
        db_path.exists(),
        "state.save should persist to cc-switch.db when changes detected"
    );
}

#[test]
fn import_mcp_from_codex_does_not_rewrite_codex_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    let config_path = codex_dir.join("config.toml");
    let original = r#"# keep user formatting intact
model = "gpt-5"

[mcp.servers.legacy]
type = "stdio"
command = "echo"

[mcp_servers.echo]
type = "stdio"
command = "echo"
"#;
    fs::write(&config_path, original).expect("seed codex config");

    let state = create_test_state().expect("create test state");
    let changed = McpService::import_from_app(&state, &AppType::Codex).expect("import from codex");
    assert!(changed > 0, "should import servers from Codex config");

    let after = fs::read_to_string(&config_path).expect("read codex config");
    assert_eq!(
        after, original,
        "importing from Codex should not rewrite ~/.codex/config.toml"
    );
}

#[test]
fn import_mcp_from_codex_infers_http_from_url_without_type() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    // Codex 的 [mcp_servers.*] 没有 `type`：HTTP server 只带 `url`。
    fs::write(
        codex_dir.join("config.toml"),
        "[mcp_servers.remote]\nurl = \"https://mcp.example.com/mcp\"\n\n\
         [mcp_servers.remote.http_headers]\nAuthorization = \"Bearer x\"\n",
    )
    .expect("seed codex config");

    let state = create_test_state().expect("create test state");
    let changed = McpService::import_from_app(&state, &AppType::Codex).expect("import from codex");
    assert!(changed > 0, "should import the url-only server");

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers.get("remote").expect("url-only server imported");
    assert_eq!(
        entry.server.get("type").and_then(|v| v.as_str()),
        Some("http"),
        "url-only Codex server must import as http, not stdio"
    );
    assert_eq!(
        entry.server.get("url").and_then(|v| v.as_str()),
        Some("https://mcp.example.com/mcp"),
        "url must be preserved"
    );
    assert_eq!(
        entry
            .server
            .get("headers")
            .and_then(|v| v.get("Authorization"))
            .and_then(|v| v.as_str()),
        Some("Bearer x"),
        "http_headers must map to headers"
    );
}

#[test]
fn import_mcp_from_claude_does_not_sync_existing_codex_enabled_server() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    let codex_config_path = codex_dir.join("config.toml");
    let codex_original = r#"[mcp.servers.keep_me]
type = "stdio"
command = "echo"
"#;
    fs::write(&codex_config_path, codex_original).expect("seed codex config");

    let claude_json = json!({
        "mcpServers": {
            "shared": {
                "type": "stdio",
                "command": "echo"
            }
        }
    });
    fs::write(
        get_claude_mcp_path(),
        serde_json::to_string_pretty(&claude_json).expect("serialize claude mcp"),
    )
    .expect("seed claude mcp");

    let state = create_test_state().expect("create test state");
    state
        .db
        .save_mcp_server(&McpServer {
            id: "shared".to_string(),
            name: "shared".to_string(),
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
        })
        .expect("seed existing mcp server");

    let changed =
        McpService::import_from_app(&state, &AppType::Claude).expect("import from claude");
    assert_eq!(changed, 0, "existing server should not count as new");

    let after = fs::read_to_string(&codex_config_path).expect("read codex config");
    assert_eq!(
        after, codex_original,
        "importing from Claude should not sync an existing Codex-enabled server"
    );

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let shared = servers.get("shared").expect("shared server exists");
    assert!(
        shared.apps.claude,
        "import should enable Claude in database"
    );
    assert!(shared.apps.codex, "existing Codex flag should be preserved");
}

#[test]
fn import_mcp_from_claude_invalid_json_preserves_state() {
    use crate::support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let mcp_path = get_claude_mcp_path();
    fs::write(&mcp_path, "{\"mcpServers\":") // 不完整 JSON
        .expect("seed invalid ~/.claude.json");

    let state = create_test_state().expect("create test state");

    let err = McpService::import_from_app(&state, &AppType::Claude)
        .expect_err("invalid json should bubble up error");
    match err {
        AppError::McpValidation(msg) => assert!(
            msg.contains("解析 ~/.claude.json 失败"),
            "unexpected error message: {msg}"
        ),
        other => panic!("unexpected error variant: {other:?}"),
    }

    // 使用数据库架构，检查 MCP 服务器未被写入
    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    assert!(
        servers.is_empty(),
        "failed import should not persist any MCP servers to database"
    );
}

/// "从应用导入"是 best-effort：单个应用的坏配置文件不阻断其余应用的
/// 导入，但失败必须聚合上报——历史实现逐应用 `unwrap_or(0)` 吞错，
/// 坏 config.toml 只会表现为"导入成功 0 个"，用户无从得知出了什么问题。
#[test]
fn import_from_all_apps_reports_broken_app_but_imports_the_rest() {
    use crate::support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 好的 ~/.claude.json：应正常导入
    let claude_json = json!({
        "mcpServers": {
            "alpha": { "type": "stdio", "command": "echo" }
        }
    });
    fs::write(
        get_claude_mcp_path(),
        serde_json::to_string_pretty(&claude_json).expect("serialize claude mcp"),
    )
    .expect("seed ~/.claude.json");

    // 坏的 ~/.codex/config.toml：解析必然失败
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    fs::write(codex_dir.join("config.toml"), "not = = valid toml")
        .expect("seed broken codex config");

    let state = create_test_state().expect("create test state");

    let err = McpService::import_from_all_apps(&state)
        .expect_err("broken codex config must surface, not be swallowed as zero imports");
    let message = err.to_string();
    assert!(
        message.contains("codex"),
        "aggregated error should name the failing app, got: {message}"
    );

    // Codex 的失败不阻断 Claude：alpha 应已入库并启用 Claude
    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers
        .get("alpha")
        .expect("claude server imported despite codex failure");
    assert!(
        entry.apps.claude,
        "imported server should have Claude app enabled"
    );
}

#[test]
fn set_mcp_enabled_for_codex_writes_live_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 创建 Codex 配置目录和文件
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    fs::write(
        codex_dir.join("auth.json"),
        r#"{"OPENAI_API_KEY":"test-key"}"#,
    )
    .expect("create auth.json");
    fs::write(codex_dir.join("config.toml"), "").expect("create empty config.toml");

    let mut config = MultiAppConfig::default();
    config.ensure_app(&AppType::Codex);

    // v3.7.0: 使用统一结构
    config.mcp.servers = Some(HashMap::new());
    config.mcp.servers.as_mut().unwrap().insert(
        "codex-server".into(),
        McpServer {
            id: "codex-server".to_string(),
            name: "Codex Server".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: false,
                codex: false, // 初始未启用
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

    // v3.7.0: 使用 toggle_app 替代 set_enabled
    McpService::toggle_app(&state, "codex-server", AppType::Codex, true)
        .expect("toggle_app should succeed");

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers.get("codex-server").expect("codex server exists");
    assert!(
        entry.apps.codex,
        "server should have Codex app enabled after toggle"
    );

    let toml_path = cc_switch_lib::get_codex_config_path();
    assert!(
        toml_path.exists(),
        "enabling server should trigger sync to ~/.codex/config.toml"
    );
    let toml_text = fs::read_to_string(&toml_path).expect("read codex config");
    assert!(
        toml_text.contains("codex-server"),
        "codex config should include the enabled server definition"
    );
}

#[test]
fn enabling_codex_mcp_skips_when_codex_dir_missing() {
    use crate::support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 确认 Codex 配置目录不存在（模拟“未安装/未运行过 Codex CLI”）
    assert!(
        !home.join(".codex").exists(),
        "~/.codex should not exist in fresh test environment"
    );

    let state = create_test_state().expect("create test state");

    // 先插入一个未启用 Codex 的 MCP 服务器（避免 upsert 触发同步）
    McpService::upsert_server(
        &state,
        McpServer {
            id: "codex-server".to_string(),
            name: "Codex Server".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: false,
                codex: false,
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
    )
    .expect("insert server without syncing");

    // 启用 Codex：目录缺失时应跳过写入（不创建 ~/.codex/config.toml）
    McpService::toggle_app(&state, "codex-server", AppType::Codex, true)
        .expect("toggle codex should succeed even when ~/.codex is missing");

    assert!(
        !home.join(".codex").exists(),
        "~/.codex should still not exist after skipped sync"
    );
}

#[test]
fn upsert_mcp_server_disabling_app_removes_from_claude_live_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 模拟 Claude 已安装/已初始化：存在 ~/.claude 目录
    fs::create_dir_all(home.join(".claude")).expect("create ~/.claude dir");

    // 先创建一个启用 Claude 的 MCP 服务器
    let state = create_test_state().expect("create test state");
    McpService::upsert_server(
        &state,
        McpServer {
            id: "echo".to_string(),
            name: "echo".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: true,
                codex: false,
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
    )
    .expect("upsert should sync to Claude live config");

    // 确认已写入 ~/.claude.json
    let mcp_path = get_claude_mcp_path();
    let text = fs::read_to_string(&mcp_path).expect("read ~/.claude.json");
    let v: serde_json::Value = serde_json::from_str(&text).expect("parse ~/.claude.json");
    assert!(
        v.pointer("/mcpServers/echo").is_some(),
        "echo should exist in Claude live config after enabling"
    );

    // 再次 upsert：取消勾选 Claude（apps.claude=false），应从 Claude live 配置中移除
    McpService::upsert_server(
        &state,
        McpServer {
            id: "echo".to_string(),
            name: "echo".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: false,
                codex: false,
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
    )
    .expect("upsert disabling app should remove from Claude live config");

    let text = fs::read_to_string(&mcp_path).expect("read ~/.claude.json after disable");
    let v: serde_json::Value = serde_json::from_str(&text).expect("parse ~/.claude.json");
    assert!(
        v.pointer("/mcpServers/echo").is_none(),
        "echo should be removed from Claude live config after disabling"
    );
}

#[test]
fn projecting_an_app_continues_past_a_server_that_cannot_be_written() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    fs::create_dir_all(home.join(".claude")).expect("create ~/.claude dir");
    let mcp_path = get_claude_mcp_path();
    fs::write(
        &mcp_path,
        json!({"mcpServers": {"c-off": {"type": "stdio", "command": "old"}}}).to_string(),
    )
    .expect("seed ~/.claude.json");

    let state = create_test_state().expect("create test state");
    // 直接入库，绕过面板校验：规范不是对象的行可能来自云同步或旧数据。
    for (id, server, claude) in [
        ("a-broken", json!("not an object"), true),
        ("b-good", json!({"type": "stdio", "command": "echo"}), true),
        ("c-off", json!({"type": "stdio", "command": "old"}), false),
    ] {
        let server: McpServer = serde_json::from_value(json!({
            "id": id, "name": id, "server": server, "apps": {"claude": claude}
        }))
        .expect("build server");
        state.db.save_mcp_server(&server).expect("save server");
    }

    let err = McpService::sync_enabled_for_app(&state, &AppType::Claude)
        .expect_err("the broken server must still be reported");
    assert!(
        err.to_string().contains("a-broken"),
        "error should name the failed server: {err}"
    );

    let text = fs::read_to_string(&mcp_path).expect("read ~/.claude.json");
    let v: serde_json::Value = serde_json::from_str(&text).expect("parse ~/.claude.json");
    assert!(
        v.pointer("/mcpServers/b-good").is_some(),
        "servers after the failed one must still be written"
    );
    assert!(
        v.pointer("/mcpServers/c-off").is_none(),
        "disabled servers after the failed one must still be removed"
    );
    assert!(v.pointer("/mcpServers/a-broken").is_none());
}

#[test]
fn import_mcp_from_multiple_apps_merges_enabled_flags() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 1) Claude: ~/.claude.json
    let mcp_path = get_claude_mcp_path();
    let claude_json = json!({
        "mcpServers": {
            "shared": {
                "type": "stdio",
                "command": "echo"
            }
        }
    });
    fs::write(
        &mcp_path,
        serde_json::to_string_pretty(&claude_json).expect("serialize claude mcp"),
    )
    .expect("seed ~/.claude.json");

    // 2) Codex: ~/.codex/config.toml
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    fs::write(
        codex_dir.join("config.toml"),
        r#"[mcp_servers.shared]
type = "stdio"
command = "echo"
"#,
    )
    .expect("seed ~/.codex/config.toml");

    let state = create_test_state().expect("create test state");

    McpService::import_from_app(&state, &AppType::Claude).expect("import from claude");
    McpService::import_from_app(&state, &AppType::Codex).expect("import from codex");

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers.get("shared").expect("shared server exists");
    assert!(entry.apps.claude, "shared should enable Claude");
    assert!(entry.apps.codex, "shared should enable Codex");
}

#[test]
fn import_mcp_from_gemini_sse_url_only_is_valid() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // Gemini MCP 位于 ~/.gemini/settings.json
    let gemini_dir = home.join(".gemini");
    fs::create_dir_all(&gemini_dir).expect("create gemini dir");
    let settings_path = gemini_dir.join("settings.json");

    // Gemini SSE：只包含 url（Gemini 不使用 type 字段）
    let gemini_settings = json!({
        "mcpServers": {
            "sse-server": {
                "url": "https://example.com/sse"
            }
        }
    });
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&gemini_settings).expect("serialize gemini settings"),
    )
    .expect("seed ~/.gemini/settings.json");

    let state = create_test_state().expect("create test state");
    let changed =
        McpService::import_from_app(&state, &AppType::Gemini).expect("import from gemini");
    assert!(changed > 0, "should import at least 1 server");

    let servers = state.db.get_all_mcp_servers().expect("get all mcp servers");
    let entry = servers.get("sse-server").expect("sse-server exists");
    assert!(entry.apps.gemini, "imported server should enable Gemini");
    assert_eq!(
        entry.server.get("type").and_then(|v| v.as_str()),
        Some("sse"),
        "Gemini url-only server should be normalized to type=sse in unified structure"
    );
}

#[test]
fn enabling_gemini_mcp_skips_when_gemini_dir_missing() {
    use crate::support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 确认 Gemini 配置目录不存在（模拟“未安装/未运行过 Gemini CLI”）
    assert!(
        !home.join(".gemini").exists(),
        "~/.gemini should not exist in fresh test environment"
    );

    let state = create_test_state().expect("create test state");

    // 先插入一个未启用 Gemini 的 MCP 服务器（避免 upsert 触发同步）
    McpService::upsert_server(
        &state,
        McpServer {
            id: "gemini-server".to_string(),
            name: "Gemini Server".to_string(),
            server: json!({
                "type": "sse",
                "url": "https://example.com/sse"
            }),
            apps: McpApps {
                agy: false,
                claude: false,
                codex: false,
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
    )
    .expect("insert server without syncing");

    // 启用 Gemini：目录缺失时应跳过写入（不创建 ~/.gemini/settings.json）
    McpService::toggle_app(&state, "gemini-server", AppType::Gemini, true)
        .expect("toggle gemini should succeed even when ~/.gemini is missing");

    assert!(
        !home.join(".gemini").exists(),
        "~/.gemini should still not exist after skipped sync"
    );
}

#[test]
fn enabling_claude_mcp_skips_when_claude_config_absent() {
    use crate::support::create_test_state;

    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    // 确认 Claude 相关目录/文件都不存在（模拟“未安装/未运行过 Claude”）
    assert!(
        !home.join(".claude").exists(),
        "~/.claude should not exist in fresh test environment"
    );
    assert!(
        !home.join(".claude.json").exists(),
        "~/.claude.json should not exist in fresh test environment"
    );

    let state = create_test_state().expect("create test state");

    // 先插入一个未启用 Claude 的 MCP 服务器（避免 upsert 触发同步）
    McpService::upsert_server(
        &state,
        McpServer {
            id: "claude-server".to_string(),
            name: "Claude Server".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: false,
                codex: false,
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
    )
    .expect("insert server without syncing");

    // 启用 Claude：配置缺失时应跳过写入（不创建 ~/.claude.json）
    McpService::toggle_app(&state, "claude-server", AppType::Claude, true)
        .expect("toggle claude should succeed even when ~/.claude is missing");

    assert!(
        !home.join(".claude.json").exists(),
        "~/.claude.json should still not exist after skipped sync"
    );
}

#[test]
fn explicit_default_claude_dir_keeps_default_split_mcp_path() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let claude_dir = home.join(".claude");
    fs::create_dir_all(&claude_dir).expect("create explicit default claude dir");

    update_settings(AppSettings {
        claude_config_dir: Some(claude_dir.to_string_lossy().to_string()),
        ..AppSettings::default()
    })
    .expect("set explicit default claude config dir");

    assert_eq!(
        get_claude_mcp_path(),
        home.join(".claude.json"),
        "explicit default Claude dir should keep Claude Code's split MCP path"
    );

    let state = create_test_state().expect("create test state");
    McpService::upsert_server(
        &state,
        McpServer {
            id: "claude-default".to_string(),
            name: "Claude Default".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: true,
                codex: false,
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
    )
    .expect("sync default Claude MCP");

    assert!(
        home.join(".claude.json").exists(),
        "default split MCP file should be written at home/.claude.json"
    );
    assert!(
        !claude_dir.join(".claude.json").exists(),
        "explicit default dir should not use nested .claude/.claude.json"
    );
}

#[test]
fn custom_claude_dir_writes_mcp_inside_config_dir() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let custom_dir = home.join("profiles").join(".claude");
    fs::create_dir_all(&custom_dir).expect("create custom claude dir");

    update_settings(AppSettings {
        claude_config_dir: Some(custom_dir.to_string_lossy().to_string()),
        ..AppSettings::default()
    })
    .expect("set custom claude config dir");

    let expected_mcp_path = custom_dir.join(".claude.json");
    assert_eq!(
        get_claude_mcp_path(),
        expected_mcp_path,
        "custom Claude dir should keep MCP state inside the config dir"
    );

    let state = create_test_state().expect("create test state");
    McpService::upsert_server(
        &state,
        McpServer {
            id: "claude-custom".to_string(),
            name: "Claude Custom".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: true,
                codex: false,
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
    )
    .expect("sync custom Claude MCP");

    assert!(
        expected_mcp_path.exists(),
        "custom Claude MCP file should be written inside custom dir"
    );
    assert!(
        !home.join("profiles").join(".claude.json").exists(),
        "custom Claude dir should not write sibling .claude.json"
    );
}

#[test]
fn custom_claude_dir_sync_does_not_copy_default_profile() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let home_mcp_path = home.join(".claude.json");
    let default_profile = json!({
        "hasCompletedOnboarding": true,
        "projects": {
            "/home-project": {
                "hasTrustDialogAccepted": true
            }
        },
        "mcpServers": {
            "home-only": {
                "type": "stdio",
                "command": "home-command"
            }
        },
        "profileSentinel": "home-profile"
    });
    let default_profile_text =
        serde_json::to_string_pretty(&default_profile).expect("serialize default profile");
    fs::write(&home_mcp_path, &default_profile_text).expect("seed default Claude profile");

    let custom_dir = home.join("profiles").join("work").join(".claude");
    fs::create_dir_all(&custom_dir).expect("create custom claude dir");
    update_settings(AppSettings {
        claude_config_dir: Some(custom_dir.to_string_lossy().to_string()),
        ..AppSettings::default()
    })
    .expect("set custom claude config dir");

    let expected_mcp_path = custom_dir.join(".claude.json");
    assert_eq!(
        get_claude_mcp_path(),
        expected_mcp_path,
        "custom Claude dir should use nested .claude.json"
    );
    assert!(
        !expected_mcp_path.exists(),
        "custom profile should start without a live MCP file"
    );

    let state = create_test_state().expect("create test state");
    McpService::upsert_server(
        &state,
        McpServer {
            id: "custom-only".to_string(),
            name: "Custom Only".to_string(),
            server: json!({
                "type": "stdio",
                "command": "custom-command"
            }),
            apps: McpApps {
                agy: false,
                claude: true,
                codex: false,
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
    )
    .expect("sync custom Claude MCP");

    let text = fs::read_to_string(&expected_mcp_path).expect("read custom Claude MCP");
    let value: serde_json::Value = serde_json::from_str(&text).expect("parse custom Claude MCP");
    let servers = value
        .get("mcpServers")
        .and_then(|v| v.as_object())
        .expect("custom profile should contain mcpServers");
    assert!(
        servers.contains_key("custom-only"),
        "custom profile should contain DB-managed Claude server"
    );
    assert!(
        !servers.contains_key("home-only"),
        "custom profile should not inherit default profile MCP servers"
    );
    assert!(
        value.get("hasCompletedOnboarding").is_none(),
        "custom profile should not inherit onboarding state"
    );
    assert!(
        value.get("projects").is_none(),
        "custom profile should not inherit project trust state"
    );
    assert!(
        value.get("profileSentinel").is_none(),
        "custom profile should not inherit unrelated default profile fields"
    );
    assert_eq!(
        fs::read_to_string(&home_mcp_path).expect("reread default Claude profile"),
        default_profile_text,
        "default Claude profile should remain unchanged"
    );
}

#[test]
fn sync_all_enabled_removes_known_disabled_but_preserves_unknown_live_entries() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let mcp_path = get_claude_mcp_path();
    fs::write(
        &mcp_path,
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "managed-disabled": {
                    "type": "stdio",
                    "command": "echo"
                },
                "external-only": {
                    "type": "stdio",
                    "command": "external"
                }
            }
        }))
        .expect("serialize claude mcp"),
    )
    .expect("seed claude mcp");

    let state = create_test_state().expect("create test state");

    state
        .db
        .save_mcp_server(&McpServer {
            id: "managed-disabled".to_string(),
            name: "Managed Disabled".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: false,
                codex: false,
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
        })
        .expect("save disabled server");
    state
        .db
        .save_mcp_server(&McpServer {
            id: "managed-enabled".to_string(),
            name: "Managed Enabled".to_string(),
            server: json!({
                "type": "stdio",
                "command": "managed"
            }),
            apps: McpApps {
                agy: false,
                claude: true,
                codex: false,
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
        })
        .expect("save enabled server");

    McpService::sync_all_enabled(&state).expect("reconcile mcp");

    let text = fs::read_to_string(&mcp_path).expect("read claude mcp");
    let value: serde_json::Value = serde_json::from_str(&text).expect("parse claude mcp");
    let servers = value
        .get("mcpServers")
        .and_then(|entry| entry.as_object())
        .expect("mcpServers object");

    assert!(
        !servers.contains_key("managed-disabled"),
        "DB-known disabled server should be removed from live config"
    );
    assert!(
        servers.contains_key("managed-enabled"),
        "DB-known enabled server should be present in live config"
    );
    assert!(
        servers.contains_key("external-only"),
        "live entries unknown to DB should be preserved"
    );
}

#[test]
fn resync_targets_default_to_managed_apps_and_reject_unsupported() {
    let all = McpService::resync_targets(None).expect("default targets");
    assert_eq!(
        all.iter().map(|app| app.as_str()).collect::<Vec<_>>(),
        vec![
            "claude",
            "codex",
            "gemini",
            "grokbuild",
            "opencode",
            "hermes",
            "pi",
            "mcode",
            "kimi",
            "dsh",
            "agy",
            "omp",
            "copilot",
            "workbuddy",
            "codebuddy",
            "zcode",
            "qoder",
            "stepcode"
        ]
    );
    assert_eq!(McpService::resync_targets(Some(&[])).unwrap(), all);

    let only_codex =
        McpService::resync_targets(Some(&["codex".to_string(), "codex".to_string()])).unwrap();
    assert_eq!(only_codex, vec![AppType::Codex]);

    assert_eq!(
        McpService::resync_targets(Some(&["pi".to_string()])).unwrap(),
        vec![AppType::Pi]
    );
    assert!(McpService::resync_targets(Some(&["openclaw".to_string()])).is_err());
    assert!(McpService::resync_targets(Some(&["not-an-app".to_string()])).is_err());
}

/// 「重新同步到各应用」逐应用报告：Codex 配置坏了只让 Codex 失败、文件不动，
/// Claude 照常按数据库里的开关写入。
#[test]
fn resync_app_reports_each_app_and_leaves_broken_config_untouched() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    fs::write(get_claude_mcp_path(), "{}").expect("seed ~/.claude.json");
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).expect("create codex dir");
    let broken = "not = = valid toml";
    fs::write(codex_dir.join("config.toml"), broken).expect("seed broken codex config");

    let state = create_test_state().expect("create test state");
    let server: McpServer = serde_json::from_value(json!({
        "id": "fetch", "name": "fetch",
        "server": {"type": "stdio", "command": "uvx", "args": ["mcp-server-fetch"]},
        "apps": {"claude": true, "codex": true}
    }))
    .unwrap();
    state.db.save_mcp_server(&server).unwrap();

    let claude = McpService::resync_app(&state, &AppType::Claude);
    assert!(claude.ok, "claude should sync: {claude:?}");
    assert_eq!(claude.app, "claude");
    assert!(claude.error.is_none());
    let claude_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(get_claude_mcp_path()).unwrap()).unwrap();
    assert_eq!(claude_json["mcpServers"]["fetch"]["command"], "uvx");

    let codex = McpService::resync_app(&state, &AppType::Codex);
    assert!(!codex.ok);
    assert_eq!(codex.app, "codex");
    assert!(codex.error.as_deref().is_some_and(|e| !e.is_empty()));
    assert_eq!(
        fs::read_to_string(codex_dir.join("config.toml")).unwrap(),
        broken,
        "a config that failed to parse must not be rewritten"
    );

    let serialized = serde_json::to_value(&claude).unwrap();
    assert_eq!(serialized, json!({"app": "claude", "ok": true}));
}

fn omp_test_state() -> (cc_switch_lib::AppState, std::path::PathBuf) {
    reset_test_fs();
    let path = ensure_test_home().join(".omp/agent/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "{}").unwrap();
    update_settings(AppSettings {
        omp_config_dir: Some(path.parent().unwrap().to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    (create_test_state().unwrap(), path)
}

#[test]
fn omp_can_disable_but_not_reenable_an_invalid_legacy_url() {
    let _guard = test_mutex().lock().unwrap();
    let (state, path) = omp_test_state();
    let spec = json!({"type":"http", "url":"invalid legacy URL"});
    let server: McpServer = serde_json::from_value(json!({
        "id":"legacy", "name":"Legacy", "server":spec, "apps":{"omp":true}
    }))
    .unwrap();
    state.db.save_mcp_server(&server).unwrap();
    fs::write(&path, json!({"mcpServers":{"legacy":spec}}).to_string()).unwrap();
    McpService::toggle_app(&state, "legacy", AppType::Omp, false).unwrap();
    let disabled: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(disabled["mcpServers"]["legacy"]["enabled"], false);
    assert_eq!(disabled["disabledServers"], json!(["legacy"]));
    assert!(McpService::toggle_app(&state, "legacy", AppType::Omp, true).is_err());
    assert!(!state.db.get_all_mcp_servers().unwrap()["legacy"].apps.omp);
}

#[test]
fn omp_mcp_disable_reenable_preserves_options_and_suppresses_discovered_sources() {
    let _guard = test_mutex().lock().unwrap();
    let (state, path) = omp_test_state();
    let native = json!({"mcpServers":{"demo":{"command":"node","args":["mcp.js"],"enabled":false,"timeout":0,"requestIdFormat":"string","instructions":false}},"disabledServers":["demo","other"],"enabledServers":["other"]});
    fs::write(&path, native.to_string()).unwrap();
    assert_eq!(
        McpService::import_from_app(&state, &AppType::Omp).unwrap(),
        1
    );
    assert!(!state.db.get_all_mcp_servers().unwrap()["demo"].apps.omp);
    McpService::toggle_app(&state, "demo", AppType::Omp, true).unwrap();
    let read =
        || serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&path).unwrap()).unwrap();
    let enabled = read();
    assert_eq!(enabled["mcpServers"]["demo"]["enabled"], true);
    assert_eq!(enabled["disabledServers"], json!(["other"]));
    for field in ["timeout", "requestIdFormat", "instructions"] {
        assert_eq!(
            enabled["mcpServers"]["demo"][field],
            native["mcpServers"]["demo"][field]
        );
    }
    McpService::toggle_app(&state, "demo", AppType::Omp, false).unwrap();
    let disabled = read();
    assert_eq!(disabled["mcpServers"]["demo"]["enabled"], false);
    assert!(
        disabled["disabledServers"]
            .as_array()
            .unwrap()
            .contains(&json!("demo")),
        "the denylist must also suppress project/foreign discovery"
    );
    McpService::toggle_app(&state, "demo", AppType::Omp, true).unwrap();
    let mut edited = state.db.get_all_mcp_servers().unwrap()["demo"].clone();
    edited.apps.omp = false;
    McpService::upsert_server(&state, edited).unwrap();
    assert_eq!(read()["mcpServers"]["demo"]["enabled"], false);
    let mut disabled_edit = state.db.get_all_mcp_servers().unwrap()["demo"].clone();
    disabled_edit.server["args"] = json!(["updated.js"]);
    McpService::upsert_server(&state, disabled_edit).unwrap();
    McpService::toggle_app(&state, "demo", AppType::Omp, true).unwrap();
    assert_eq!(read()["mcpServers"]["demo"]["args"], json!(["updated.js"]));
    McpService::toggle_app(&state, "demo", AppType::Omp, false).unwrap();
    assert!(McpService::delete_server(&state, "demo").unwrap());
    assert!(read()["mcpServers"].get("demo").is_none());
    assert_eq!(read()["disabledServers"], json!(["other"]));
}

#[test]
fn omp_mcp_resync_and_conflicting_enable_preserve_native_configuration() {
    let _guard = test_mutex().lock().unwrap();
    let (state, path) = omp_test_state();
    let native =
        json!({"mcpServers":{"context7":{"command":"authored","env":{"SECRET":"native"}}}});
    fs::write(&path, native.to_string()).unwrap();
    let server: McpServer = serde_json::from_value(json!({"id":"context7","name":"Context7","server":{"command":"managed"},"apps":{"claude":true}})).unwrap();
    state.db.save_mcp_server(&server).unwrap();
    McpService::sync_enabled_for_app(&state, &AppType::Omp).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), native.to_string());
    assert!(McpService::toggle_app(&state, &server.id, AppType::Omp, true).is_err());
    assert!(!state.db.get_all_mcp_servers().unwrap()[&server.id].apps.omp);
    assert!(McpService::import_from_app(&state, &AppType::Omp)
        .unwrap_err()
        .to_string()
        .contains("context7"));
    assert_eq!(fs::read_to_string(&path).unwrap(), native.to_string());
}

#[test]
fn omp_mcp_delete_removes_enabled_native_entry_and_write_failure_keeps_db() {
    let _guard = test_mutex().lock().unwrap();
    let (state, path) = omp_test_state();
    let server: McpServer = serde_json::from_value(
        json!({"id":"demo","name":"Demo","server":{"command":"node"},"apps":{"omp":true}}),
    )
    .unwrap();
    McpService::upsert_server(&state, server.clone()).unwrap();
    fs::write(&path, "invalid json").unwrap();
    assert!(McpService::delete_server(&state, &server.id).is_err());
    assert!(state
        .db
        .get_all_mcp_servers()
        .unwrap()
        .contains_key(&server.id));
    assert!(McpService::toggle_app(&state, &server.id, AppType::Omp, false).is_err());
    assert!(state.db.get_all_mcp_servers().unwrap()[&server.id].apps.omp);
    fs::write(
        &path,
        json!({"mcpServers":{"demo":{"command":"node","enabled":true}}}).to_string(),
    )
    .unwrap();
    assert!(McpService::delete_server(&state, &server.id).unwrap());
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert!(written["mcpServers"].get("demo").is_none());
}

#[test]
fn concurrent_toggles_keep_every_server_in_live_config() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    fs::create_dir_all(ensure_test_home().join(".claude")).unwrap();
    let state = create_test_state().unwrap();

    // 批量勾选会连发多个 toggle：每次都是读 ~/.claude.json → 改 → 写回，不串行就会互相覆盖
    let ids: Vec<String> = (0..16).map(|i| format!("server-{i:02}")).collect();
    for id in &ids {
        let server: McpServer = serde_json::from_value(json!({
            "id": id, "name": id, "server": {"type": "stdio", "command": "node"}, "apps": {}
        }))
        .unwrap();
        state.db.save_mcp_server(&server).unwrap();
    }

    let barrier = std::sync::Barrier::new(ids.len());
    std::thread::scope(|scope| {
        for id in &ids {
            let (state, barrier) = (&state, &barrier);
            scope.spawn(move || {
                barrier.wait();
                futures::executor::block_on(McpService::toggle_app_locked(
                    state,
                    id,
                    AppType::Claude,
                    true,
                ))
                .unwrap();
            });
        }
    });

    let live: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(get_claude_mcp_path()).unwrap()).unwrap();
    let written = live["mcpServers"].as_object().expect("mcpServers object");
    let missing: Vec<&String> = ids.iter().filter(|id| !written.contains_key(*id)).collect();
    assert!(missing.is_empty(), "lost concurrent toggles: {missing:?}");
}

/// ZCode 和 Kimi Code 等应用一样先写 `cli/config.json`、成功才入库：文件坏了时
/// 开关和删除都报错，库里保持原样，界面才能按原值重试。
#[test]
fn zcode_mcp_writes_file_before_db_and_write_failure_keeps_db() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let path = ensure_test_home().join(".zcode/cli/config.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, json!({"hooks": {"keep": true}}).to_string()).unwrap();
    let state = create_test_state().unwrap();

    let server: McpServer = serde_json::from_value(
        json!({"id":"demo","name":"Demo","server":{"type":"stdio","command":"node"},"apps":{"zcode":true}}),
    )
    .unwrap();
    McpService::upsert_server(&state, server.clone()).unwrap();
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(written["mcp"]["servers"]["demo"]["command"], "node");
    assert_eq!(written["mcp"]["servers"]["demo"]["enabled"], true);
    assert_eq!(written["hooks"]["keep"], true);

    fs::write(&path, "invalid json").unwrap();
    assert!(McpService::toggle_app(&state, &server.id, AppType::ZCode, false).is_err());
    assert!(
        state.db.get_all_mcp_servers().unwrap()[&server.id]
            .apps
            .zcode
    );
    assert!(McpService::delete_server(&state, &server.id).is_err());
    assert!(state
        .db
        .get_all_mcp_servers()
        .unwrap()
        .contains_key(&server.id));

    fs::write(
        &path,
        json!({"hooks": {"keep": true}, "mcp": {"servers": {"demo": {"type": "stdio", "command": "node", "enabled": true}}}})
            .to_string(),
    )
    .unwrap();
    assert!(McpService::delete_server(&state, &server.id).unwrap());
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(written["mcp"]["servers"].get("demo").is_none());
    assert_eq!(written["hooks"]["keep"], true);
}

/// 用户在 ZCode 里给条目设的选项（共用进程、超时）不归 CC Switch 管：切换供应商时顺带
/// 重写 MCP、在 CC Switch 里改连接，都不能把它们清掉。
#[test]
fn zcode_mcp_rewrites_keep_options_set_in_zcode() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let path = ensure_test_home().join(".zcode/cli/config.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let read = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
    };
    let state = create_test_state().unwrap();
    let server = |spec: serde_json::Value| -> McpServer {
        serde_json::from_value(
            json!({"id":"demo","name":"Demo","server":spec,"apps":{"zcode":true}}),
        )
        .unwrap()
    };
    McpService::upsert_server(
        &state,
        server(json!({"type":"stdio","command":"node","args":["a.js"],"timeout":30})),
    )
    .unwrap();

    let mut live = read();
    live["mcp"]["servers"]["demo"]["isolation"] = json!("shared");
    live["mcp"]["servers"]["demo"]["timeout"] = json!(90);
    fs::write(&path, live.to_string()).unwrap();

    McpService::sync_enabled_for_app(&state, &AppType::ZCode).unwrap();
    assert_eq!(read(), live, "re-projection changes nothing");

    // 在 CC Switch 里保存：写明了的 timeout 以这里为准，连接整组替换，没写的保留。
    McpService::upsert_server(
        &state,
        server(json!({"type":"http","url":"https://mcp.example/mcp","timeout":60})),
    )
    .unwrap();
    assert_eq!(
        read()["mcp"]["servers"]["demo"],
        json!({
            "type": "http",
            "url": "https://mcp.example/mcp",
            "timeout": 60,
            "enabled": true,
            "isolation": "shared"
        })
    );
}
