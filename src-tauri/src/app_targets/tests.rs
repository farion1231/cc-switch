//! 多目标写入的集成检查：在临时 HOME 里，用临时目录模拟 WSL 目标（真实 WSL 只在
//! Windows 上有），走真实的切换、保存和同步链路。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use serial_test::serial;

use super::model::{AppTargetsConfig, TargetId, WindowsTarget, WslTarget};
use super::service::{self, Resolution};
use super::status::{self, TargetStatus};
use super::sync::{self, SyncKind};
use crate::app_config::{AppType, McpApps, McpServer};
use crate::database::Database;
use crate::provider::Provider;
use crate::services::ProviderService;
use crate::store::AppState;

fn with_home<T>(test: impl FnOnce(&AppState, &Path) -> T) -> T {
    let temp = tempfile::tempdir().expect("tempdir");
    let old_test_home = std::env::var_os("CC_SWITCH_TEST_HOME");
    let old_home = std::env::var_os("HOME");
    std::env::set_var("CC_SWITCH_TEST_HOME", temp.path());
    std::env::set_var("HOME", temp.path());
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("in-memory database"));
    let state = AppState::new(db);
    let result = test(&state, temp.path());

    match old_test_home {
        Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
        None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
    }
    match old_home {
        Some(value) => std::env::set_var("HOME", value),
        None => std::env::remove_var("HOME"),
    }
    let _ = crate::settings::reload_settings();
    result
}

fn claude(id: &str, base: &str, key: &str) -> Provider {
    Provider::with_id(
        id.to_string(),
        id.to_uppercase(),
        json!({ "env": { "ANTHROPIC_BASE_URL": base, "ANTHROPIC_AUTH_TOKEN": key } }),
        None,
    )
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("read")).expect("json")
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Windows 主环境（默认目录）+ 一个模拟的 WSL 跟随目标。
fn windows_plus_wsl(distro: &str, dir: &Path) -> AppTargetsConfig {
    AppTargetsConfig {
        primary: "windows".into(),
        windows: WindowsTarget {
            enabled: true,
            route: false,
            dir: None,
        },
        wsl: vec![WslTarget {
            distro: distro.into(),
            enabled: true,
            route: false,
            dir: Some(dir.to_string_lossy().into_owned()),
        }],
        extra: Default::default(),
    }
}

fn set_targets(app: &AppType, config: AppTargetsConfig) {
    crate::settings::set_app_targets(app, config, None).expect("save targets");
}

fn seed_claude(state: &AppState) {
    for provider in [
        claude("a", "https://a.example/api", "sk-a"),
        claude("b", "https://b.example/api", "sk-b"),
    ] {
        state.db.save_provider(&AppType::Claude, &provider).unwrap();
    }
    ProviderService::switch(state, AppType::Claude, "a").expect("initial switch");
}

// 使用产品实际提供的 Windows 切换 / 目标保存 / 重试入口。
fn activate(state: &AppState, app: &str, target: &str, id: &str) -> super::sync::TargetReport {
    let app_type: AppType = app.parse().unwrap();
    ProviderService::switch(state, app_type.clone(), id).expect("switch Windows provider");
    let (mut config, _) = sync::app_config(&app_type);
    if let Some(distro) = target.strip_prefix("wsl:") {
        if let Some(row) = config
            .wsl
            .iter_mut()
            .find(|row| row.distro == distro && !row.enabled)
        {
            row.enabled = true;
            let saved = service::save(
                state,
                app,
                config,
                BTreeMap::from([(target.into(), Resolution::Overwrite)]),
            )
            .unwrap();
            assert!(saved.saved, "{saved:?}");
            return saved
                .targets
                .into_iter()
                .find(|report| report.target == target)
                .unwrap();
        }
    }
    let synced = service::sync_now(state, app, Some(vec![target.into()])).unwrap();
    synced
        .primary
        .or_else(|| {
            synced
                .targets
                .into_iter()
                .find(|report| report.target == target)
        })
        .unwrap()
}

#[test]
#[serial]
fn wsl_follows_windows_provider_and_preserves_unmanaged_fields() {
    with_home(|state, home| {
        seed_claude(state);
        let wsl_dir = home.join("wsl").join(".claude");
        write(
            &wsl_dir.join("settings.json"),
            r#"{ "permissions": { "allow": ["Bash(ls)"] }, "env": { "FOO": "1" } }"#,
        );
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &wsl_dir));

        // 本阶段 WSL 跟随 Windows 选中的供应商，并保留各自非托管字段。
        let report = activate(state, "claude", "wsl:Ubuntu", "b");
        assert_eq!(report.target, "wsl:Ubuntu");
        assert_eq!(report.record.status, TargetStatus::Ok);
        let follower = read_json(&wsl_dir.join("settings.json"));
        assert_eq!(
            follower["env"]["ANTHROPIC_BASE_URL"],
            "https://b.example/api"
        );
        assert_eq!(follower["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");
        assert_eq!(follower["env"]["FOO"], "1", "unmanaged env kept");
        assert_eq!(follower["permissions"]["allow"][0], "Bash(ls)");
        let primary = read_json(&home.join(".claude").join("settings.json"));
        assert_eq!(primary["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");

        // Windows 切换后的同步必须覆盖旧的 WSL 同步记录，不能把它当作独立选择。
        let result = ProviderService::switch(state, AppType::Claude, "a").expect("switch back");
        assert_eq!(result.targets.len(), 1);
        let follower = read_json(&wsl_dir.join("settings.json"));
        assert_eq!(follower["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-a");
        assert_eq!(follower["env"]["FOO"], "1");
        let primary = read_json(&home.join(".claude").join("settings.json"));
        assert_eq!(primary["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-a");

        let record = status::get("claude", "wsl:Ubuntu").expect("record");
        assert_eq!(record.provider_id.as_deref(), Some("a"));

        // 单向跟随模式下删除闲置旧卡后，状态记录里的过期 provider_id 应被清除。
        status::clear_provider_id("claude", "a");
        let cleared = status::get("claude", "wsl:Ubuntu").expect("record after clear");
        assert_eq!(cleared.provider_id, None);

        // 主环境入口也能用同一个接口。
        let report = activate(state, "claude", "windows", "b");
        assert_eq!(report.record.status, TargetStatus::Ok);
        let primary = read_json(&home.join(".claude").join("settings.json"));
        assert_eq!(primary["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");

        // 跟随环境的写前意图和首写备份在它自己的状态目录里，主环境的状态不受影响。
        let target_store = home
            .join(".cc-switch")
            .join("targets")
            .join("claude")
            .join("wsl-ubuntu");
        assert!(target_store
            .join("backups")
            .join("live-first-write")
            .exists());
        assert!(crate::mode::state::pending(
            &crate::live::engine::DeviceStore::for_device(),
            "claude"
        )
        .unwrap()
        .is_none());
    });
}

#[test]
#[serial]
fn failed_sync_keeps_last_success_and_retry_applies_windows_selection() {
    with_home(|state, home| {
        seed_claude(state);
        let wsl_dir = home.join("wsl").join(".claude");
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &wsl_dir));
        activate(state, "claude", "wsl:Ubuntu", "a");

        write(&wsl_dir.join("settings.json"), "{ broken");
        let report = activate(state, "claude", "wsl:Ubuntu", "b");
        assert_eq!(report.record.status, TargetStatus::Error);
        assert_eq!(report.record.reason.as_deref(), Some("write_failed"));
        assert_eq!(
            fs::read_to_string(wsl_dir.join("settings.json")).unwrap(),
            "{ broken",
            "broken file left as is"
        );
        let record = status::get("claude", "wsl:Ubuntu").unwrap();
        assert_eq!(record.provider_id.as_deref(), Some("a"), "not switched");

        // 修好之后重试：追上 Windows 当前选择，不能恢复上次成功同步的旧供应商。
        write(&wsl_dir.join("settings.json"), "{}");
        let retried =
            service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).expect("retry");
        assert!(retried.primary.is_none());
        assert_eq!(retried.targets[0].record.status, TargetStatus::Ok);
        let follower = read_json(&wsl_dir.join("settings.json"));
        assert_eq!(follower["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");

        // 编辑正在用的那家：只重写用它的环境。
        let mut edited = claude("b", "https://b2.example/api", "sk-b2");
        edited.name = "B".into();
        state.db.save_provider(&AppType::Claude, &edited).unwrap();
        sync::after_provider_edit(state, &AppType::Claude, Some("b"));
        let follower = read_json(&wsl_dir.join("settings.json"));
        assert_eq!(follower["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b2");
    });
}

#[test]
#[serial]
fn managed_login_cards_cannot_be_enabled_in_wsl() {
    with_home(|state, home| {
        seed_claude(state);
        let mut official = Provider::with_id(
            "official".into(),
            "Claude Official".into(),
            json!({ "env": {} }),
            None,
        );
        official.category = Some("official".into());
        official.meta = Some(crate::provider::ProviderMeta {
            auth_binding: Some(crate::provider::AuthBinding {
                source: crate::provider::AuthBindingSource::ManagedAccount,
                auth_provider: Some("claude_official".into()),
                account_id: Some("acct-1".into()),
            }),
            ..Default::default()
        });
        assert!(sync::is_managed_login(&AppType::Claude, &official));
        state.db.save_provider(&AppType::Claude, &official).unwrap();

        let wsl_dir = home.join("wsl").join(".claude");
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &wsl_dir));
        activate(state, "claude", "wsl:Ubuntu", "a");
        let before = fs::read_to_string(wsl_dir.join("settings.json")).unwrap();

        state
            .db
            .set_current_provider(&AppType::Claude, "official")
            .unwrap();
        crate::settings::set_current_provider(&AppType::Claude, Some("official")).unwrap();
        let synced = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert_eq!(synced.targets[0].record.status, TargetStatus::Skipped);
        assert_eq!(
            synced.targets[0].record.reason.as_deref(),
            Some("managed_login")
        );
        assert_eq!(
            fs::read_to_string(wsl_dir.join("settings.json")).unwrap(),
            before
        );
        assert_eq!(
            status::get("claude", "wsl:Ubuntu")
                .unwrap()
                .provider_id
                .as_deref(),
            Some("a")
        );
    });
}

