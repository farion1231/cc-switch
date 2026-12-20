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
    assert!(!fs::read_to_string(home.config())
        .unwrap()
        .contains("server.js"));
    let empty: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(home.config()).unwrap()).unwrap();
    assert_eq!(empty, serde_yaml::Value::Sequence(vec![]));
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
fn dsh_catalog_preserves_inheritance_and_native_model_fields_across_reactivation() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();
    let id = "openai-codex";
    fs::write(home.config(), "- id: llm-pi-ai\n  config:\n    providers:\n      openai-codex:\n        displayName: Original\n        models: [{id: sample, maxTokens: 2048, extra: true}]\n        custom: keep\n").unwrap();
    let read = || ProviderService::list(&state, AppType::Dsh).unwrap()[id].clone();
    let mut p = read();
    assert_eq!(p.settings_config["kind"], "dsh-catalog");
    p.name = "Renamed".into();
    p.settings_config["name"] = json!(p.name);
    ProviderService::update(&state, AppType::Dsh, None, p).unwrap();
    let mut p = read();
    assert_eq!(p.name, "Renamed");
    assert_eq!(
        p.settings_config["profile"]["models"][0],
        json!({"id":"sample","maxTokens":2048,"extra":true})
    );
    p.settings_config["profile"]
        .as_object_mut()
        .unwrap()
        .remove("models");
    ProviderService::update(&state, AppType::Dsh, None, p).unwrap();
    ProviderService::remove_from_live_config(&state, AppType::Dsh, id).unwrap();
    assert!(!fs::read_to_string(home.config()).unwrap().contains(id));
    ProviderService::switch(&state, AppType::Dsh, id).unwrap();
    assert_eq!(
        read().settings_config["profile"],
        json!({"displayName":"Renamed","custom":"keep"})
    );
    ProviderService::delete(&state, AppType::Dsh, id).unwrap();
    assert!(ProviderService::list(&state, AppType::Dsh)
        .unwrap()
        .is_empty());
}

#[test]
fn dsh_catalog_and_plan_keep_separate_credentials_and_reject_collisions() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();
    let mut p = provider("minimax-cn");
    p.settings_config = json!({"kind":"dsh-catalog","profile":{},"name":"MiniMax","options":{"apiKey":"native-value"}});
    ProviderService::add(&state, AppType::Dsh, p.clone(), true).unwrap();
    assert!(ProviderService::add(&state, AppType::Dsh, p, true).is_err());
    ProviderService::add(&state, AppType::Dsh, provider("cc-switch-mini-max"), true).unwrap();
    let mut p = ProviderService::list(&state, AppType::Dsh).unwrap()["minimax-cn"].clone();
    assert_eq!(
        p.settings_config["profile"]["apiKeyEnv"],
        "CC_SWITCH_DSH_MINIMAX_CN"
    );
    assert!(!p.settings_config.to_string().contains("native-value"));
    p.settings_config["profile"]["models"] = json!([{"id":"a"},{"id":"a"}]);
    assert!(ProviderService::update(&state, AppType::Dsh, None, p).is_err());
    let yaml = fs::read_to_string(home.config()).unwrap();
    assert!(!yaml.contains("native-value"));
    assert!(yaml.contains("CC_SWITCH_DSH_CC_SWITCH_MINI_MAX"));
    let creds = fs::read_to_string(home.directory.path().join(".credentials.yaml")).unwrap();
    assert!(creds.contains("native-value") && creds.contains("test-value"));
}

#[test]
fn dsh_catalog_reactivation_does_not_replace_a_new_external_route() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();
    let mut p = provider("opencode-go");
    p.settings_config = json!({"kind":"dsh-catalog","name":"Go","profile":{}});
    ProviderService::add(&state, AppType::Dsh, p, false).unwrap();
    let other = "- id: llm-pi-ai\n  config: {providers: {opencode-go: {displayName: External}}}\n";
    fs::write(home.config(), other).unwrap();
    assert!(ProviderService::switch(&state, AppType::Dsh, "opencode-go").is_err());
    assert_eq!(fs::read_to_string(home.config()).unwrap(), other);
}

