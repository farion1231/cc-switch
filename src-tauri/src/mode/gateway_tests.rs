//! 网关接入的真实文件测试：临时 HOME 下写 `settings.json` / `config.toml`，再断开回退。

use super::{attach, detach};
use crate::app_config::AppType;
use crate::config::get_claude_settings_path;
use crate::mode::current::{mode_state, provider_for, Purpose};
use crate::mode::state::Mode;
use crate::store::AppState;
use crate::test_support::TempUserHome;
use serde_json::json;
use serial_test::serial;
use std::sync::Arc;

fn seed_claude_direct(state: &AppState) -> crate::provider::Provider {
    let provider = crate::provider::Provider::with_id(
        "direct".into(),
        "Direct".into(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://direct.example",
                "ANTHROPIC_AUTH_TOKEN": "sk-direct",
                "ANTHROPIC_MODEL": "direct-model",
            }
        }),
        None,
    );
    state.db.save_provider(&AppType::Claude, &provider).unwrap();
    state
        .db
        .set_current_provider(&AppType::Claude, "direct")
        .unwrap();
    crate::settings::set_current_provider(&AppType::Claude, Some("direct")).unwrap();
    provider
}

fn seed_catalog(state: &AppState) {
    let now = chrono::Utc::now().timestamp();
    state
        .db
        .gateway_upsert_model(&crate::gateway::types::GatewayModel {
            id: "m".into(),
            client_id: "coding".into(),
            display_name: "Coding".into(),
            family: None,
            context_window: Some(200_000),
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
    state
        .db
        .gateway_upsert_group(&crate::gateway::types::GatewayGroup {
            id: "g".into(),
            client_id: "coding".into(),
            name: "Coding".into(),
            description: None,
            default_model_id: Some("m".into()),
            role_mapping: Default::default(),
            gateway_policy: Default::default(),
            model_policy: crate::gateway::types::ModelRoutePolicy::default(),
            account_policy: crate::gateway::types::AccountRoutePolicy::default(),
            stage_mode: crate::gateway::types::StageMode::Separate,
            auto_generated: false,
            source_model_id: None,
            enabled: true,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
}

#[tokio::test]
#[serial]
async fn claude_attach_writes_gateway_url_and_detach_restores_direct() {
    let home = TempUserHome::new();
    let _ = home;
    let db = Arc::new(crate::database::Database::memory().unwrap());
    let mut proxy = db.get_global_proxy_config().await.unwrap();
    proxy.listen_port = 0;
    db.update_global_proxy_config(proxy).await.unwrap();
    let state = AppState::new(db.clone());
    seed_claude_direct(&state);
    seed_catalog(&state);

    attach(&state, &AppType::Claude).await.unwrap();
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(get_claude_settings_path()).unwrap()).unwrap();
    assert!(settings["env"]["ANTHROPIC_BASE_URL"]
        .as_str()
        .unwrap()
        .ends_with("/gateway"));
    assert!(settings["env"]["ANTHROPIC_AUTH_TOKEN"]
        .as_str()
        .unwrap()
        .starts_with("ccs_gw_claude_"));
    assert_eq!(
        settings["modelPicker"]["options"][0]["model"],
        json!("coding")
    );
    let mode = mode_state(&AppType::Claude);
    assert_eq!(mode.mode, Some(Mode::Gateway));
    assert!(mode.attached);
    assert_eq!(
        provider_for(&state.db, &AppType::Claude, Purpose::InUse).unwrap(),
        None,
        "网关模式没有当前供应商，不能让直连指针冒充正在用"
    );
    assert_eq!(
        crate::mode::controller::app_mode_view(&state, &AppType::Claude)
            .unwrap()
            .mode,
        "gateway",
        "模式视图必须把网关作为独立模式返回，不能伪装成路由或直连"
    );

    detach(&state, &AppType::Claude).await.unwrap();
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(get_claude_settings_path()).unwrap()).unwrap();
    assert_eq!(
        settings["env"]["ANTHROPIC_BASE_URL"],
        json!("https://direct.example")
    );
    assert_eq!(settings["env"]["ANTHROPIC_AUTH_TOKEN"], json!("sk-direct"));
    assert_eq!(mode_state(&AppType::Claude).mode, Some(Mode::Direct));
}

#[tokio::test]
#[serial]
async fn claude_attach_switches_from_route_mode_to_gateway_projection() {
    let home = TempUserHome::new();
    let _ = home;
    let db = Arc::new(crate::database::Database::memory().unwrap());
    let mut proxy = db.get_global_proxy_config().await.unwrap();
    proxy.listen_port = 0;
    db.update_global_proxy_config(proxy).await.unwrap();
    let state = AppState::new(db.clone());
    seed_claude_direct(&state);
    seed_catalog(&state);

    crate::mode::controller::enter_with_route(&state, &AppType::Claude, false, Some("direct"))
        .await
        .expect("enter route");
    assert_eq!(mode_state(&AppType::Claude).mode, Some(Mode::Proxy));

    attach(&state, &AppType::Claude)
        .await
        .expect("attach gateway");

    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(get_claude_settings_path()).unwrap()).unwrap();
    assert!(
        settings["env"]["ANTHROPIC_BASE_URL"]
            .as_str()
            .unwrap()
            .ends_with("/gateway"),
        "gateway attach must replace the route base URL: {settings}"
    );
    assert_eq!(
        settings["modelPicker"]["options"][0]["model"],
        json!("coding"),
        "gateway attach must publish the selected group catalog: {settings}"
    );
    let mode = mode_state(&AppType::Claude);
    assert_eq!(mode.mode, Some(Mode::Gateway));
    assert!(mode.attached);
    assert_eq!(mode.proxy_route, None);
}

#[tokio::test]
#[serial]
async fn codex_attach_writes_gateway_provider_and_detach_restores_direct() {
    let home = TempUserHome::new();
    let _ = home;
    let db = Arc::new(crate::database::Database::memory().unwrap());
    let mut proxy = db.get_global_proxy_config().await.unwrap();
    proxy.listen_port = 0;
    db.update_global_proxy_config(proxy).await.unwrap();
    let state = AppState::new(db.clone());
    seed_catalog(&state);
    let direct = crate::provider::Provider::with_id(
        "direct".into(),
        "Direct".into(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-direct" },
            "config": "model_provider = \"custom\"\nmodel = \"direct-model\"\n\n[model_providers.custom]\nname = \"Direct\"\nbase_url = \"https://direct.example/v1\"\nwire_api = \"responses\"\n",
        }),
        None,
    );
    state.db.save_provider(&AppType::Codex, &direct).unwrap();
    state
        .db
        .set_current_provider(&AppType::Codex, "direct")
        .unwrap();
    crate::settings::set_current_provider(&AppType::Codex, Some("direct")).unwrap();

    attach(&state, &AppType::Codex).await.unwrap();
    let config = std::fs::read_to_string(crate::codex_config::get_codex_config_path()).unwrap();
    assert!(config.contains("/gateway/v1"), "{config}");
    assert!(config.contains("wire_api = \"responses\""), "{config}");
    assert!(config.contains("ccs_gw_codex_"), "{config}");
    assert!(!config.contains("PROXY_MANAGED"), "{config}");
    assert_eq!(mode_state(&AppType::Codex).mode, Some(Mode::Gateway));

    detach(&state, &AppType::Codex).await.unwrap();
    let config = std::fs::read_to_string(crate::codex_config::get_codex_config_path()).unwrap();
    assert!(config.contains("https://direct.example/v1"), "{config}");
    assert!(!config.contains("/gateway/v1"), "{config}");
    assert_eq!(mode_state(&AppType::Codex).mode, Some(Mode::Direct));
}

#[tokio::test]
#[serial]
async fn startup_reattaches_gateway_after_restart() {
    let home = TempUserHome::new();
    let _ = home;
    let db = Arc::new(crate::database::Database::memory().unwrap());
    let mut proxy = db.get_global_proxy_config().await.unwrap();
    proxy.listen_port = 0;
    db.update_global_proxy_config(proxy).await.unwrap();
    let state = AppState::new(db.clone());
    seed_claude_direct(&state);
    seed_catalog(&state);

    attach(&state, &AppType::Claude).await.unwrap();
    // 模拟重启：同一份 live-state 记录为 gateway，但服务尚未运行。
    // 用一个新 AppState 指向同一个 DB 无法模拟磁盘状态，所以直接再次调用 startup 的网关分支。
    crate::mode::controller::startup(&state).await;
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(get_claude_settings_path()).unwrap()).unwrap();
    assert!(settings["env"]["ANTHROPIC_BASE_URL"]
        .as_str()
        .unwrap()
        .ends_with("/gateway"));
    assert_eq!(mode_state(&AppType::Claude).mode, Some(Mode::Gateway));
}