#[test]
#[serial]
fn shared_sync_failures_stay_visible_until_the_failed_content_is_retried() {
    with_home(|state, home| {
        seed_claude(state);
        state
            .db
            .save_mcp_server(&McpServer {
                id: "portable".into(),
                name: "portable".into(),
                server: json!({ "command": "npx", "args": ["-y", "portable-mcp"] }),
                apps: McpApps {
                    claude: true,
                    ..Default::default()
                },
                description: None,
                homepage: None,
                docs: None,
                tags: Vec::new(),
            })
            .unwrap();
        let wsl_dir = home.join("wsl").join(".claude");
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &wsl_dir));
        activate(state, "claude", "wsl:Ubuntu", "a");
        let mcp_path = wsl_dir.join(".claude.json");
        if mcp_path.exists() {
            fs::remove_file(&mcp_path).unwrap();
        }
        fs::create_dir_all(&mcp_path).unwrap();

        let reports = sync::after_change(state, &AppType::Claude, SyncKind::Mcp);
        assert_eq!(reports[0].record.status, TargetStatus::Partial);
        assert_eq!(reports[0].record.provider_id.as_deref(), Some("a"));
        assert!(reports[0]
            .record
            .warnings
            .iter()
            .any(|w| w.starts_with("mcp_failed:")));

        // 成功同步提示词不能清除尚未补写的 MCP 错误。
        let reports = sync::after_change(state, &AppType::Claude, SyncKind::Prompt);
        assert_eq!(reports[0].record.status, TargetStatus::Partial);
        assert!(reports[0]
            .record
            .warnings
            .iter()
            .any(|w| w.starts_with("mcp_failed:")));

        fs::remove_dir(&mcp_path).unwrap();
        let retried = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert_eq!(retried.targets[0].record.status, TargetStatus::Ok);
        assert!(!retried.targets[0]
            .record
            .warnings
            .iter()
            .any(|w| super::status::is_sync_failure(w)));
    });
}

#[test]
#[serial]
fn codex_follower_keeps_its_own_login_when_switching_to_a_key() {
    with_home(|state, home| {
        let codex = |id: &str, base: &str, key: &str| {
            Provider::with_id(
                id.into(),
                id.into(),
                json!({
                    "auth": { "OPENAI_API_KEY": key },
                    "config": format!(
                        "model_provider = \"custom\"\nmodel = \"gpt-5\"\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"{base}\"\nwire_api = \"responses\"\n"
                    )
                }),
                None,
            )
        };
        state
            .db
            .save_provider(&AppType::Codex, &codex("a", "https://a.example/v1", "sk-a"))
            .unwrap();
        state
            .db
            .save_provider(&AppType::Codex, &codex("b", "https://b.example/v1", "sk-b"))
            .unwrap();
        ProviderService::switch(state, AppType::Codex, "a").expect("initial");

        let wsl_dir = home.join("wsl").join(".codex");
        let login = json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": { "id_token": "id", "access_token": "at", "refresh_token": "rt", "account_id": "acct" },
            "last_refresh": "2026-11-01T00:00:00Z"
        });
        write(&wsl_dir.join("auth.json"), &login.to_string());
        write(
            &wsl_dir.join("config.toml"),
            "model = \"gpt-5\"\n[profiles.mine]\nmodel = \"o3\"\n",
        );
        set_targets(&AppType::Codex, windows_plus_wsl("Ubuntu", &wsl_dir));

        let report = activate(state, "codex", "wsl:Ubuntu", "b");
        assert_eq!(report.record.status, TargetStatus::Ok, "{report:?}");
        let config = fs::read_to_string(wsl_dir.join("config.toml")).unwrap();
        assert!(config.contains("https://b.example/v1"), "{config}");
        assert!(
            config.contains("[profiles.mine]"),
            "unmanaged table kept: {config}"
        );
        let auth = read_json(&wsl_dir.join("auth.json"));
        assert_eq!(
            auth["tokens"]["refresh_token"], "rt",
            "WSL login kept: {auth}"
        );
    });
}

#[test]
#[serial]
fn gemini_and_opencode_followers_are_written() {
    with_home(|state, home| {
        let gemini = |id: &str, key: &str| {
            Provider::with_id(
                id.into(),
                id.into(),
                json!({ "env": { "GEMINI_API_KEY": key, "GOOGLE_GEMINI_BASE_URL": "https://g.example", "GEMINI_MODEL": "gemini-3" }, "config": {} }),
                None,
            )
        };
        state
            .db
            .save_provider(&AppType::Gemini, &gemini("a", "ga"))
            .unwrap();
        state
            .db
            .save_provider(&AppType::Gemini, &gemini("b", "gb"))
            .unwrap();
        ProviderService::switch(state, AppType::Gemini, "a").expect("initial");
        let gemini_dir = home.join("wsl").join(".gemini");
        set_targets(&AppType::Gemini, windows_plus_wsl("Ubuntu", &gemini_dir));
        let report = activate(state, "gemini", "wsl:Ubuntu", "b");
        assert_eq!(report.record.status, TargetStatus::Ok);
        let env = fs::read_to_string(gemini_dir.join(".env")).unwrap();
        assert!(env.contains("GEMINI_API_KEY=gb"), "{env}");

        let opencode_dir = home.join("wsl").join(".config").join("opencode");
        set_targets(
            &AppType::OpenCode,
            windows_plus_wsl("Ubuntu", &opencode_dir),
        );
        let provider = Provider::with_id(
            "relay".into(),
            "Relay".into(),
            json!({
                "npm": "@ai-sdk/openai-compatible",
                "options": { "baseURL": "https://relay.example/v1", "apiKey": "sk-r" },
                "models": { "m1": { "name": "M1" } }
            }),
            None,
        );
        ProviderService::add(state, AppType::OpenCode, provider, true).expect("add");
        sync::after_provider_edit(state, &AppType::OpenCode, Some("relay"));
        let config = read_json(&opencode_dir.join("opencode.json"));
        assert_eq!(
            config["provider"]["relay"]["options"]["baseURL"],
            "https://relay.example/v1"
        );
        assert_eq!(
            status::get("opencode", "wsl:Ubuntu").unwrap().status,
            TargetStatus::Ok
        );
    });
}

#[test]
#[serial]
fn wsl_followers_skip_windows_only_mcp_commands() {
    with_home(|state, home| {
        seed_claude(state);
        let apps = McpApps {
            claude: true,
            ..Default::default()
        };
        for (id, spec) in [
            (
                "portable",
                json!({ "command": "npx", "args": ["-y", "@scope/server"] }),
            ),
            ("win-only", json!({ "command": "C:\\tools\\mcp.exe" })),
        ] {
            state
                .db
                .save_mcp_server(&McpServer {
                    id: id.into(),
                    name: id.into(),
                    server: spec,
                    apps: apps.clone(),
                    description: None,
                    homepage: None,
                    docs: None,
                    tags: Vec::new(),
                })
                .unwrap();
        }
        let wsl_dir = home.join("wsl").join(".claude");
        fs::create_dir_all(&wsl_dir).unwrap();
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &wsl_dir));
        let reports = sync::sync_followers(state, &AppType::Claude, None, SyncKind::Full);
        // 新目标直接跟随 Windows，无须单独选择供应商；不可移植 MCP 明示跳过。
        assert_eq!(reports[0].record.status, TargetStatus::Ok, "{reports:?}");
        assert_eq!(reports[0].record.provider_id.as_deref(), Some("a"));
        assert!(reports[0]
            .record
            .warnings
            .contains(&"mcp_skipped_windows_only:win-only".to_string()));
        let mcp = read_json(&wsl_dir.join(".claude.json"));
        assert!(mcp["mcpServers"].get("portable").is_some(), "{mcp}");
        assert!(mcp["mcpServers"].get("win-only").is_none(), "{mcp}");

        // 若 WSL 里原本已有同名的原生 Linux MCP，删除/关闭 Windows 专用 MCP 时不能误删 WSL 的条目。
        let mut wsl_claude_json = mcp;
        wsl_claude_json["mcpServers"]["win-only"] =
            json!({ "command": "/usr/local/bin/linux-mcp" });
        write(&wsl_dir.join(".claude.json"), &wsl_claude_json.to_string());
        sync::remove_mcp_for_followers(&AppType::Claude, "win-only", true);
        let after_skip = read_json(&wsl_dir.join(".claude.json"));
        assert!(
            after_skip["mcpServers"].get("win-only").is_some(),
            "native WSL MCP with the same id must survive Windows-only removal: {after_skip}"
        );
        sync::remove_mcp_for_followers(&AppType::Claude, "portable", false);
        let after_remove = read_json(&wsl_dir.join(".claude.json"));
        assert!(
            after_remove["mcpServers"].get("portable").is_none(),
            "portable MCP removal should still remove from WSL: {after_remove}"
        );
    });
}

