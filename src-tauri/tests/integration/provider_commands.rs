use serde_json::json;
use std::path::{Path, PathBuf};

use cc_switch_lib::{
    get_codex_auth_path, get_codex_config_path, import_default_config_test_hook, read_json_file,
    switch_provider_test_hook, write_codex_live_atomic, AppError, AppType, McpApps, McpServer,
    MultiAppConfig, Provider, ProviderService,
};

use crate::support::{
    create_test_state, create_test_state_with_config, enable_codex_official_auth_preservation,
    ensure_test_home, reset_test_fs, test_mutex,
};
use std::collections::HashMap;

fn settings_path(home: &Path) -> PathBuf {
    home.join(".cc-switch").join("settings.json")
}

#[test]
fn agy_missing_native_config_is_not_imported_or_created_by_full_sync() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let shell_files = [
        ".zshenv",
        ".bashrc",
        ".bash_profile",
        ".bash_login",
        ".profile",
    ];
    for name in shell_files {
        std::fs::write(home.join(name), "# existing user shell configuration\n").unwrap();
    }
    let state = create_test_state().unwrap();
    // Only the desktop app installed: there is nothing to import, and that is not an error.
    assert!(!import_default_config_test_hook(&state, AppType::Agy).unwrap());
    assert!(state
        .db
        .get_all_providers(&AppType::Agy)
        .unwrap()
        .is_empty());
    assert!(cc_switch_lib::mode::current::provider_for(
        &state.db,
        &AppType::Agy,
        cc_switch_lib::mode::current::Purpose::Direct
    )
    .unwrap()
    .is_none());
    ProviderService::sync_current_to_live(&state).unwrap();
    assert!(!home.join(".gemini/antigravity-cli").exists());
    for name in shell_files {
        assert_eq!(
            std::fs::read_to_string(home.join(name)).unwrap(),
            "# existing user shell configuration\n"
        );
    }
}

fn agy_row(id: &str, settings: serde_json::Value) -> Provider {
    Provider::with_id(id.to_string(), id.to_string(), settings, None)
}

/// 路由模式：进入写代理契约（不带真实地址、Key、请求头），同协议换路由不碰文件，换协议
/// 改写，回到直连写回直连指针那家；`plugins` 等不归 CC Switch 的设置始终不动。
#[test]
fn agy_route_mode_writes_the_proxy_contract_and_restores_direct() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let config_path = home.join(".gemini/config/config.json");
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(&config_path, r#"{"plugins":{"keep":true}}"#).unwrap();

    let state = create_test_state().unwrap();
    for row in [
        agy_row(
            "relay-a",
            json!({"env": {"GEMINI_API_KEY": "key-a", "GOOGLE_GEMINI_BASE_URL": "https://a.test/v1beta"},
                "gateway": {"models": ["model-a"], "customHeaders": {"x-team": "1"}}}),
        ),
        agy_row(
            "relay-b",
            json!({"env": {"GEMINI_API_KEY": "key-b", "GOOGLE_GEMINI_BASE_URL": "https://b.test"}}),
        ),
        agy_row(
            "deepseek",
            json!({"env": {"GEMINI_API_KEY": "key-d", "GOOGLE_GEMINI_BASE_URL": "https://api.deepseek.com/v1"},
                "gateway": {"wireProtocol": "openai", "models": ["deepseek-v4"]}}),
        ),
        agy_row(
            "custom-ca",
            json!({"env": {"GEMINI_API_KEY": "key-c", "GOOGLE_GEMINI_BASE_URL": "https://c.test"},
                "gateway": {"caCertPath": "/etc/ca.pem"}}),
        ),
    ] {
        state.db.save_provider(&AppType::Agy, &row).unwrap();
    }
    ProviderService::switch(&state, AppType::Agy, "relay-a").unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let port = rt.block_on(async {
        let mut proxy_config = state.db.get_global_proxy_config().await.unwrap();
        proxy_config.listen_port = 0;
        state
            .db
            .update_global_proxy_config(proxy_config)
            .await
            .unwrap();
        cc_switch_lib::mode::controller::enter(&state, &AppType::Agy, false)
            .await
            .expect("enter Antigravity routing mode");
        state.proxy_service.get_status().await.unwrap().port
    });
    let read = || -> serde_json::Value { read_json_file(&config_path).unwrap() };
    let contract = read();
    assert_eq!(
        contract,
        json!({
            "plugins": {"keep": true},
            "gateway": {
                "enabled": true,
                "url": format!("http://127.0.0.1:{port}/agy"),
                "apiKey": "PROXY_MANAGED",
                "wireProtocol": "genai",
            },
        }),
        "genai contract leaves the model list to the proxy and carries no real key or header"
    );
    let contract_bytes = std::fs::read(&config_path).unwrap();

    ProviderService::switch(&state, AppType::Agy, "relay-b").unwrap();
    assert_eq!(
        std::fs::read(&config_path).unwrap(),
        contract_bytes,
        "switching between genai providers only moves the route"
    );

    ProviderService::switch(&state, AppType::Agy, "deepseek").unwrap();
    let openai = read();
    assert_eq!(openai["gateway"]["wireProtocol"], "openai");
    assert_eq!(openai["gateway"]["apiKey"], "PROXY_MANAGED");
    assert_eq!(openai["models"]["list"][0]["modelId"], "deepseek-v4");

    let rejected = ProviderService::switch(&state, AppType::Agy, "custom-ca")
        .expect_err("a custom CA card cannot be routed");
    assert!(rejected.to_string().contains("CA"), "{rejected}");

    // 原生锁就是切换锁：路由模式下新增、编辑不能再拿一次（会锁死），也不能把直连投影写进
    // 代理契约
    let contract_bytes = std::fs::read(&config_path).unwrap();
    ProviderService::add(
        &state,
        AppType::Agy,
        agy_row(
            "relay-new",
            json!({"env": {"GEMINI_API_KEY": "key-n", "GOOGLE_GEMINI_BASE_URL": "https://n.test"}}),
        ),
        true,
    )
    .unwrap();
    let mut renamed = state
        .db
        .get_provider_by_id("relay-a", &AppType::Agy)
        .unwrap()
        .unwrap();
    renamed.name = "Relay A renamed".into();
    ProviderService::update(&state, AppType::Agy, None, renamed).unwrap();
    assert_eq!(std::fs::read(&config_path).unwrap(), contract_bytes);

    rt.block_on(cc_switch_lib::mode::controller::exit(&state, &AppType::Agy))
        .expect("leave Antigravity routing mode");
    let restored = read();
    assert_eq!(restored["plugins"], json!({"keep": true}));
    assert_eq!(restored["gateway"]["url"], "https://a.test");
    assert_eq!(restored["gateway"]["apiKey"], "key-a");
    assert_eq!(restored["gateway"]["customHeaders"]["x-team"], "1");
    assert_eq!(restored["models"]["list"][0]["modelId"], "model-a");
}