#[test]
fn dsh_catalog_usage_preview_and_refresh_keep_the_live_key_out_of_scripts_and_storage() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let home = DshHome::new();
    let state = create_test_state().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let check = async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new()
            .route(
                "/echo",
                axum::routing::get(|| async {
                    axum::Json(json!({"remaining":1,"extra":"fixture-first"}))
                }),
            )
            .route(
                "/",
                axum::routing::get(|headers: axum::http::HeaderMap| async move {
                    let remaining = match headers["authorization"].to_str().unwrap() {
                        "Bearer fixture-first" if headers["x-trace"] == "literal-{{apiKey}}" => 1,
                        "Bearer fixture-second" => 2,
                        "Bearer explicit" => 3,
                        _ => 0,
                    };
                    axum::Json(json!({"remaining":remaining}))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let write_key = |key: &str| {
            fs::write(
                home.directory.path().join(".credentials.yaml"),
                format!("version: 1\nrefs: {{DSH_FIXTURE: {key}}}\n"),
            )
            .unwrap()
        };
        write_key("fixture-first");
        fs::write(home.config(),format!("- id: llm-pi-ai\n  config:\n    providers:\n      deepseek: {{baseURL: '{url}', apiKeyEnv: DSH_FIXTURE}}\n")).unwrap();
        let mut p = ProviderService::list(&state, AppType::Dsh).unwrap()["deepseek"].clone();
        assert!(!serde_json::to_string(&p).unwrap().contains("fixture-first"));
        let code = r#"({
            request:{url:"{{baseUrl}}",method:"GET",headers:{
                Authorization:"{{apiKey}}" ? "Bearer {{apiKey}}" : "Bearer explicit",
                "X-Trace":"{{userId}}"
            }},
            extractor:r=>({remaining:r.remaining,isValid:true,extra:"{{apiKey}}"})
        })"#;
        let preview = |key, base| {
            ProviderService::test_usage_script(
                &state,
                AppType::Dsh,
                "deepseek",
                code,
                5,
                key,
                base,
                None,
                Some("literal-{{apiKey}}"),
                Some("custom"),
            )
        };
        let result = preview(None, None).await.unwrap().data.unwrap();
        assert_eq!(result[0].remaining, Some(1.0));
        assert_eq!(result[0].extra.as_deref(), Some("{{apiKey}}"));
        assert_eq!(
            preview(Some("explicit"), None).await.unwrap().data.unwrap()[0].remaining,
            Some(3.0)
        );
        assert!(
            !preview(None, Some("http://127.0.0.1:1"))
                .await
                .unwrap()
                .success
        );
        for target in ["{{baseUrl}}/echo", "http://127.0.0.1:1"] {
            let script = code.replace("{{baseUrl}}", target);
            let response = ProviderService::test_usage_script(
                &state,
                AppType::Dsh,
                "deepseek",
                &script,
                5,
                None,
                None,
                None,
                None,
                Some("custom"),
            )
            .await
            .unwrap();
            assert!(!response.success);
            assert!(!response.error.unwrap().contains("fixture-first"));
        }
        write_key("''");
        let fallback = preview(None, None).await.unwrap().data.unwrap();
        assert_eq!(fallback[0].remaining, Some(3.0));
        assert_eq!(fallback[0].extra.as_deref(), Some(""));
        write_key("fixture-first");
        p.meta.as_mut().unwrap().usage_script = Some(
            serde_json::from_value(
                json!({"enabled":true,"language":"javascript","code":code,"templateType":"custom"}),
            )
            .unwrap(),
        );
        ProviderService::update(&state, AppType::Dsh, None, p).unwrap();
        write_key("fixture-second");
        let result = ProviderService::query_usage(&state, AppType::Dsh, "deepseek")
            .await
            .unwrap()
            .data
            .unwrap();
        assert_eq!(result[0].remaining, Some(2.0));
        assert_eq!(result[0].extra.as_deref(), Some("{{apiKey}}"));
        let saved = state.db.get_provider_rows(&AppType::Dsh).unwrap();
        assert!(
            !serde_json::to_string(&saved.get("deepseek").unwrap().unwrap())
                .unwrap()
                .contains("fixture-")
        );
    };
    runtime.block_on(check);
}