#[test]
#[serial]
fn conflicts_are_reported_and_import_deduplicates() {
    with_home(|state, home| {
        seed_claude(state);
        let wsl_dir = home.join("wsl").join(".claude");
        write(
            &wsl_dir.join("settings.json"),
            r#"{ "env": { "ANTHROPIC_BASE_URL": "https://other.example/v1", "ANTHROPIC_AUTH_TOKEN": "sk-other" } }"#,
        );
        let spec = super::model::TargetSpec {
            id: TargetId::Wsl("Ubuntu".into()),
            enabled: true,
            route: false,
            dir: Some(wsl_dir.to_string_lossy().into_owned()),
        };
        let conflict = sync::inspect_target(state, &AppType::Claude, &spec, Some(wsl_dir.clone()))
            .unwrap()
            .expect("conflict");
        assert_eq!(conflict.existing_host.as_deref(), Some("other.example"));
        assert_eq!(conflict.existing_provider_id, None);
        assert_eq!(conflict.incoming_provider_id.as_deref(), Some("a"));
        let serialized = serde_json::to_string(&conflict).unwrap();
        assert!(
            !serialized.contains("sk-other"),
            "no credentials: {serialized}"
        );

        let first = sync::import_target(state, &AppType::Claude, &spec, Some(wsl_dir.clone()))
            .unwrap()
            .expect("imported");
        let second = sync::import_target(state, &AppType::Claude, &spec, Some(wsl_dir.clone()))
            .unwrap()
            .expect("matched");
        assert_eq!(first, second, "import deduplicates");
        let imported = state
            .db
            .get_provider_by_id(&first, &AppType::Claude)
            .unwrap()
            .unwrap();
        assert_eq!(
            imported.meta.unwrap().imported_from_target.as_deref(),
            Some("wsl:Ubuntu")
        );
        let conflict = sync::inspect_target(state, &AppType::Claude, &spec, Some(wsl_dir.clone()))
            .unwrap()
            .expect("still a conflict");
        assert_eq!(
            conflict.existing_provider_id.as_deref(),
            Some(first.as_str())
        );

        // 目标里就是当前这家：没有冲突。
        write(
            &wsl_dir.join("settings.json"),
            r#"{ "env": { "ANTHROPIC_BASE_URL": "https://a.example/api", "ANTHROPIC_AUTH_TOKEN": "sk-a" } }"#,
        );
        assert_eq!(
            sync::import_target(state, &AppType::Claude, &spec, Some(wsl_dir.clone()))
                .unwrap()
                .as_deref(),
            Some("a")
        );
        let shared = state
            .db
            .get_provider_by_id("a", &AppType::Claude)
            .unwrap()
            .unwrap();
        assert!(shared
            .meta
            .as_ref()
            .and_then(|meta| meta.imported_from_target.as_ref())
            .is_none());
        assert!(
            sync::inspect_target(state, &AppType::Claude, &spec, Some(wsl_dir))
                .unwrap()
                .is_none()
        );
    });
}

fn path_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
#[serial]
fn save_flow_resolves_conflicts_and_requires_windows_as_source() {
    with_home(|state, home| {
        seed_claude(state);
        let ubuntu: PathBuf = home.join("ubuntu").join(".claude");
        let debian: PathBuf = home.join("debian").join(".claude");
        let foreign = r#"{ "env": { "ANTHROPIC_BASE_URL": "https://other.example", "ANTHROPIC_AUTH_TOKEN": "sk-o" }, "includeCoAuthoredBy": false }"#;
        write(&ubuntu.join("settings.json"), foreign);
        write(&debian.join("settings.json"), foreign);

        let mut draft = windows_plus_wsl("Ubuntu", &ubuntu);
        draft.wsl.push(WslTarget {
            distro: "Debian".into(),
            enabled: false,
            route: false,
            dir: Some(path_of(&debian)),
        });

        // 1. 有冲突、没给处理方式：什么都不保存。
        let result = service::save(state, "claude", draft.clone(), BTreeMap::new()).unwrap();
        assert!(!result.saved);
        assert!(result.needs_resolution);
        assert_eq!(result.inspect.conflicts.len(), 1);
        assert!(crate::settings::get_settings().app_targets.is_none());

        // 2. 暂不写入：保存目标，标待同步，文件不动。
        let resolutions = BTreeMap::from([("wsl:Ubuntu".to_string(), Resolution::Defer)]);
        let result = service::save(state, "claude", draft.clone(), resolutions).unwrap();
        assert!(result.saved, "{result:?}");
        assert_eq!(result.targets[0].record.status, TargetStatus::Deferred);
        assert_eq!(
            result.targets[0].record.reason.as_deref(),
            Some("user_deferred")
        );
        assert_eq!(
            fs::read_to_string(ubuntu.join("settings.json")).unwrap(),
            foreign
        );

        // 3. 只改未勾选目标的目录：保存草稿，不触发写入。
        let mut only_disabled = draft.clone();
        let moved = home.join("debian2").join(".claude");
        only_disabled.wsl[1].dir = Some(path_of(&moved));
        let result =
            service::save(state, "claude", only_disabled.clone(), BTreeMap::new()).unwrap();
        assert!(result.saved);
        assert!(
            result.primary.is_none() && result.targets.is_empty(),
            "{result:?}"
        );

        // 4. 新勾选 Debian 并备份后同步：只更新托管字段。
        let mut with_debian = only_disabled.clone();
        with_debian.wsl[1].dir = Some(path_of(&debian));
        with_debian.wsl[1].enabled = true;
        let resolutions = BTreeMap::from([("wsl:Debian".to_string(), Resolution::Overwrite)]);
        let result = service::save(state, "claude", with_debian.clone(), resolutions).unwrap();
        assert!(result.saved, "{result:?}");
        assert_eq!(result.targets[0].target, "wsl:Debian");
        assert_eq!(result.targets[0].record.status, TargetStatus::Ok);
        let written = read_json(&debian.join("settings.json"));
        assert_eq!(written["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-a");
        assert_eq!(written["includeCoAuthoredBy"], false);
        let backups = home
            .join(".cc-switch")
            .join("targets")
            .join("claude")
            .join("wsl-debian")
            .join("backups");
        let backup_dirs: Vec<_> = fs::read_dir(&backups)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name() != "live-first-write")
            .collect();
        assert_eq!(backup_dirs.len(), 1);
        assert_eq!(
            fs::read_to_string(backup_dirs[0].path().join("settings.json")).unwrap(),
            foreign
        );

        // 5. Windows 是固定源；不得切到 WSL 主环境或反向导入 WSL 配置。
        let before = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
        let mut ubuntu_primary = with_debian.clone();
        ubuntu_primary.windows.enabled = false;
        let result = service::save(state, "claude", ubuntu_primary, BTreeMap::new()).unwrap();
        assert!(!result.saved);
        assert!(result
            .inspect
            .errors
            .iter()
            .any(|e| e.code == "windowsPrimaryRequired"));
        let resolutions = BTreeMap::from([("wsl:Ubuntu".to_string(), Resolution::Import)]);
        assert!(service::save(state, "claude", with_debian.clone(), resolutions).is_err());
        assert_eq!(
            fs::read_to_string(home.join(".claude/settings.json")).unwrap(),
            before
        );
        assert_eq!(
            fs::read_to_string(ubuntu.join("settings.json")).unwrap(),
            foreign
        );
        assert_eq!(sync::app_config(&AppType::Claude).0.primary, "windows");

        // 6. 取消最后一个目标：校验拒绝，设置不变。
        let mut none = with_debian;
        none.windows.enabled = false;
        none.wsl.iter_mut().for_each(|t| t.enabled = false);
        let result = service::save(state, "claude", none, BTreeMap::new()).unwrap();
        assert!(!result.saved);
        assert!(result.inspect.errors.iter().any(|e| e.code == "noTarget"));
    });
}

#[test]
#[serial]
fn external_changes_are_detected_without_overwriting() {
    with_home(|state, home| {
        seed_claude(state);
        let wsl_dir = home.join("wsl").join(".claude");
        let config = windows_plus_wsl("Ubuntu", &wsl_dir);
        set_targets(&AppType::Claude, config.clone());
        activate(state, "claude", "wsl:Ubuntu", "b");

        write(
            &wsl_dir.join("settings.json"),
            r#"{ "env": { "ANTHROPIC_BASE_URL": "https://hand-edited.example", "ANTHROPIC_AUTH_TOKEN": "sk-b" } }"#,
        );
        sync::refresh_external(&AppType::Claude, &config, false, &|_| true);
        let record = status::get("claude", "wsl:Ubuntu").unwrap();
        assert_eq!(record.status, TargetStatus::External);
        assert_eq!(
            read_json(&wsl_dir.join("settings.json"))["env"]["ANTHROPIC_BASE_URL"],
            "https://hand-edited.example",
            "detection does not write"
        );

        // 立即同步：按当前选择写回托管字段。
        let synced = service::sync_now(state, "claude", None).unwrap();
        assert_eq!(synced.targets[0].record.status, TargetStatus::Ok);
        assert_eq!(
            read_json(&wsl_dir.join("settings.json"))["env"]["ANTHROPIC_BASE_URL"],
            "https://b.example/api"
        );
    });
}

#[test]
#[serial]
fn cancelled_targets_are_never_written() {
    with_home(|state, home| {
        seed_claude(state);
        let wsl_dir = home.join("wsl").join(".claude");
        let mut config = windows_plus_wsl("Ubuntu", &wsl_dir);
        config.wsl[0].enabled = false;
        set_targets(&AppType::Claude, config);
        let synced = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert!(synced.targets.is_empty());
        ProviderService::switch(state, AppType::Claude, "b").expect("switch");
        assert!(!wsl_dir.join("settings.json").exists());
    });
}