/// 聚合模式：只收和默认那家同协议、能路由的卡；genai 下增删成员不碰文件（模型表由代理现场
/// 返回），openai 下成员的模型接在契约模型表后面；默认那家换成另一种协议时，旧协议的成员
/// 留在名单里但不再发布。
#[test]
fn agy_stack_mode_publishes_members_that_speak_the_default_protocol() {
    use cc_switch_lib::mode::{controller, stack};
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let config_path = home.join(".gemini/config/config.json");
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(&config_path, r#"{"plugins":{"keep":true}}"#).unwrap();

    let state = create_test_state().unwrap();
    let genai = |key: &str, models: serde_json::Value| {
        json!({"env": {"GEMINI_API_KEY": key, "GOOGLE_GEMINI_BASE_URL": format!("https://{key}.test")},
            "gateway": {"models": models}})
    };
    let openai = |key: &str, model: &str| {
        json!({"env": {"GEMINI_API_KEY": key, "GOOGLE_GEMINI_BASE_URL": format!("https://{key}.test/v1")},
            "gateway": {"wireProtocol": "openai", "models": [model],
                "modelOptions": {model: {"displayName": model.to_uppercase(), "maxTokens": 64000}}}})
    };
    let mut relay_b = genai("key-b", json!(["model-b"]));
    relay_b["gateway"]["modelOptions"] =
        json!({"model-b": {"maxTokens": 128000, "effortVariants": ["high"]}});
    for row in [
        agy_row("relay-a", genai("key-a", json!(["model-a"]))),
        agy_row("relay-b", relay_b),
        agy_row(
            "keyless",
            json!({"env": {"GOOGLE_GEMINI_BASE_URL": "https://k.test"}}),
        ),
        agy_row("deepseek", openai("key-d", "deepseek-v4")),
        agy_row("ds-two", openai("key-e", "ds-pro")),
    ] {
        state.db.save_provider(&AppType::Agy, &row).unwrap();
    }
    ProviderService::switch(&state, AppType::Agy, "relay-a").unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let mut proxy_config = state.db.get_global_proxy_config().await.unwrap();
        proxy_config.listen_port = 0;
        state
            .db
            .update_global_proxy_config(proxy_config)
            .await
            .unwrap();
        controller::enter(&state, &AppType::Agy, true)
            .await
            .expect("enter Antigravity stack mode");
    });
    let read = || -> serde_json::Value { read_json_file(&config_path).unwrap() };
    let genai_contract = std::fs::read(&config_path).unwrap();
    assert!(read().get("models").is_none(), "{}", read());

    let set = |id: &str, enabled: bool| {
        rt.block_on(controller::set_stack_member(
            &state,
            &AppType::Agy,
            id,
            enabled,
        ))
    };
    set("relay-b", true).expect("a genai member joins");
    assert_eq!(
        std::fs::read(&config_path).unwrap(),
        genai_contract,
        "genai members are listed by the proxy, not written into config.json"
    );
    let published: Vec<String> = stack::agy_published_now(&state.db)
        .unwrap()
        .iter()
        .map(|entry| entry["modelId"].as_str().unwrap().to_string())
        .collect();
    // 有推理强度变体的模型只发变体，不另发原模型
    assert_eq!(published, ["ccs-relay-b--model-b@effort-high"]);
    for (id, needle) in [("deepseek", "protocol"), ("keyless", "API key")] {
        let error = set(id, true).expect_err(id);
        assert!(error.message.contains(needle), "{id}: {}", error.message);
    }

    // 默认那家换成 openai：契约带上它的模型表，genai 的成员留在名单里、不再发布
    ProviderService::switch(&state, AppType::Agy, "deepseek").unwrap();
    set("ds-two", true).expect("an openai member joins");
    let contract = read();
    assert_eq!(contract["gateway"]["wireProtocol"], "openai");
    let ids: Vec<&str> = contract["models"]["list"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["modelId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["deepseek-v4", "ccs-ds-two--ds-pro"]);
    assert_eq!(
        contract["models"]["list"][1]["displayName"],
        "DS-PRO（ds-two）"
    );
    assert_eq!(contract["models"]["list"][1]["maxTokens"], 64000);
    let views = controller::stack_views(&state, &AppType::Agy).unwrap();
    let reasons: Vec<(String, Option<&str>)> = views
        .members
        .iter()
        .map(|member| (member.provider_id.clone(), member.unpublished))
        .collect();
    assert_eq!(
        reasons,
        [
            ("relay-a".to_string(), Some("wireProtocol")),
            ("relay-b".to_string(), Some("wireProtocol")),
            ("deepseek".to_string(), None),
            ("ds-two".to_string(), None),
        ]
    );

    set("ds-two", false).expect("remove a member");
    let ids: Vec<String> = read()["models"]["list"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["modelId"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["deepseek-v4"]);

    rt.block_on(controller::exit(&state, &AppType::Agy))
        .expect("leave stack mode");
    let restored = read();
    assert_eq!(restored["plugins"], json!({"keep": true}));
    assert_eq!(restored["gateway"]["url"], "https://key-a.test");
}

/// 默认那家没列模型、上游回 gzip 时，`/agy/v1beta/models` 仍给出它的模型和成员的模型（#10238）。
#[test]
fn agy_stack_lists_members_next_to_a_gzipped_upstream_list() {
    let (_, list) = agy_stack_discovery(
        json!({"wireProtocol": "genai"}),
        &["model-b"],
        "/v1beta/models?pageSize=1000",
        json!({"models":[{"name":"models/model-a"}]}),
    );
    let names: Vec<_> = list["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|model| model["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["models/model-a", "models/ccs-relay-b--model-b"]);
}

#[test]
fn agy_stack_openai_discovery_preserves_upstream_and_adds_members() {
    let upstream = json!({"id":"model-a", "object":"model", "owned_by":"relay-a"});
    let (contract, list) = agy_stack_discovery(
        json!({"wireProtocol": "openai"}),
        &["model-b"],
        "/v1/models",
        json!({"object":"list", "data":[upstream], "has_more":false}),
    );
    assert!(contract.get("models").is_none(), "agy must use discovery");
    assert_eq!(
        list,
        json!({"object":"list", "data":[upstream, {"id":"ccs-relay-b--model-b","object":"model"}], "has_more":false})
    );
}

#[test]
fn agy_stack_openai_discovery_keeps_members_when_upstream_has_no_models() {
    let (contract, list) = agy_stack_discovery(
        json!({"wireProtocol": "openai", "models": [" "]}),
        &["model-b"],
        "/v1/models",
        json!({"object":"list","data":[]}),
    );
    assert!(
        contract.get("models").is_none(),
        "blank IDs do not make a model table"
    );
    assert_eq!(
        list,
        json!({"object":"list", "data":[{"id":"ccs-relay-b--model-b","object":"model"}]})
    );
}

#[test]
fn agy_stack_v1_models_passes_through_outside_openai_member_discovery() {
    let upstream = json!({"data": [{"id":"upstream-only"}], "extra":true});
    let member: &[&str] = &["model-b"];
    for (gateway, models) in [
        (json!({"wireProtocol":"genai"}), member),
        (json!({"wireProtocol":"openai"}), &[]),
        (json!({"wireProtocol":"openai", "models":["saved"]}), member),
    ] {
        let (_, list) = agy_stack_discovery(gateway, models, "/v1/models", upstream.clone());
        assert_eq!(list, upstream);
    }
}

/// 默认供应商回 gzip，返回 agy 读到的代理契约和模型发现响应。
fn agy_stack_discovery(
    gateway: serde_json::Value,
    member_models: &[&str],
    endpoint: &str,
    upstream_list: serde_json::Value,
) -> (serde_json::Value, serde_json::Value) {
    use cc_switch_lib::mode::controller;
    use std::io::Write;
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let config_path = ensure_test_home().join(".gemini/config/config.json");
    let state = create_test_state().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let protocol = gateway["wireProtocol"].as_str().unwrap();
    let upstream = rt.block_on(async {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder
            .write_all(&serde_json::to_vec(&upstream_list).unwrap())
            .unwrap();
        let body = encoder.finish().unwrap();
        let app = axum::Router::new().route(
            endpoint.split('?').next().unwrap(),
            axum::routing::get(move || async move { ([("content-encoding", "gzip")], body) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    });
    for row in [
        agy_row(
            "relay-a",
            json!({"env": {"GEMINI_API_KEY": "key-a", "GOOGLE_GEMINI_BASE_URL": upstream},
                "gateway": gateway}),
        ),
        agy_row(
            "relay-b",
            json!({"env": {"GEMINI_API_KEY": "key-b", "GOOGLE_GEMINI_BASE_URL": "https://b.test"},
                "gateway": {"wireProtocol": protocol, "models": member_models}}),
        ),
    ] {
        state.db.save_provider(&AppType::Agy, &row).unwrap();
    }
    ProviderService::switch(&state, AppType::Agy, "relay-a").unwrap();

    rt.block_on(async {
        let mut proxy_config = state.db.get_global_proxy_config().await.unwrap();
        proxy_config.listen_port = 0;
        state
            .db
            .update_global_proxy_config(proxy_config)
            .await
            .unwrap();
        controller::enter(&state, &AppType::Agy, true)
            .await
            .expect("enter Antigravity stack mode");
        controller::set_stack_member(&state, &AppType::Agy, "relay-b", true)
            .await
            .expect("add a member");
        let contract: serde_json::Value = read_json_file(&config_path).unwrap();
        assert_eq!(contract["gateway"]["wireProtocol"], protocol);
        let port = state.proxy_service.get_status().await.unwrap().port;
        let body = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://127.0.0.1:{port}/agy{endpoint}"))
            .header("accept-encoding", "gzip")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        controller::exit(&state, &AppType::Agy)
            .await
            .expect("leave stack mode");
        (contract, serde_json::from_str(&body).expect("plain JSON"))
    })
}

#[test]
fn agy_import_skips_empty_settings_but_keeps_model_configs() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    // Keys never live in agy's files; an `env` file from an earlier test build
    // is not an import source.
    for (file, content, should_import, has_key) in [
        ("settings.json", "{}", false, false),
        ("settings.json", r#"{"model":"Gemini Test"}"#, true, false),
        ("env", "GEMINI_API_KEY='fixture'\n", false, false),
    ] {
        reset_test_fs();
        let root = ensure_test_home().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(file), content).unwrap();
        let state = create_test_state().unwrap();
        let imported = match import_default_config_test_hook(&state, AppType::Agy) {
            Ok(imported) => imported,
            // Without settings.json there is nothing to import.
            Err(AppError::Localized {
                key: "agy.config.missing",
                ..
            }) if file == "env" => false,
            Err(error) => panic!("{error}"),
        };
        assert_eq!(imported, should_import);
        let provider = state
            .db
            .get_provider_by_id("default", &AppType::Agy)
            .unwrap();
        assert_eq!(provider.is_some(), should_import);
        if let Some(provider) = provider {
            assert_eq!(
                provider.settings_config["env"]["GEMINI_API_KEY"].is_string(),
                has_key
            );
            assert_eq!(provider.category.as_deref(), Some("official"));
        } else {
            assert!(cc_switch_lib::mode::current::provider_for(
                &state.db,
                &AppType::Agy,
                cc_switch_lib::mode::current::Purpose::Direct
            )
            .unwrap()
            .is_none());
        }
        assert_eq!(std::fs::read_to_string(root.join(file)).unwrap(), content);
        assert!(!root.join("bin").exists());
    }
}

fn grokbuild_config(name: &str, endpoint: &str, api_key: &str) -> String {
    format!(
        r#"[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "grok-4.5"
base_url = "{endpoint}"
name = "{name}"
api_key = "{api_key}"
api_backend = "responses"
context_window = 500000
"#
    )
}

/// 切换时 `models.session_summary` 跟着目标模型表走（#7003），live 比行多这一行。
fn with_session_summary(config: &str) -> String {
    config.replacen(
        "default = \"grok-4.5\"\n",
        "default = \"grok-4.5\"\nsession_summary = \"grok-4.5\"\n",
        1,
    )
}

#[test]
fn grokbuild_import_and_switch_write_live_config() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let live_path = home.join(".grok").join("config.toml");
    std::fs::create_dir_all(live_path.parent().expect("grok config dir"))
        .expect("create grok config dir");
    let imported_config = grokbuild_config("Imported", "https://old.example/v1", "old-key");
    std::fs::write(&live_path, &imported_config).expect("seed Grok Build config");

    let state = create_test_state().expect("create test state");
    import_default_config_test_hook(&state, AppType::GrokBuild)
        .expect("import Grok Build default provider");

    let imported = state
        .db
        .get_provider_by_id("default", &AppType::GrokBuild)
        .expect("query imported provider")
        .expect("imported provider exists");
    assert_eq!(
        imported
            .settings_config
            .get("config")
            .and_then(|value| value.as_str()),
        Some(imported_config.as_str())
    );

    let next_config = grokbuild_config("Relay", "https://new.example/v1", "new-key");
    state
        .db
        .save_provider(
            &AppType::GrokBuild,
            &Provider::with_id(
                "relay".to_string(),
                "Relay".to_string(),
                json!({ "config": next_config }),
                None,
            ),
        )
        .expect("save second Grok Build provider");

    switch_provider_test_hook(&state, AppType::GrokBuild, "relay")
        .expect("switch Grok Build provider");

    assert_eq!(
        std::fs::read_to_string(&live_path).expect("read switched Grok Build config"),
        with_session_summary(&next_config)
    );
    assert_eq!(
        state
            .db
            .get_current_provider(&AppType::GrokBuild)
            .expect("read Grok Build current provider")
            .as_deref(),
        Some("relay")
    );
}

/// Grok Build's `/settings` → Default model rewrites `models.default` in the live
/// config. Picking a built-in model while a third-party provider is active leaves
/// the provider's own `[model.*]` table unreferenced; switching away and back must
/// still work.
#[test]
fn grokbuild_switch_back_after_client_changed_default_model() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let live_path = home.join(".grok").join("config.toml");
    std::fs::create_dir_all(live_path.parent().expect("grok config dir"))
        .expect("create grok config dir");

    let state = create_test_state().expect("create test state");
    let relay_a = grokbuild_config("RelayA", "https://a.example/v1", "key-a");
    let relay_b = grokbuild_config("RelayB", "https://b.example/v1", "key-b");
    for (id, name, config) in [("a", "RelayA", &relay_a), ("b", "RelayB", &relay_b)] {
        state
            .db
            .save_provider(
                &AppType::GrokBuild,
                &Provider::with_id(
                    id.to_string(),
                    name.to_string(),
                    json!({ "config": config }),
                    None,
                ),
            )
            .expect("save Grok Build provider");
    }

    switch_provider_test_hook(&state, AppType::GrokBuild, "a").expect("switch to provider a");
    assert_eq!(
        std::fs::read_to_string(&live_path).expect("read live after switching to a"),
        with_session_summary(&relay_a)
    );

    // Simulate Grok's `/settings` → Default model picking the built-in grok-4.6.
    let client_edited =
        with_session_summary(&relay_a).replace("default = \"grok-4.5\"", "default = \"grok-4.6\"");
    std::fs::write(&live_path, &client_edited).expect("simulate client edit");

    switch_provider_test_hook(&state, AppType::GrokBuild, "b").expect("switch to provider b");

    let backfilled_a = state
        .db
        .get_provider_by_id("a", &AppType::GrokBuild)
        .expect("query provider a")
        .expect("provider a exists")
        .settings_config
        .get("config")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .unwrap_or_default();

    switch_provider_test_hook(&state, AppType::GrokBuild, "a").unwrap_or_else(|err| {
        panic!("switching back to provider a failed: {err}\nbackfilled row a:\n{backfilled_a}")
    });

    let live = std::fs::read_to_string(&live_path).expect("read live after switching back");
    assert!(
        live.contains("default = \"grok-4.5\"") && live.contains("https://a.example/v1"),
        "live should select provider a's own model table again, got:\n{live}"
    );
}

#[test]
fn codex_startup_import_fresh_install_imports_once_and_syncs_current_setting() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();

    let auth = json!({"OPENAI_API_KEY": "fresh-key"});
    let config = r#"model = "gpt-5"
"#;
    write_codex_live_atomic(&auth, Some(config)).expect("seed codex live config");

    let state = create_test_state().expect("create test state");

    assert!(
        ProviderService::should_import_default_config_on_startup(&state, &AppType::Codex)
            .expect("check startup import eligibility"),
        "empty Codex provider set should import on startup"
    );

    import_default_config_test_hook(&state, AppType::Codex).expect("import codex default");

    let providers = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("get codex providers after import");
    assert_eq!(
        providers.len(),
        1,
        "fresh install import should create exactly one Codex provider before seeding"
    );
    assert!(
        providers.contains_key("default"),
        "fresh install import should create default provider"
    );

    let current_id = state
        .db
        .get_current_provider(&AppType::Codex)
        .expect("get codex current provider");
    assert_eq!(current_id.as_deref(), Some("default"));

    let settings: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(settings_path(home)).expect("read settings.json"),
    )
    .expect("parse settings.json");
    assert_eq!(
        settings
            .get("currentProviderCodex")
            .and_then(|value| value.as_str()),
        Some("default"),
        "live import should also sync device-local currentProviderCodex"
    );

    state
        .db
        .init_default_official_providers()
        .expect("seed official providers");
    let providers_after_seed = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("get codex providers after seed");
    assert_eq!(
        providers_after_seed.len(),
        2,
        "official seeding should add codex-official alongside imported default"
    );
    assert!(providers_after_seed.contains_key("codex-official"));

    assert!(
        !ProviderService::should_import_default_config_on_startup(&state, &AppType::Codex)
            .expect("re-check startup import eligibility"),
        "subsequent startup should skip once Codex already has providers"
    );
}

#[test]
fn codex_startup_import_accepts_config_without_auth_file() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let config_path = get_codex_config_path();
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent).expect("create codex config dir");
    }
    std::fs::write(
        &config_path,
        r#"model_provider = "aihubmix"

[model_providers.aihubmix]
name = "AiHubMix"
base_url = "https://aihubmix.example/v1"
wire_api = "responses"
requires_openai_auth = true
experimental_bearer_token = "live-key"
"#,
    )
    .expect("seed config.toml without auth.json");
    assert!(
        !get_codex_auth_path().exists(),
        "test should not seed auth.json"
    );

    let state = create_test_state().expect("create test state");
    import_default_config_test_hook(&state, AppType::Codex)
        .expect("import codex config-only default");

    let providers = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("get codex providers after import");
    let provider = providers.get("default").expect("default provider exists");
    assert_eq!(
        provider.settings_config.pointer("/auth"),
        Some(&json!({})),
        "missing auth.json should import as an empty auth object"
    );
    assert!(
        provider
            .settings_config
            .get("config")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .contains("experimental_bearer_token"),
        "config.toml content should still be imported"
    );
}

#[test]
fn codex_startup_import_marks_oauth_only_default_official() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let auth = json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "id_token": "oauth-id",
            "access_token": "oauth-access"
        }
    });
    let config = r#"[mcp_servers.echo]