#[test]
#[serial]
fn legacy_single_directory_is_unchanged_without_saved_targets() {
    with_home(|state, home| {
        seed_claude(state);
        let legacy = home.join("custom").join(".claude");
        let mut settings = crate::settings::get_settings();
        settings.claude_config_dir = Some(path_of(&legacy));
        crate::settings::update_settings(settings).unwrap();

        let result = ProviderService::switch(state, AppType::Claude, "b").expect("switch");
        assert!(result.targets.is_empty());
        let written = read_json(&legacy.join("settings.json"));
        assert_eq!(written["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");
        assert!(!sync::has_followers(&AppType::Claude));
        assert!(
            crate::settings::get_settings().app_targets.is_none(),
            "no write on read"
        );
    });
}

#[test]
#[serial]
fn wsl_targets_share_windows_route_and_restore_windows_direct_provider() {
    with_home(|state, home| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(
            state
                .db
                .update_global_proxy_config(crate::proxy::types::GlobalProxyConfig {
                    proxy_enabled: false,
                    listen_address: "127.0.0.1".to_string(),
                    listen_port: 0,
                    enable_logging: true,
                }),
        )
        .unwrap();
        seed_claude(state);
        let wsl_dir = home.join("wsl").join(".claude");
        let config = windows_plus_wsl("Ubuntu", &wsl_dir);
        set_targets(&AppType::Claude, config);
        crate::settings::set_proxy_wsl_client_host("Ubuntu", "172.24.0.1").unwrap();
        activate(state, "claude", "wsl:Ubuntu", "b");

        // 直连时不写代理；开启 Windows 路由后，即使旧 route 标记为 false 也自动接入。
        assert!(sync::sync_follower_routes(state, &AppType::Claude, false).is_empty());

        rt.block_on(crate::mode::controller::enter(
            state,
            &AppType::Claude,
            false,
        ))
        .expect("enter");
        let reports = sync::sync_follower_routes(state, &AppType::Claude, false);
        assert_eq!(reports.len(), 1, "{reports:?}");
        assert_eq!(reports[0].record.status, TargetStatus::Ok, "{reports:?}");
        assert!(reports[0].record.routed);
        assert!(reports[0]
            .record
            .warnings
            .contains(&"listen_loopback".to_string()));
        let follower = read_json(&wsl_dir.join("settings.json"));
        let base = follower["env"]["ANTHROPIC_BASE_URL"].as_str().unwrap();
        assert!(base.starts_with("http://172.24.0.1:"), "{base}");
        let primary = read_json(&home.join(".claude").join("settings.json"));
        assert!(primary["env"]["ANTHROPIC_BASE_URL"]
            .as_str()
            .unwrap()
            .starts_with("http://127.0.0.1:"));
        assert!(sync::follower_routed(
            &AppType::Claude,
            &TargetId::Wsl("Ubuntu".into())
        ));
        // 跟随环境的模式不改应用级的路由开关。
        assert!(state.db.get_proxy_flags_sync(&AppType::Claude).0);

        // 目标旧 route 标志不控制接入；所有启用的 WSL 共用 Windows 路由。
        let follower = read_json(&wsl_dir.join("settings.json"));
        assert_eq!(
            follower["env"]["ANTHROPIC_BASE_URL"].as_str().unwrap(),
            base
        );

        // 应用退出路由后，两边都恢复 Windows 当前的直连供应商。
        rt.block_on(crate::mode::controller::exit(state, &AppType::Claude))
            .expect("exit");
        sync::sync_follower_routes(state, &AppType::Claude, false);
        let follower = read_json(&wsl_dir.join("settings.json"));
        assert_eq!(follower["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");
        let primary = read_json(&home.join(".claude").join("settings.json"));
        assert_eq!(primary["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");
        assert!(!sync::follower_routed(
            &AppType::Claude,
            &TargetId::Wsl("Ubuntu".into())
        ));

        // 退出 CC Switch 时的分离：接着路由的环境也指回直连。
        rt.block_on(crate::mode::controller::enter(
            state,
            &AppType::Claude,
            false,
        ))
        .expect("enter again");
        sync::sync_follower_routes(state, &AppType::Claude, false);
        assert!(sync::follower_routed(
            &AppType::Claude,
            &TargetId::Wsl("Ubuntu".into())
        ));
        let reports = sync::sync_follower_routes(state, &AppType::Claude, true);
        assert!(!reports[0].record.routed, "{reports:?}");
        let follower = read_json(&wsl_dir.join("settings.json"));
        assert_eq!(follower["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");

        // 路由接入失败后重试，必须真正接上代理；失败时不能改成直连并报告成功。
        write(&wsl_dir.join("settings.json"), "{ broken");
        let retried = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert_eq!(retried.targets[0].record.status, TargetStatus::Error);
        assert_eq!(
            retried.targets[0].record.reason.as_deref(),
            Some("route_failed")
        );
        write(&wsl_dir.join("settings.json"), "{}");
        let retried = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert_eq!(retried.targets[0].record.status, TargetStatus::Ok);
        assert!(retried.targets[0].record.routed);
        let routed = fs::read_to_string(wsl_dir.join("settings.json")).unwrap();

        // 无法恢复直连时保留启用设置；修复后再次保存才允许取消管理。
        let (mut disabled, _) = sync::app_config(&AppType::Claude);
        disabled.wsl[0].enabled = false;
        write(&wsl_dir.join("settings.json"), "{ broken");
        let rejected = service::save(state, "claude", disabled.clone(), BTreeMap::new()).unwrap();
        assert!(!rejected.saved);
        assert!(rejected
            .targets
            .iter()
            .any(|r| r.record.status == TargetStatus::Error));
        assert!(sync::app_config(&AppType::Claude).0.wsl[0].enabled);
        write(&wsl_dir.join("settings.json"), &routed);
        let saved = service::save(state, "claude", disabled, BTreeMap::new()).unwrap();
        assert!(saved.saved, "{saved:?}");
        assert!(!sync::app_config(&AppType::Claude).0.wsl[0].enabled);
        assert!(!sync::follower_routed(
            &AppType::Claude,
            &TargetId::Wsl("Ubuntu".into())
        ));
        let follower = read_json(&wsl_dir.join("settings.json"));
        assert_eq!(
            follower["env"]["ANTHROPIC_BASE_URL"],
            "https://b.example/api"
        );
        assert_eq!(follower["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");

        rt.block_on(crate::mode::controller::exit(state, &AppType::Claude))
            .expect("exit");
        // 后台跟随同步线程可能还在跑：等它们落定再结束（临时目录随后删除）。
        std::thread::sleep(std::time::Duration::from_millis(300));
    });
}

#[test]
#[serial]
fn shared_route_detaches_without_copying_windows_managed_credentials() {
    with_home(|state, home| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(
            state
                .db
                .update_global_proxy_config(crate::proxy::types::GlobalProxyConfig {
                    proxy_enabled: false,
                    listen_address: "127.0.0.1".into(),
                    listen_port: 0,
                    enable_logging: true,
                }),
        )
        .unwrap();
        seed_claude(state);
        let mut managed =
            Provider::with_id("managed".into(), "Managed".into(), json!({"env": {}}), None);
        managed.category = Some("official".into());
        managed.meta = Some(crate::provider::ProviderMeta {
            auth_binding: Some(crate::provider::AuthBinding {
                source: crate::provider::AuthBindingSource::ManagedAccount,
                auth_provider: Some("claude_official".into()),
                account_id: Some("windows-account".into()),
            }),
            ..Default::default()
        });
        state.db.save_provider(&AppType::Claude, &managed).unwrap();
        let wsl_dir = home.join("wsl/.claude");
        write(&wsl_dir.join(".credentials.json"), "native WSL login");
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &wsl_dir));
        crate::settings::set_proxy_wsl_client_host("Ubuntu", "172.24.0.1").unwrap();
        activate(state, "claude", "wsl:Ubuntu", "a");
        rt.block_on(crate::mode::controller::enter(
            state,
            &AppType::Claude,
            false,
        ))
        .unwrap();
        sync::sync_follower_routes(state, &AppType::Claude, false);
        // 模拟 Windows 直连指针为托管账号，当前路由仍为 API Key 供应商。
        state
            .db
            .set_current_provider(&AppType::Claude, "managed")
            .unwrap();
        crate::settings::set_current_provider(&AppType::Claude, Some("managed")).unwrap();
        let reports = sync::sync_follower_routes(state, &AppType::Claude, true);
        assert_eq!(reports[0].record.status, TargetStatus::Ok, "{reports:?}");
        assert!(!reports[0].record.routed);
        let follower = read_json(&wsl_dir.join("settings.json"));
        assert!(
            follower["env"].get("ANTHROPIC_BASE_URL").is_none(),
            "{follower}"
        );
        assert_eq!(
            fs::read_to_string(wsl_dir.join(".credentials.json")).unwrap(),
            "native WSL login"
        );
        state
            .db
            .set_current_provider(&AppType::Claude, "a")
            .unwrap();
        crate::settings::set_current_provider(&AppType::Claude, Some("a")).unwrap();
        rt.block_on(crate::mode::controller::exit(state, &AppType::Claude))
            .unwrap();
        sync::sync_follower_routes(state, &AppType::Claude, true);
    });
}

#[test]
#[serial]
fn moving_the_primary_directory_restores_the_old_directory_and_reattaches_the_new_one() {
    with_home(|state, home| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(
            state
                .db
                .update_global_proxy_config(crate::proxy::types::GlobalProxyConfig {
                    proxy_enabled: false,
                    listen_address: "127.0.0.1".to_string(),
                    listen_port: 0,
                    enable_logging: true,
                }),
        )
        .unwrap();
        seed_claude(state);
        let mut config = windows_plus_wsl("Ubuntu", &home.join("wsl").join(".claude"));
        config.wsl[0].enabled = false;
        set_targets(&AppType::Claude, config.clone());
        rt.block_on(crate::mode::controller::enter(
            state,
            &AppType::Claude,
            false,
        ))
        .unwrap();
        let old_dir = home.join(".claude");
        let new_dir = home.join("moved").join(".claude");
        config.windows.dir = Some(path_of(&new_dir));
        let saved = service::save(state, "claude", config, BTreeMap::new()).unwrap();
        assert!(saved.saved, "{saved:?}");
        assert_eq!(saved.primary.unwrap().record.status, TargetStatus::Ok);
        assert_eq!(
            read_json(&old_dir.join("settings.json"))["env"]["ANTHROPIC_AUTH_TOKEN"],
            "sk-a"
        );
        assert_eq!(
            read_json(&new_dir.join("settings.json"))["env"]["ANTHROPIC_AUTH_TOKEN"],
            crate::live::project::claude::PROXY_TOKEN_PLACEHOLDER
        );
        assert!(crate::mode::current::mode_state(&AppType::Claude).attached);
        rt.block_on(crate::mode::controller::exit(state, &AppType::Claude))
            .unwrap();
        assert_eq!(
            read_json(&new_dir.join("settings.json"))["env"]["ANTHROPIC_AUTH_TOKEN"],
            "sk-a"
        );
    });
}

#[test]
fn client_hosts_are_validated() {
    assert_eq!(
        service::validate_client_host(" 172.24.0.1 ").unwrap(),
        "172.24.0.1"
    );
    assert_eq!(
        service::validate_client_host("[fe80::1]").unwrap(),
        "fe80::1"
    );
    assert_eq!(
        service::validate_client_host("win-host.local").unwrap(),
        "win-host.local"
    );
    assert_eq!(service::validate_client_host("").unwrap(), "");
    for bad in ["0.0.0.0", "::", "http://x", "x:8080", "a/b", "-bad", "a..b"] {
        assert!(service::validate_client_host(bad).is_err(), "{bad}");
    }
    let mut env = super::model::LinuxEnv {
        gateway: Some("172.24.0.1".into()),
        networking_mode: Some("nat".into()),
        ..Default::default()
    };
    assert_eq!(
        sync::detected_client_host(&env).as_deref(),
        Some("172.24.0.1")
    );
    env.networking_mode = Some("mirrored".into());
    assert_eq!(
        sync::detected_client_host(&env).as_deref(),
        Some("127.0.0.1")
    );
}