command = "echo"
"#;
    write_codex_live_atomic(&auth, Some(config)).expect("seed oauth-only codex live config");

    let state = create_test_state().expect("create test state");
    import_default_config_test_hook(&state, AppType::Codex).expect("import codex default");

    let providers = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("get codex providers after import");
    let provider = providers.get("default").expect("default provider exists");

    assert_eq!(
        provider.category.as_deref(),
        Some("official"),
        "OAuth-only live Codex installs should keep official behavior"
    );
    assert_eq!(
        provider.settings_config.pointer("/auth/tokens/id_token"),
        Some(&json!("oauth-id")),
        "import should preserve OAuth login material"
    );
}

#[test]
fn codex_startup_import_skips_when_only_official_seed_exists() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let auth = json!({"OPENAI_API_KEY": "fresh-key"});
    let config = r#"model = "gpt-5"
"#;
    write_codex_live_atomic(&auth, Some(config)).expect("seed codex live config");

    let state = create_test_state().expect("create test state");
    state
        .db
        .init_default_official_providers()
        .expect("seed official providers");

    let providers_before = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("get codex providers before restart check");
    assert_eq!(
        providers_before.len(),
        1,
        "fixture should start with only codex-official present"
    );
    assert!(providers_before.contains_key("codex-official"));

    assert!(
        !ProviderService::should_import_default_config_on_startup(&state, &AppType::Codex)
            .expect("check startup import eligibility"),
        "startup should skip import when codex-official already exists"
    );

    let providers_after = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("get codex providers after restart check");
    assert_eq!(
        providers_after.len(),
        providers_before.len(),
        "skipping startup import should not grow the Codex provider set"
    );
    assert!(
        !providers_after.contains_key("default"),
        "restart path should not create a new default provider"
    );
}