#[test]
#[serial]
fn codex_wsl_target_joins_the_route_with_its_own_host() {
    with_home(|state, home| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(
            state
                .db
                .update_global_proxy_config(crate::proxy::types::GlobalProxyConfig {
                    proxy_enabled: false,
                    listen_address: "127.0.0.1".to_string(),
                    listen_port: 0,
                    enable_logging: true,
                }),
        )
        .unwrap();
        let codex = |id: &str, base: &str, key: &str| {
            Provider::with_id(
                id.into(),
                id.into(),
                json!({
                    "auth": { "OPENAI_API_KEY": key },
                    "config": format!(
                        "model_provider = \"custom\"\nmodel = \"gpt-5\"\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"{base}\"\nwire_api = \"responses\"\n"
                    )
                }),
                None,
            )
        };
        state
            .db
            .save_provider(&AppType::Codex, &codex("a", "https://a.example/v1", "sk-a"))
            .unwrap();
        state
            .db
            .save_provider(&AppType::Codex, &codex("b", "https://b.example/v1", "sk-b"))
            .unwrap();
        ProviderService::switch(state, AppType::Codex, "a").expect("initial");
        let wsl_dir = home.join("wsl").join(".codex");
        let mut config = windows_plus_wsl("Ubuntu", &wsl_dir);
        config.wsl[0].route = true;
        set_targets(&AppType::Codex, config);
        crate::settings::set_proxy_wsl_client_host("Ubuntu", "172.24.0.1").unwrap();
        activate(state, "codex", "wsl:Ubuntu", "b");

        rt.block_on(crate::mode::controller::enter(
            state,
            &AppType::Codex,
            false,
        ))
        .expect("enter");
        let reports = sync::sync_follower_routes(state, &AppType::Codex, false);
        assert_eq!(reports[0].record.status, TargetStatus::Ok, "{reports:?}");
        let text = fs::read_to_string(wsl_dir.join("config.toml")).unwrap();
        assert!(text.contains("http://172.24.0.1:"), "{text}");
        assert!(!text.contains("https://b.example/v1"), "{text}");

        rt.block_on(crate::mode::controller::exit(state, &AppType::Codex))
            .expect("exit");
        sync::sync_follower_routes(state, &AppType::Codex, false);
        let text = fs::read_to_string(wsl_dir.join("config.toml")).unwrap();
        assert!(
            text.contains("https://b.example/v1"),
            "own direct provider back: {text}"
        );
        assert!(!text.contains("172.24.0.1"), "{text}");
        std::thread::sleep(std::time::Duration::from_millis(300));
    });
}

#[test]
#[serial]
fn codex_official_card_uses_the_wsl_environments_own_login() {
    with_home(|state, home| {
        state
            .db
            .ensure_official_seed_by_id(crate::database::CODEX_OFFICIAL_PROVIDER_ID, AppType::Codex)
            .unwrap();
        let official_id = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
        let official = state
            .db
            .get_provider_by_id(official_id, &AppType::Codex)
            .unwrap()
            .unwrap();
        assert!(!sync::is_managed_login(&AppType::Codex, &official));
        let relay = Provider::with_id(
            "relay".into(),
            "Relay".into(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-r" },
                "config": "model_provider = \"custom\"\nmodel = \"gpt-5\"\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://r.example/v1\"\nwire_api = \"responses\"\n"
            }),
            None,
        );
        state.db.save_provider(&AppType::Codex, &relay).unwrap();
        ProviderService::switch(state, AppType::Codex, "relay").expect("initial");

        let wsl_dir = home.join("wsl").join(".codex");
        let login = json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": { "id_token": "id", "access_token": "at", "refresh_token": "rt", "account_id": "acct" },
            "last_refresh": "2026-11-01T00:00:00Z"
        });
        write(&wsl_dir.join("auth.json"), &login.to_string());
        set_targets(&AppType::Codex, windows_plus_wsl("Ubuntu", &wsl_dir));
        activate(state, "codex", "wsl:Ubuntu", "relay");
        let report = activate(state, "codex", "wsl:Ubuntu", official_id);
        assert_eq!(report.record.status, TargetStatus::Ok, "{report:?}");
        let config = fs::read_to_string(wsl_dir.join("config.toml")).unwrap();
        assert!(!config.contains("r.example"), "{config}");
        let auth = read_json(&wsl_dir.join("auth.json"));
        assert_eq!(auth["tokens"]["refresh_token"], "rt", "{auth}");
        // Windows 的选择也已变更，但 WSL 仍保留自己的原生登录。
        let main = fs::read_to_string(home.join(".codex").join("config.toml")).unwrap();
        assert!(!main.contains("r.example"), "{main}");
    });
}

#[test]
#[serial]
fn enabling_a_provider_in_a_new_wsl_environment_adds_it_and_backs_up_first() {
    with_home(|state, home| {
        seed_claude(state);
        let wsl_dir = home.join("wsl").join(".claude");
        let foreign = r#"{ "env": { "ANTHROPIC_BASE_URL": "https://own.example", "ANTHROPIC_AUTH_TOKEN": "sk-own" } }"#;
        write(&wsl_dir.join("settings.json"), foreign);
        let mut config = windows_plus_wsl("Ubuntu", &wsl_dir);
        config.wsl[0].enabled = false;
        set_targets(&AppType::Claude, config);
        assert!(!sync::has_followers(&AppType::Claude));

        let report = activate(state, "claude", "wsl:Ubuntu", "b");
        assert_eq!(report.record.status, TargetStatus::Ok, "{report:?}");
        assert!(sync::has_followers(&AppType::Claude));
        let written = read_json(&wsl_dir.join("settings.json"));
        assert_eq!(written["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");
        let backups = home
            .join(".cc-switch")
            .join("targets")
            .join("claude")
            .join("wsl-ubuntu")
            .join("backups");
        let saved: Vec<_> = fs::read_dir(&backups)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name() != "live-first-write")
            .collect();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            fs::read_to_string(saved[0].path().join("settings.json")).unwrap(),
            foreign
        );
        // WSL 使用 Windows 当前选择。
        let primary = read_json(&home.join(".claude").join("settings.json"));
        assert_eq!(primary["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-b");
    });
}

#[test]
#[serial]
fn disabling_wsl_sync_preserves_files() {
    with_home(|state, home| {
        seed_claude(state);
        let wsl_dir = home.join("wsl/.claude");
        let mut config = windows_plus_wsl("Ubuntu", &wsl_dir);
        set_targets(&AppType::Claude, config.clone());
        activate(state, "claude", "wsl:Ubuntu", "b");
        let before = fs::read_to_string(wsl_dir.join("settings.json")).unwrap();
        assert_eq!(
            fs::read_to_string(wsl_dir.join("settings.json")).unwrap(),
            before
        );

        config.wsl[0].enabled = false;
        let saved = service::save(state, "claude", config, BTreeMap::new()).unwrap();
        assert!(saved.saved, "{saved:?}");
        ProviderService::switch(state, AppType::Claude, "a").unwrap();
        assert!(sync::after_change(state, &AppType::Claude, SyncKind::Full).is_empty());
        assert_eq!(
            fs::read_to_string(wsl_dir.join("settings.json")).unwrap(),
            before
        );
    });
}

#[test]
#[serial]
fn follower_claude_write_does_not_cancel_primary_tombstone_sweep() {
    with_home(|state, home| {
        crate::services::provider::claude_direct::settle_tombstones();
        seed_claude(state);
        let official = Provider::with_id("official".into(), "Official".into(), json!({}), None);
        state.db.save_provider(&AppType::Claude, &official).unwrap();
        let wsl_dir = home.join("wsl").join(".claude");
        write(
            &wsl_dir.join("settings.json"),
            r#"{ "permissions": { "allow": ["Bash(ls)"] } }"#,
        );
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &wsl_dir));

        let prev_a = state
            .db
            .get_provider_by_id("a", &AppType::Claude)
            .unwrap()
            .unwrap();
        crate::services::provider::claude_direct::switch_to(
            state.db.as_ref(),
            Some(&prev_a),
            &official,
        )
        .unwrap();
        let primary_mid = read_json(&home.join(".claude").join("settings.json"));
        assert_eq!(
            primary_mid["env"]["ANTHROPIC_AUTH_TOKEN"], "",
            "{primary_mid}"
        );

        // 只同步跟随目标，不再次切换主环境，不能取消它已排队的 tombstone 清理。
        let report = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()]))
            .unwrap()
            .targets
            .remove(0);
        assert_eq!(report.record.status, TargetStatus::Ok);
        assert!(read_json(&wsl_dir.join("settings.json"))["env"]
            .get("ANTHROPIC_AUTH_TOKEN")
            .is_none());

        crate::services::provider::claude_direct::settle_tombstones();
        let primary_after = read_json(&home.join(".claude").join("settings.json"));
        assert!(
            primary_after["env"].get("ANTHROPIC_AUTH_TOKEN").is_none(),
            "{primary_after}"
        );
        assert!(
            primary_after["env"].get("ANTHROPIC_BASE_URL").is_none(),
            "{primary_after}"
        );
    });
}