#[test]
fn switch_provider_updates_codex_live_and_state() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    enable_codex_official_auth_preservation();
    let _home = ensure_test_home();

    let legacy_auth = json!({"OPENAI_API_KEY": "legacy-key"});
    let legacy_config = r#"[mcp_servers.legacy]
type = "stdio"
command = "echo"
"#;
    write_codex_live_atomic(&legacy_auth, Some(legacy_config))
        .expect("seed existing codex live config");

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.current = "old-provider".to_string();
        manager.providers.insert(
            "old-provider".to_string(),
            Provider::with_id(
                "old-provider".to_string(),
                "Legacy".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "stale"},
                    "config": "stale-config"
                }),
                None,
            ),
        );
        manager.providers.insert(
            "new-provider".to_string(),
            Provider::with_id(
                "new-provider".to_string(),
                "Latest".to_string(),
                json!({
                    "auth": {"OPENAI_API_KEY": "fresh-key"},
                    "config": r#"[mcp_servers.latest]
type = "stdio"
command = "say"
"#
                }),
                None,
            ),
        );
    }

    // v3.7.0+: 使用统一的 MCP 结构
    config.mcp.servers = Some(HashMap::new());
    config.mcp.servers.as_mut().unwrap().insert(
        "echo-server".into(),
        McpServer {
            id: "echo-server".to_string(),
            name: "Echo Server".to_string(),
            server: json!({
                "type": "stdio",
                "command": "echo"
            }),
            apps: McpApps {
                agy: false,
                claude: false,
                codex: true, // 启用 Codex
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
                mimo_desktop: false,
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

    let app_state = create_test_state_with_config(&config).expect("create test state");

    switch_provider_test_hook(&app_state, AppType::Codex, "new-provider")
        .expect("switch provider should succeed");

    let auth_value: serde_json::Value =
        read_json_file(&get_codex_auth_path()).expect("read auth.json");
    assert_eq!(
        auth_value
            .get("OPENAI_API_KEY")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        "legacy-key",
        "Codex provider switching should preserve the existing live auth.json"
    );

    let config_text = std::fs::read_to_string(get_codex_config_path()).expect("read config.toml");
    // 只替换关键字段：live 里用户的 MCP 原样留着，行里的 MCP 不投影；这张卡没有路由，
    // Key 没有第三方地址可发，不写进 live。
    assert!(
        config_text.contains("[mcp_servers.legacy]"),
        "{config_text}"
    );
    assert!(!config_text.contains("mcp_servers.latest"), "{config_text}");
    assert!(
        !config_text.contains("experimental_bearer_token"),
        "{config_text}"
    );

    let current_id = app_state
        .db
        .get_current_provider(&AppType::Codex)
        .expect("get current provider");
    assert_eq!(
        current_id.as_deref(),
        Some("new-provider"),
        "current provider updated"
    );

    let providers = app_state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("get all providers");
    let legacy = providers
        .get("old-provider")
        .expect("legacy provider still exists");
    assert_eq!(
        legacy.settings_config,
        json!({ "auth": {"OPENAI_API_KEY": "stale"}, "config": "stale-config" }),
        "switching away never writes live content back into the row"
    );
}

#[test]
fn switch_provider_missing_provider_returns_error() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();

    let mut config = MultiAppConfig::default();
    config
        .get_manager_mut(&AppType::Claude)
        .expect("claude manager")
        .current = "does-not-exist".to_string();

    let app_state = create_test_state_with_config(&config).expect("create test state");

    let err = switch_provider_test_hook(&app_state, AppType::Claude, "missing-provider")
        .expect_err("switching to a missing provider should fail");

    let err_str = err.to_string();
    assert!(
        err_str.contains("供应商不存在")
            || err_str.contains("Provider not found")
            || err_str.contains("missing-provider"),
        "error message should mention missing provider, got: {err_str}"
    );
}

#[test]
fn switch_provider_updates_claude_live_and_state() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let settings_path = cc_switch_lib::get_claude_settings_path();
    if let Some(parent) = settings_path.parent() {
        std::fs::create_dir_all(parent).expect("create claude settings dir");
    }
    let legacy_live = json!({
        "env": {
            "ANTHROPIC_API_KEY": "legacy-key"
        },
        "workspace": {
            "path": "/tmp/workspace"
        }
    });
    std::fs::write(
        &settings_path,
        serde_json::to_string_pretty(&legacy_live).expect("serialize legacy live"),
    )
    .expect("seed claude live config");

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Claude)
            .expect("claude manager");
        manager.current = "old-provider".to_string();
        manager.providers.insert(
            "old-provider".to_string(),
            Provider::with_id(
                "old-provider".to_string(),
                "Legacy Claude".to_string(),
                json!({
                    "env": { "ANTHROPIC_API_KEY": "stale-key" }
                }),
                None,
            ),
        );
        manager.providers.insert(
            "new-provider".to_string(),
            Provider::with_id(
                "new-provider".to_string(),
                "Fresh Claude".to_string(),
                json!({
                    "env": { "ANTHROPIC_API_KEY": "fresh-key" },
                    "workspace": { "path": "/tmp/new-workspace" }
                }),
                None,
            ),
        );
    }

    let app_state = create_test_state_with_config(&config).expect("create test state");

    switch_provider_test_hook(&app_state, AppType::Claude, "new-provider")
        .expect("switch provider should succeed");

    let live_after: serde_json::Value =
        read_json_file(&settings_path).expect("read claude live settings");
    assert_eq!(
        live_after
            .get("env")
            .and_then(|env| env.get("ANTHROPIC_API_KEY"))
            .and_then(|key| key.as_str()),
        Some("fresh-key"),
        "live settings.json should reflect new provider auth"
    );

    let current_id = app_state
        .db
        .get_current_provider(&AppType::Claude)
        .expect("get current provider");
    assert_eq!(
        current_id.as_deref(),
        Some("new-provider"),
        "current provider updated"
    );

    let providers = app_state
        .db
        .get_all_providers(&AppType::Claude)
        .expect("get all providers");

    let legacy_provider = providers
        .get("old-provider")
        .expect("legacy provider still exists");
    // 不再回填：用户在 live 里的改动留在 live，上一家的行不变。
    assert_eq!(
        legacy_provider.settings_config,
        json!({ "env": { "ANTHROPIC_API_KEY": "stale-key" } }),
        "switching away must not copy live into the previous provider"
    );
    assert_eq!(
        live_after["workspace"],
        json!({ "path": "/tmp/workspace" }),
        "non-key settings in live stay where they are"
    );

    let new_provider = providers.get("new-provider").expect("new provider exists");
    assert_eq!(
        new_provider
            .settings_config
            .get("env")
            .and_then(|env| env.get("ANTHROPIC_API_KEY"))
            .and_then(|key| key.as_str()),
        Some("fresh-key"),
        "new provider snapshot should retain fresh auth"
    );

    // v3.7.0+ 使用 SQLite 数据库而非 config.json
    // 验证数据已持久化到数据库
    let home_dir = std::env::var("HOME").expect("HOME should be set by ensure_test_home");
    let db_path = std::path::Path::new(&home_dir)
        .join(".cc-switch")
        .join("cc-switch.db");
    assert!(
        db_path.exists(),
        "switching provider should persist to cc-switch.db"
    );

    // 验证当前供应商已更新
    let current_id = app_state
        .db
        .get_current_provider(&AppType::Claude)
        .expect("get current provider");
    assert_eq!(
        current_id.as_deref(),
        Some("new-provider"),
        "database should record the new current provider"
    );
}