#[test]
#[serial]
fn status_keys_mark_and_with_sync_warnings_behave_consistently() {
    with_home(|_, _| {
        status::set(
            "claude",
            "wsl:Ubuntu",
            super::status::TargetRecord {
                provider_id: Some("a".into()),
                fingerprint: Some("fp-1".into()),
                ..super::status::TargetRecord::new(TargetStatus::Ok)
            },
        );
        assert_eq!(
            status::get("claude", "wsl:ubuntu")
                .and_then(|r| r.fingerprint)
                .as_deref(),
            Some("fp-1")
        );

        // 指纹不匹配或预期状态不匹配时不覆盖并发新结果
        status::mark(
            "claude",
            "wsl:ubuntu",
            "wrong-fp",
            TargetStatus::Ok,
            TargetStatus::External,
            Some("managed_fields_changed"),
        );
        assert_eq!(
            status::get("claude", "wsl:Ubuntu").unwrap().status,
            TargetStatus::Ok
        );

        status::mark(
            "claude",
            "wsl:ubuntu",
            "fp-1",
            TargetStatus::Ok,
            TargetStatus::External,
            Some("managed_fields_changed"),
        );
        assert_eq!(
            status::get("claude", "wsl:Ubuntu").unwrap().status,
            TargetStatus::External
        );

        // OpenCode 累加式场景（provider_id 为 None 但 fingerprint 为 Some）：Partial 清掉告警后恢复 Ok
        let partial_opencode = super::status::TargetRecord {
            provider_id: None,
            fingerprint: Some("opencode-fp".into()),
            ..super::status::TargetRecord::new(TargetStatus::Partial)
        }
        .with_sync_warnings(vec!["mcp_failed:boom".into()]);
        assert_eq!(partial_opencode.status, TargetStatus::Partial);
        let recovered = partial_opencode.with_sync_warnings(Vec::new());
        assert_eq!(recovered.status, TargetStatus::Ok);
    });
}

#[test]
#[serial]
fn inspect_and_import_ignore_proxy_placeholder_targets() {
    with_home(|state, home| {
        seed_claude(state);
        let wsl_dir = home.join("wsl").join(".claude");
        let _ = crate::proxy::types::ProxyConfig::default();
        // 写入代理占位配置（http://127.0.0.1:15721 + PROXY_MANAGED）
        write(
            &wsl_dir.join("settings.json"),
            r#"{ "env": { "ANTHROPIC_BASE_URL": "http://127.0.0.1:15721", "ANTHROPIC_AUTH_TOKEN": "PROXY_MANAGED" } }"#,
        );
        let spec = super::model::TargetSpec {
            id: TargetId::Wsl("Ubuntu".into()),
            enabled: true,
            route: true,
            dir: Some(wsl_dir.to_string_lossy().into_owned()),
        };
        assert!(
            sync::inspect_target(state, &AppType::Claude, &spec, Some(wsl_dir.clone()))
                .unwrap()
                .is_none()
        );
        assert!(
            sync::import_target(state, &AppType::Claude, &spec, Some(wsl_dir))
                .unwrap()
                .is_none()
        );
    });
}

#[test]
#[serial]
fn primary_client_host_follows_wsl_primary_without_affecting_windows_apps() {
    with_home(|_, home| {
        crate::settings::set_proxy_wsl_client_host("Ubuntu", "172.25.0.1").unwrap();
        let claude_wsl = home.join("wsl").join(".claude");
        let cfg = AppTargetsConfig {
            primary: "wsl:Ubuntu".into(),
            windows: WindowsTarget {
                enabled: false,
                route: false,
                dir: None,
            },
            wsl: vec![WslTarget {
                distro: "Ubuntu".into(),
                enabled: true,
                route: false,
                dir: Some(path_of(&claude_wsl)),
            }],
            extra: Default::default(),
        };
        set_targets(&AppType::Claude, cfg);

        assert_eq!(
            sync::primary_client_host(&AppType::Claude).as_deref(),
            Some("172.25.0.1")
        );
        assert_eq!(
            crate::settings::get_proxy_client_host_for_app(Some(&AppType::Claude)).as_deref(),
            Some("172.25.0.1")
        );
        // Codex 主环境仍在 Windows：不受 Claude WSL 主环境主机影响
        assert_eq!(sync::primary_client_host(&AppType::Codex), None);
    });
}

#[test]
#[serial]
fn prompt_clear_removes_follower_prompt_without_touching_primary() {
    with_home(|state, home| {
        seed_claude(state);
        let primary_prompt = home.join(".claude").join("CLAUDE.md");
        write(&primary_prompt, "keep primary");
        let wsl_dir = home.join("wsl").join(".claude");
        let follower_prompt = wsl_dir.join("CLAUDE.md");
        write(&follower_prompt, "old follower prompt");
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &wsl_dir));

        let reports = sync::sync_followers(state, &AppType::Claude, None, SyncKind::PromptClear);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].record.status, TargetStatus::Deferred);
        assert_eq!(reports[0].record.reason.as_deref(), Some("not_synced"));
        assert_eq!(std::fs::read_to_string(&follower_prompt).unwrap(), "");
        assert_eq!(
            std::fs::read_to_string(&primary_prompt).unwrap(),
            "keep primary"
        );
    });
}

#[test]
#[serial]
fn retry_must_finish_failed_prompt_clear() {
    with_home(|state, home| {
        seed_claude(state);
        let dir = home.join("wsl").join(".claude");
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &dir));
        activate(state, "claude", "wsl:Ubuntu", "a");
        let prompt = dir.join("CLAUDE.md");
        fs::create_dir(&prompt).unwrap();
        let failed = sync::after_change(state, &AppType::Claude, SyncKind::PromptClear);
        assert_eq!(failed[0].record.status, TargetStatus::Partial);
        assert!(status::prompt_clear_pending("claude", "wsl:ubuntu"));
        sync::after_change(state, &AppType::Claude, SyncKind::Mcp);
        assert!(status::prompt_clear_pending("claude", "wsl:Ubuntu"));
        fs::remove_dir(&prompt).unwrap();
        write(&prompt, "old disabled prompt");
        let retry = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert_eq!(retry.targets[0].record.status, TargetStatus::Ok);
        assert!(!status::prompt_clear_pending("claude", "wsl:Ubuntu"));
        assert_eq!(
            fs::read_to_string(&prompt).unwrap(),
            "",
            "retry must clear the disabled prompt before reporting success"
        );
    });
}

#[test]
#[serial]
fn pending_prompt_clear_yields_to_a_new_enabled_prompt() {
    with_home(|state, home| {
        seed_claude(state);
        let dir = home.join("wsl").join(".claude");
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &dir));
        activate(state, "claude", "wsl:Ubuntu", "a");
        status::set_prompt_clear_pending("claude", "wsl:Ubuntu", true);
        let prompt = serde_json::from_value(json!({
            "id": "new", "name": "New prompt", "content": "new enabled content", "enabled": true
        }))
        .unwrap();
        state.db.save_prompt(&AppType::Claude, &prompt).unwrap();
        let retry = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert_eq!(retry.targets[0].record.status, TargetStatus::Ok);
        assert_eq!(
            fs::read_to_string(dir.join("CLAUDE.md")).unwrap(),
            "new enabled content"
        );
        assert!(!status::prompt_clear_pending("claude", "wsl:Ubuntu"));
    });
}

#[test]
#[serial]
fn full_sync_without_a_pending_clear_preserves_native_prompt() {
    with_home(|state, home| {
        seed_claude(state);
        let dir = home.join("wsl").join(".claude");
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &dir));
        activate(state, "claude", "wsl:Ubuntu", "a");
        write(&dir.join("CLAUDE.md"), "native prompt");
        let retry = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert_eq!(retry.targets[0].record.status, TargetStatus::Ok);
        assert_eq!(
            fs::read_to_string(dir.join("CLAUDE.md")).unwrap(),
            "native prompt"
        );
    });
}

#[test]
#[serial]
fn missing_skill_must_report_partial_sync() {
    with_home(|state, home| {
        seed_claude(state);
        let dir = home.join("wsl").join(".claude");
        set_targets(&AppType::Claude, windows_plus_wsl("Ubuntu", &dir));
        activate(state, "claude", "wsl:Ubuntu", "a");
        let skill: crate::app_config::InstalledSkill = serde_json::from_value(json!({
            "id": "local:missing-skill", "name": "Missing", "directory": "missing-skill",
            "apps": {"claude": true}, "installedAt": 0
        }))
        .unwrap();
        state.db.save_skill(&skill).unwrap();
        let reports = sync::after_change(state, &AppType::Claude, SyncKind::Skills);
        assert!(!dir.join("skills/missing-skill").exists());
        assert_eq!(
            reports[0].record.status,
            TargetStatus::Partial,
            "an enabled skill could not be deployed"
        );
        assert!(reports[0]
            .record
            .warnings
            .iter()
            .any(|w| w.starts_with("skills_failed:missing-skill:")));
        let source = crate::services::SkillService::get_ssot_dir()
            .unwrap()
            .join("missing-skill");
        write(&source.join("SKILL.md"), "# Restored skill");
        let retry = service::sync_now(state, "claude", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert_eq!(retry.targets[0].record.status, TargetStatus::Ok);
        assert!(retry.targets[0].record.warnings.is_empty());
        assert!(dir.join("skills/missing-skill/SKILL.md").exists());

        // 即使用户在设置里显式选择了 Symlink，WSL 跟随目标也必须强制走 Copy 而不能失败。
        let mut settings = crate::settings::get_settings();
        settings.skill_sync_method = crate::services::skill::SyncMethod::Symlink;
        crate::settings::update_settings(settings).unwrap();
        let symlink_mode_reports = sync::after_change(state, &AppType::Claude, SyncKind::Skills);
        assert_eq!(symlink_mode_reports[0].record.status, TargetStatus::Ok);
        assert!(symlink_mode_reports[0].record.warnings.is_empty());
        assert!(dir.join("skills/missing-skill/SKILL.md").exists());
    });
}

#[test]
#[serial]
fn managed_card_must_be_rejected_when_wsl_is_primary() {
    with_home(|state, home| {
        seed_claude(state);
        let dir = home.join("wsl").join(".claude");
        let mut config = windows_plus_wsl("Ubuntu", &dir);
        config.windows.enabled = false;
        config.primary = "wsl:Ubuntu".into();
        crate::settings::set_app_targets(&AppType::Claude, config, Some(path_of(&dir))).unwrap();
        let mut official = Provider::with_id(
            "official".into(),
            "Official".into(),
            json!({"env": {}}),
            None,
        );
        official.category = Some("official".into());
        official.meta = Some(crate::provider::ProviderMeta {
            auth_binding: Some(crate::provider::AuthBinding {
                source: crate::provider::AuthBindingSource::ManagedAccount,
                auth_provider: Some("claude_official".into()),
                account_id: Some("acct-1".into()),
            }),
            ..Default::default()
        });
        state.db.save_provider(&AppType::Claude, &official).unwrap();
        let result = ProviderService::switch(state, AppType::Claude, "official");
        assert!(
            result.is_err(),
            "WSL primary accepted a Windows-only managed card: {result:?}"
        );
    });
}

#[test]
#[serial]
fn codex_primary_must_not_copy_windows_managed_login() {
    with_home(|state, home| {
        let dir = home.join("wsl").join(".codex");
        let mut config = windows_plus_wsl("Ubuntu", &dir);
        config.windows.enabled = false;
        config.primary = "wsl:Ubuntu".into();
        crate::settings::set_app_targets(&AppType::Codex, config, Some(path_of(&dir))).unwrap();
        tauri::async_runtime::block_on(
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity(
                    "windows-account",
                    "windows-managed-token",
                    "windows-user",
                ),
        )
        .unwrap();
        let mut official = Provider::with_id(
            "official".into(),
            "Official".into(),
            json!({"auth": {}, "config": ""}),
            None,
        );
        official.category = Some("official".into());
        official.meta = Some(crate::provider::ProviderMeta {
            auth_binding: Some(crate::provider::AuthBinding {
                source: crate::provider::AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".into()),
                account_id: Some("windows-account".into()),
            }),
            ..Default::default()
        });
        state.db.save_provider(&AppType::Codex, &official).unwrap();
        write(
            &dir.join("config.toml"),
            "cli_auth_credentials_store = \"file\"\n",
        );
        write(&dir.join("auth.json"), &json!({"tokens": {
            "access_token": "wsl-native-token", "refresh_token": "wsl-refresh",
            "id_token": crate::codex_config::test_codex_id_token("wsl-user"), "account_id": "wsl-account"
        }}).to_string());
        assert!(ProviderService::switch(state, AppType::Codex, "official").is_err());
        let auth = read_json(&dir.join("auth.json"));
        assert_eq!(
            auth["tokens"]["access_token"], "wsl-native-token",
            "Windows managed login overwrote WSL native login"
        );
    });
}

#[test]
fn resolve_dir_guards_stopped_wsl_unc_without_blocking_test_dirs() {
    let local_spec = super::model::TargetSpec {
        id: TargetId::Wsl("CcSwitchTestMissingDistro".into()),
        enabled: true,
        dir: Some(
            std::env::temp_dir()
                .join("cc-switch-wsl-sim")
                .to_string_lossy()
                .into_owned(),
        ),
        route: false,
    };
    assert_eq!(
        sync::resolve_dir(&AppType::Claude, &local_spec, true).unwrap(),
        local_spec.dir.as_deref().map(PathBuf::from)
    );

    #[cfg(windows)]
    {
        let unc_spec = super::model::TargetSpec {
            id: TargetId::Wsl("CcSwitchTestMissingDistro".into()),
            enabled: true,
            dir: Some(r"\\wsl.localhost\CcSwitchTestMissingDistro\home\me\.claude".into()),
            route: false,
        };
        assert_eq!(
            sync::resolve_dir(&AppType::Claude, &unc_spec, false).unwrap(),
            unc_spec.dir.as_deref().map(PathBuf::from)
        );
        let err = sync::resolve_dir(&AppType::Claude, &unc_spec, true)
            .expect_err("stopped WSL UNC target must not be touched when allow_start is true");
        assert!(err.to_string().contains("is not running"), "{err}");
        assert!(matches!(
            err,
            crate::error::AppError::Localized {
                key: "app_targets.distro_not_running",
                ..
            }
        ));
    }
}

fn agy(id: &str, base: &str, key: &str, ca: Option<&str>) -> Provider {
    let mut settings = json!({
        "env": {
            "GEMINI_API_KEY": key,
            "GOOGLE_GEMINI_BASE_URL": base,
        }
    });
    if let Some(ca) = ca {
        settings["gateway"] = json!({ "caCertPath": ca });
    }
    Provider::with_id(id.to_string(), id.to_uppercase(), settings, None)
}

#[test]
#[serial]
fn agy_wsl_follows_windows_provider_preserves_unmanaged_fields_and_clears_exclusive() {
    with_home(|state, home| {
        for provider in [
            agy("a", "https://a.example/v1", "sk-a", Some("/tmp/a.pem")),
            agy("b", "https://b.example", "sk-b", None),
        ] {
            state.db.save_provider(&AppType::Agy, &provider).unwrap();
        }
        let mut official =
            Provider::with_id("official".into(), "Google".into(), json!({"env": {}}), None);
        official.category = Some("official".into());
        state.db.save_provider(&AppType::Agy, &official).unwrap();

        ProviderService::switch(state, AppType::Agy, "a").expect("switch a");
        let wsl_dir = home.join("wsl").join(".gemini").join("config");
        write(
            &wsl_dir.join("config.json"),
            r#"{"sidecars":{"keep":true},"gateway":{"enabled":true,"url":"https://old.example","apiKey":"sk-old"}}"#,
        );
        let mut config = windows_plus_wsl("Ubuntu", &wsl_dir);
        let inspect = service::inspect(state, "agy", config.clone()).unwrap();
        assert_eq!(inspect.conflicts.len(), 1, "{inspect:?}");
        assert_eq!(
            inspect.conflicts[0].existing_host.as_deref(),
            Some("old.example")
        );

        let saved = service::save(
            state,
            "agy",
            config.clone(),
            BTreeMap::from([("wsl:Ubuntu".into(), Resolution::Overwrite)]),
        )
        .unwrap();
        assert!(saved.saved, "{saved:?}");
        assert_eq!(
            saved.targets[0].record.status,
            TargetStatus::Ok,
            "{saved:?}"
        );

        // 备份保存了原 config.json，目标切到 A 且保留了未托管字段，caCertPath 也写进去了。
        let follower = read_json(&wsl_dir.join("config.json"));
        assert_eq!(follower["sidecars"]["keep"], true);
        assert_eq!(follower["gateway"]["url"], "https://a.example");
        assert_eq!(follower["gateway"]["apiKey"], "sk-a");
        assert_eq!(follower["caCertPath"], "/tmp/a.pem");

        // 切到 B：去掉 A 独有的 caCertPath，更新网关，继续保留 sidecars。
        let res = ProviderService::switch(state, AppType::Agy, "b").unwrap();
        assert_eq!(res.targets[0].record.status, TargetStatus::Ok, "{res:?}");
        let follower = read_json(&wsl_dir.join("config.json"));
        assert_eq!(follower["sidecars"]["keep"], true);
        assert_eq!(follower["gateway"]["url"], "https://b.example");
        assert_eq!(follower["gateway"]["apiKey"], "sk-b");
        assert!(follower.get("caCertPath").is_none());

        // 外部修改检测到后立即标 external；重同步后恢复。
        write(
            &wsl_dir.join("config.json"),
            r#"{"sidecars":{"keep":true},"gateway":{"enabled":true,"url":"https://tampered.example","apiKey":"sk-b"}}"#,
        );
        sync::refresh_external(&AppType::Agy, &config, true, &|_| true);
        assert_eq!(
            status::get("agy", "wsl:Ubuntu").unwrap().status,
            TargetStatus::External
        );
        let retry = service::sync_now(state, "agy", Some(vec!["wsl:Ubuntu".into()])).unwrap();
        assert_eq!(retry.targets[0].record.status, TargetStatus::Ok);
        assert_eq!(
            read_json(&wsl_dir.join("config.json"))["gateway"]["url"],
            "https://b.example"
        );

        // 切到未绑定账号的官方卡：清除 gateway，保留用户字段，可在 WSL 使用。
        let res = ProviderService::switch(state, AppType::Agy, "official").unwrap();
        assert_eq!(res.targets[0].record.status, TargetStatus::Ok, "{res:?}");
        let follower = read_json(&wsl_dir.join("config.json"));
        assert_eq!(follower["sidecars"]["keep"], true);
        assert!(follower.get("gateway").is_none());

        // 也可切回 B 后再测试导入无冲突和取消目标不删文件。
        config.wsl[0].enabled = false;
        let off = service::save(state, "agy", config, BTreeMap::new()).unwrap();
        assert!(off.saved);
        assert!(wsl_dir.join("config.json").exists());
    });
}

#[test]
#[serial]
fn agy_managed_login_skips_wsl_and_blocks_wsl_primary() {
    with_home(|state, home| {
        let third = agy("a", "https://a.example", "sk-a", None);
        state.db.save_provider(&AppType::Agy, &third).unwrap();
        let mut bound = Provider::with_id(
            "bound".into(),
            "Google Bound".into(),
            json!({"env": {}}),
            None,
        );
        bound.category = Some("official".into());
        bound.meta = Some(crate::provider::ProviderMeta {
            auth_binding: Some(crate::provider::AuthBinding {
                source: crate::provider::AuthBindingSource::ManagedAccount,
                auth_provider: Some("agy_oauth".into()),
                account_id: Some("acct-agy-1".into()),
            }),
            ..Default::default()
        });
        state.db.save_provider(&AppType::Agy, &bound).unwrap();

        ProviderService::switch(state, AppType::Agy, "a").unwrap();
        let wsl_dir = home.join("wsl").join(".gemini").join("config");
        set_targets(&AppType::Agy, windows_plus_wsl("Ubuntu", &wsl_dir));
        activate(state, "agy", "wsl:Ubuntu", "a");
        assert_eq!(
            read_json(&wsl_dir.join("config.json"))["gateway"]["apiKey"],
            "sk-a"
        );

        // 切到绑定了 agy_oauth 托管账号的官方卡：WSL 跳过（保持原配置），Windows 正常。
        let res = ProviderService::switch(state, AppType::Agy, "bound").unwrap();
        assert_eq!(
            res.targets[0].record.status,
            TargetStatus::Skipped,
            "{res:?}"
        );
        assert_eq!(
            res.targets[0].record.reason.as_deref(),
            Some("managed_login")
        );
        assert_eq!(
            read_json(&wsl_dir.join("config.json"))["gateway"]["apiKey"],
            "sk-a"
        );

        // WSL 为主环境时拒绝切换到绑定托管账号的官方卡。
        let mut wsl_primary = windows_plus_wsl("Ubuntu", &wsl_dir);
        wsl_primary.windows.enabled = false;
        wsl_primary.primary = "wsl:Ubuntu".into();
        set_targets(&AppType::Agy, wsl_primary);
        assert!(ProviderService::switch(state, AppType::Agy, "bound").is_err());
    });
}

#[test]
#[serial]
fn agy_wsl_shares_route_mcp_prompt_and_skills_copy() {
    with_home(|state, home| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(
            state
                .db
                .update_global_proxy_config(crate::proxy::types::GlobalProxyConfig {
                    proxy_enabled: false,
                    listen_address: "127.0.0.1".to_string(),
                    listen_port: 0,
                    enable_logging: true,
                }),
        )
        .unwrap();

        let p = agy("a", "https://a.example", "sk-a", None);
        state.db.save_provider(&AppType::Agy, &p).unwrap();
        ProviderService::switch(state, AppType::Agy, "a").unwrap();

        let wsl_dir = home.join("wsl").join(".gemini").join("config");
        // 预置一个原生未托管 MCP 和一个不同的网关供 import 测试去重。
        write(
            &wsl_dir.join("mcp_config.json"),
            r#"{"mcpServers":{"wsl-native":{"command":"echo","args":["ok"]}}}"#,
        );
        write(
            &wsl_dir.join("config.json"),
            r#"{"gateway":{"enabled":true,"url":"https://native.example","apiKey":"sk-native","wireProtocol":"genai"}}"#,
        );
        let spec = super::model::TargetSpec {
            id: TargetId::Wsl("Ubuntu".into()),
            enabled: true,
            dir: Some(path_of(&wsl_dir)),
            route: false,
        };
        let imported_id = sync::import_target(state, &AppType::Agy, &spec, Some(wsl_dir.clone()))
            .unwrap()
            .expect("import agy card");
        assert_eq!(
            sync::import_target(state, &AppType::Agy, &spec, Some(wsl_dir.clone())).unwrap(),
            Some(imported_id.clone()),
            "import should deduplicate"
        );

        set_targets(&AppType::Agy, windows_plus_wsl("Ubuntu", &wsl_dir));
        crate::settings::set_proxy_wsl_client_host("Ubuntu", "172.24.0.1").unwrap();
        activate(state, "agy", "wsl:Ubuntu", "a");

        // 1. 共享路由接入与退出
        rt.block_on(crate::mode::controller::enter(state, &AppType::Agy, false))
            .expect("enter agy proxy");
        let routed = sync::sync_follower_routes(state, &AppType::Agy, false);
        assert_eq!(routed[0].record.status, TargetStatus::Ok, "{routed:?}");
        assert!(routed[0].record.routed);
        let follower = read_json(&wsl_dir.join("config.json"));
        let gateway_url = follower["gateway"]["url"].as_str().unwrap();
        assert!(
            gateway_url.starts_with("http://172.24.0.1:"),
            "{gateway_url}"
        );
        assert!(gateway_url.ends_with("/agy"), "{gateway_url}");
        assert_eq!(
            follower["gateway"]["apiKey"],
            crate::live::project::claude::PROXY_TOKEN_PLACEHOLDER
        );

        rt.block_on(crate::mode::controller::exit(state, &AppType::Agy))
            .expect("exit agy proxy");
        sync::sync_follower_routes(state, &AppType::Agy, false);
        assert!(!sync::follower_routed(
            &AppType::Agy,
            &TargetId::Wsl("Ubuntu".into())
        ));
        assert_eq!(
            read_json(&wsl_dir.join("config.json"))["gateway"]["apiKey"],
            "sk-a"
        );

        // 2. MCP 同步：跨平台命令写入、Windows 专用命令跳过、原生条目保留
        let linux_ok: McpServer = serde_json::from_value(json!({
            "id": "fetch", "name": "Fetch",
            "server": {"command": "npx", "args": ["-y", "mcp-fetch"]},
            "apps": {"agy": true}
        }))
        .unwrap();
        let win_only: McpServer = serde_json::from_value(json!({
            "id": "win-tool", "name": "WinTool",
            "server": {"command": "powershell.exe", "args": ["-NoProfile"]},
            "apps": {"agy": true}
        }))
        .unwrap();
        state.db.save_mcp_server(&linux_ok).unwrap();
        state.db.save_mcp_server(&win_only).unwrap();
        let mcp_reports = sync::after_change(state, &AppType::Agy, SyncKind::Mcp);
        assert!(mcp_reports[0]
            .record
            .warnings
            .iter()
            .any(|w| w == "mcp_skipped_windows_only:win-tool"));
        let wsl_mcp = read_json(&wsl_dir.join("mcp_config.json"));
        assert_eq!(wsl_mcp["mcpServers"]["fetch"]["command"], "npx");
        assert_eq!(wsl_mcp["mcpServers"]["wsl-native"]["command"], "echo");
        assert!(wsl_mcp["mcpServers"].get("win-tool").is_none());

        // 3. Prompt (AGENTS.md) 同步与清空
        let prompt: crate::prompt::Prompt = serde_json::from_value(json!({
            "id": "p1", "name": "P1", "content": "# Agy WSL Prompt", "enabled": true
        }))
        .unwrap();
        state.db.save_prompt(&AppType::Agy, &prompt).unwrap();
        sync::after_change(state, &AppType::Agy, SyncKind::Prompt);
        assert_eq!(
            fs::read_to_string(wsl_dir.join("AGENTS.md")).unwrap(),
            "# Agy WSL Prompt"
        );
        let mut disabled_prompt = prompt;
        disabled_prompt.enabled = false;
        state
            .db
            .save_prompt(&AppType::Agy, &disabled_prompt)
            .unwrap();
        sync::after_change(state, &AppType::Agy, SyncKind::PromptClear);
        assert_eq!(fs::read_to_string(wsl_dir.join("AGENTS.md")).unwrap(), "");

        // 4. Skills (Symlink 设置下也强制 Copy 到 WSL skills/)
        let mut settings = crate::settings::get_settings();
        settings.skill_sync_method = crate::services::skill::SyncMethod::Symlink;
        crate::settings::update_settings(settings).unwrap();
        let skill: crate::app_config::InstalledSkill = serde_json::from_value(json!({
            "id": "local:agy-skill", "name": "Agy Skill", "directory": "agy-skill",
            "apps": {"agy": true}, "installedAt": 0
        }))
        .unwrap();
        state.db.save_skill(&skill).unwrap();
        let source = crate::services::SkillService::get_ssot_dir()
            .unwrap()
            .join("agy-skill");
        write(&source.join("SKILL.md"), "# Agy Skill");
        let skill_reports = sync::after_change(state, &AppType::Agy, SyncKind::Skills);
        assert_eq!(
            skill_reports[0].record.status,
            TargetStatus::Ok,
            "{skill_reports:?}"
        );
        assert!(wsl_dir.join("skills/agy-skill/SKILL.md").exists());
        assert!(!fs::symlink_metadata(wsl_dir.join("skills/agy-skill"))
            .unwrap()
            .file_type()
            .is_symlink());
    });
}