#[test]
fn switch_provider_codex_missing_auth_returns_error_and_keeps_state() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let _home = ensure_test_home();

    let mut config = MultiAppConfig::default();
    {
        let manager = config
            .get_manager_mut(&AppType::Codex)
            .expect("codex manager");
        manager.providers.insert(
            "invalid".to_string(),
            Provider::with_id(
                "invalid".to_string(),
                "Broken Codex".to_string(),
                json!({
                    "config": "[mcp_servers.test]\ncommand = \"noop\""
                }),
                None,
            ),
        );
    }

    let app_state = create_test_state_with_config(&config).expect("create test state");

    let err = switch_provider_test_hook(&app_state, AppType::Codex, "invalid")
        .expect_err("switching should fail when auth missing");
    match err {
        AppError::Config(msg) => assert!(
            msg.contains("auth"),
            "expected auth missing error message, got {msg}"
        ),
        other => panic!("expected config error, got {other:?}"),
    }

    let current_id = app_state
        .db
        .get_current_provider(&AppType::Codex)
        .expect("get current provider");
    assert_eq!(
        current_id, None,
        "a failed switch must not point current at the provider it could not switch to"
    );
}

#[test]
fn import_refuses_live_config_under_proxy_takeover() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    ensure_test_home();

    // 接管态 Codex Live：auth 是 PROXY_MANAGED 占位符，不是用户真实配置
    let auth = json!({"OPENAI_API_KEY": "PROXY_MANAGED"});
    let config = r#"model = "gpt-5"
"#;
    write_codex_live_atomic(&auth, Some(config)).expect("seed taken-over codex live");

    let state = create_test_state().expect("create test state");

    import_default_config_test_hook(&state, AppType::Codex)
        .expect_err("importing a taken-over live config must fail");

    let providers = state
        .db
        .get_all_providers(&AppType::Codex)
        .expect("get codex providers");
    assert!(
        providers.is_empty(),
        "taken-over live import must not create providers"
    );
}