#[test]
#[serial]
fn claude_wsl_primary_reports_wsl_blocked_reason() {
    with_home(|_state, home| {
        let dir = home.join("wsl").join(".claude");
        let mut config = windows_plus_wsl("Ubuntu", &dir);
        config.windows.enabled = false;
        config.primary = "wsl:Ubuntu".into();
        crate::settings::set_app_targets(&AppType::Claude, config, Some(path_of(&dir))).unwrap();
        assert_eq!(
            crate::services::claude_account::snapshot::blocked_reason(),
            Some("wsl")
        );
    });
}

#[test]
#[serial]
fn resetting_windows_dir_succeeds_when_saved_wsl_auto_target_is_stopped() {
    with_home(|state, home| {
        let custom_agy = home.join("custom-agy");
        let stopped_wsl = WslTarget {
            distro: "StoppedTestDistro".into(),
            enabled: true,
            route: false,
            dir: None,
        };
        // 1. 新启用未运行且无缓存 HOME 的 WSL 自动目录目标时，仍应报 homeUnresolved。
        let fresh_draft = AppTargetsConfig {
            primary: "windows".into(),
            windows: WindowsTarget {
                enabled: true,
                route: false,
                dir: Some(path_of(&custom_agy)),
            },
            wsl: vec![stopped_wsl.clone()],
            ..Default::default()
        };
        let fresh_inspect = service::inspect(state, "agy", fresh_draft).unwrap();
        assert_eq!(
            fresh_inspect.errors,
            vec![super::model::FieldError {
                target: Some("wsl:StoppedTestDistro".into()),
                code: "homeUnresolved",
            }]
        );

        // 2. 已保存过的未运行 WSL 自动目录目标保持不变时，恢复 Windows 默认目录不应被阻断。
        let saved_config = AppTargetsConfig {
            primary: "windows".into(),
            windows: WindowsTarget {
                enabled: true,
                route: false,
                dir: Some(path_of(&custom_agy)),
            },
            wsl: vec![stopped_wsl],
            ..Default::default()
        };
        crate::settings::set_app_targets(
            &AppType::Agy,
            saved_config.clone(),
            Some(path_of(&custom_agy)),
        )
        .unwrap();

        let reset_draft = AppTargetsConfig {
            windows: WindowsTarget {
                enabled: true,
                route: false,
                dir: None,
            },
            ..saved_config
        };
        let inspect = service::inspect(state, "agy", reset_draft.clone()).unwrap();
        assert!(inspect.errors.is_empty(), "{:?}", inspect.errors);

        let saved = service::save(state, "agy", reset_draft, BTreeMap::new()).unwrap();
        assert!(saved.saved, "{saved:?}");
        let (effective_cfg, _) = sync::app_config(&AppType::Agy);
        assert_eq!(effective_cfg.windows.dir, None);
        assert_eq!(effective_cfg.wsl.len(), 1);
        assert!(effective_cfg.wsl[0].enabled);
    });
}
