use super::{import_opencode_providers_from_live, ProviderService};
use crate::app_config::AppType;
use crate::database::Database;
use crate::opencode_config;
use crate::provider::Provider;
use crate::settings::{get_settings, update_settings, AppSettings};
use crate::store::AppState;
use crate::test_support::EnvVars;
use serde_json::json;
use serial_test::serial;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

struct Fixture {
    previous_settings: AppSettings,
    _env: EnvVars,
    config_path: PathBuf,
    state: AppState,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let env = EnvVars::new()
            .set("CC_SWITCH_TEST_HOME", dir.path())
            .set("OPENCODE_DB", dir.path().join("opencode.db"));
        let previous_settings = get_settings();
        let config_dir = dir.path().join("opencode");
        fs::create_dir_all(&config_dir).unwrap();
        update_settings(AppSettings {
            opencode_config_dir: Some(config_dir.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .unwrap();
        Self {
            previous_settings,
            _env: env,
            config_path: config_dir.join("opencode.json"),
            state: AppState::new(Arc::new(Database::memory().unwrap())),
            _dir: dir,
        }
    }

    fn imported(&self) -> Provider {
        self.state
            .db
            .get_provider_by_id("opencode-go", &AppType::OpenCode)
            .unwrap()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Restore the cached settings while writes still target the temporary home.
        update_settings(self.previous_settings.clone()).unwrap();
    }
}

const KEY_ONLY_CONFIG: &str = r#"{
  // Keep this comment and the user's formatting during import.
  "provider": {"opencode-go": {"options": {"apiKey": "{env:OPENCODE_API_KEY}"}}}
}"#;

#[test]
#[serial]
fn opencode_builtin_import_is_read_only_and_existing_override_is_editable() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    let original_permissions = fs::metadata(&fixture.config_path).unwrap().permissions();
    let mut read_only = original_permissions.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&fixture.config_path, read_only).unwrap();

    let imported = import_opencode_providers_from_live(&fixture.state);
    fs::set_permissions(&fixture.config_path, original_permissions).unwrap();
    assert_eq!(imported.unwrap(), 1);
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    assert_eq!(
        fs::read_to_string(&fixture.config_path).unwrap(),
        KEY_ONLY_CONFIG
    );

    let mut provider = fixture.imported();
    assert!(provider.settings_config.get("npm").is_none());
    assert!(provider.settings_config["options"].get("baseURL").is_none());
    provider.settings_config["options"]["apiKey"] = json!("edited-test-key");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, provider).unwrap();
    let saved = opencode_config::get_providers().unwrap();
    assert_eq!(saved["opencode-go"]["options"]["apiKey"], "edited-test-key");
    assert!(saved["opencode-go"].get("npm").is_none());
    assert!(saved["opencode-go"]["options"].get("baseURL").is_none());
}

#[test]
#[serial]
fn opencode_builtin_partial_model_override_can_omit_display_name() {
    let fixture = Fixture::new();
    opencode_config::set_provider(
        "opencode-go",
        json!({"models": {"glm-5": {"limit": {"context": 100000, "output": 10000}}}}),
    )
    .unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let mut provider = fixture.imported();
    assert!(provider.settings_config["models"]["glm-5"]
        .get("name")
        .is_none());
    provider.settings_config["options"]["apiKey"] = json!("edited-test-key");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, provider).unwrap();
    let saved = opencode_config::get_providers().unwrap();
    assert!(saved["opencode-go"]["models"]["glm-5"]
        .get("name")
        .is_none());
    assert_eq!(
        saved["opencode-go"]["models"]["glm-5"]["limit"]["context"],
        100000
    );
}

#[test]
#[serial]
fn opencode_failed_update_keeps_previous_provider() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    import_opencode_providers_from_live(&fixture.state).unwrap();
    let before = fixture.imported();
    let live_before = fs::read(&fixture.config_path).unwrap();

    let mut edited = before.clone();
    edited.name = "Failed edit".into();
    edited.settings_config = json!({"models": []});
    let error =
        ProviderService::update(&fixture.state, AppType::OpenCode, None, edited).unwrap_err();

    assert!(error.to_string().contains("invalid config structure"));
    assert_eq!(fs::read(&fixture.config_path).unwrap(), live_before);
    let restored = fixture.imported();
    assert_eq!(restored.name, before.name);
    assert_eq!(restored.settings_config, before.settings_config);
}

/// 并发交错回归：A 读到旧快照、存进无效配置后，B 的有效更新先完成落库并写进 live；
/// A 的 live 写入此刻才失败。回滚必须放弃——当前行已不是 A 刚写入的行，恢复旧快照会
/// 覆盖 B 已成功的编辑（OpenCode 没有切换锁，后端允许这种交错）。
#[test]
#[serial]
fn opencode_failed_update_skips_rollback_when_row_changed_concurrently() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    import_opencode_providers_from_live(&fixture.state).unwrap();
    let snapshot = fixture.imported();

    // A：读到旧快照后，先把无效配置写进行（live 写入将在校验阶段失败）。
    let mut invalid = snapshot.clone();
    invalid.name = "A edit".into();
    invalid.settings_config = json!({"models": []});
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &invalid)
        .unwrap();
    let written = fixture
        .state
        .db
        .get_provider_by_id("opencode-go", &AppType::OpenCode)
        .unwrap();

    // B：并发更新先完成，有效配置已落库并写进 live。
    let mut valid_b = snapshot.clone();
    valid_b.name = "B edit".into();
    valid_b.settings_config = json!({
        "npm": "@ai-sdk/openai-compatible",
        "models": {"glm-5": {"name": "GLM 5"}},
    });
    let b_settings = valid_b.settings_config.clone();
    ProviderService::update(&fixture.state, AppType::OpenCode, None, valid_b).unwrap();

    let rolled_back = ProviderService::rollback_failed_update_row(
        &fixture.state,
        written.as_ref(),
        Some(&snapshot),
        "opencode-go",
    )
    .unwrap();
    assert!(!rolled_back);
    let current = fixture.imported();
    assert_eq!(current.name, "B edit");
    assert_eq!(current.settings_config, b_settings);
}

/// 没有并发写入时，失败回滚仍恢复旧快照（原有语义不回退）。
#[test]
#[serial]
fn opencode_failed_update_still_restores_row_without_concurrent_write() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    import_opencode_providers_from_live(&fixture.state).unwrap();
    let snapshot = fixture.imported();

    let mut invalid = snapshot.clone();
    invalid.name = "A edit".into();
    invalid.settings_config = json!({"models": []});
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &invalid)
        .unwrap();
    let written = fixture
        .state
        .db
        .get_provider_by_id("opencode-go", &AppType::OpenCode)
        .unwrap();

    let rolled_back = ProviderService::rollback_failed_update_row(
        &fixture.state,
        written.as_ref(),
        Some(&snapshot),
        "opencode-go",
    )
    .unwrap();
    assert!(rolled_back);
    let restored = fixture.imported();
    assert_eq!(restored.name, snapshot.name);
    assert_eq!(restored.settings_config, snapshot.settings_config);
}

/// 并发交错回归：本次是新建托管行（existing 为 None），回滚是删行；删前该行已被并发
/// 写入改成别人的内容时，不能误删。
#[test]
#[serial]
fn opencode_failed_create_skips_delete_when_row_changed_concurrently() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();

    // A：新建行（live 写入即将失败），行此前不存在。
    let created = Provider::with_id(
        "opencode-go".into(),
        "opencode-go".into(),
        json!({"models": []}),
        None,
    );
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &created)
        .unwrap();
    let written = fixture
        .state
        .db
        .get_provider_by_id("opencode-go", &AppType::OpenCode)
        .unwrap();

    // B：并发把这行改成了自己的内容。
    let mut concurrent = created.clone();
    concurrent.name = "B wins".into();
    concurrent.settings_config =
        json!({"npm": "@ai-sdk/openai-compatible", "models": {"glm-5": {}}});
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &concurrent)
        .unwrap();

    let rolled_back = ProviderService::rollback_failed_update_row(
        &fixture.state,
        written.as_ref(),
        None,
        "opencode-go",
    )
    .unwrap();
    assert!(!rolled_back);
    let current = fixture.imported();
    assert_eq!(current.name, "B wins");
}

/// 没有并发写入时，新建托管行失败仍删掉自己刚建的行（原有语义不回退）。
#[test]
#[serial]
fn opencode_failed_create_still_deletes_own_row() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    let created = Provider::with_id(
        "opencode-go".into(),
        "opencode-go".into(),
        json!({"models": []}),
        None,
    );
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &created)
        .unwrap();
    let written = fixture
        .state
        .db
        .get_provider_by_id("opencode-go", &AppType::OpenCode)
        .unwrap();

    let rolled_back = ProviderService::rollback_failed_update_row(
        &fixture.state,
        written.as_ref(),
        None,
        "opencode-go",
    )
    .unwrap();
    assert!(rolled_back);
    assert!(fixture
        .state
        .db
        .get_provider_by_id("opencode-go", &AppType::OpenCode)
        .unwrap()
        .is_none());
}

#[test]
#[serial]
fn opencode_builtin_incomplete_copies_cannot_be_added_to_live() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    for (index, config) in [
        json!({"options": {"apiKey": "test-key"}}),
        json!({"npm": "@ai-sdk/openai-compatible", "models": {}}),
        json!({"models": {"glm-5": {"name": "GLM 5"}}}),
        json!({"npm": "  ", "models": {"glm-5": {"name": "GLM 5"}}}),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("opencode-go-copy-{index}");
        let provider = Provider::with_id(id.clone(), id.clone(), config, None);
        ProviderService::add(&fixture.state, AppType::OpenCode, provider, false).unwrap();
        let error = ProviderService::switch(&fixture.state, AppType::OpenCode, &id).unwrap_err();
        assert!(error.to_string().contains("npm"));
        assert_eq!(
            fs::read_to_string(&fixture.config_path).unwrap(),
            KEY_ONLY_CONFIG
        );
        let saved = fixture
            .state
            .db
            .get_provider_by_id(&id, &AppType::OpenCode)
            .unwrap()
            .unwrap();
        assert_eq!(saved.meta.unwrap().live_config_managed, Some(false));
    }

    let complete = Provider::with_id(
        "custom-copy".into(),
        "Complete copy".into(),
        json!({"npm": "@ai-sdk/openai-compatible", "models": {"glm-5": {"name": "GLM 5"}}}),
        None,
    );
    ProviderService::add(&fixture.state, AppType::OpenCode, complete, false).unwrap();
    ProviderService::switch(&fixture.state, AppType::OpenCode, "custom-copy").unwrap();
    assert!(opencode_config::get_providers()
        .unwrap()
        .contains_key("custom-copy"));
}

#[test]
#[serial]
fn additive_add_rolls_back_row_when_live_config_cannot_be_parsed() {
    let fixture = Fixture::new();
    let broken = "{ \"provider\": ";
    fs::write(&fixture.config_path, broken).unwrap();
    let provider = Provider::with_id(
        "custom-new".into(),
        "New provider".into(),
        json!({"npm": "@ai-sdk/openai-compatible", "models": {"glm-5": {"name": "GLM 5"}}}),
        None,
    );

    ProviderService::add(&fixture.state, AppType::OpenCode, provider, true).unwrap_err();

    assert!(fixture
        .state
        .db
        .get_provider_by_id("custom-new", &AppType::OpenCode)
        .unwrap()
        .is_none());
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), broken);
}

#[test]
#[serial]
fn opencode_builtin_removed_override_cannot_reuse_live_membership() {
    let fixture = Fixture::new();
    fs::write(&fixture.config_path, KEY_ONLY_CONFIG).unwrap();
    import_opencode_providers_from_live(&fixture.state).unwrap();
    opencode_config::remove_provider("opencode-go").unwrap();
    let previous = fs::read(&fixture.config_path).unwrap();
    let error =
        ProviderService::switch(&fixture.state, AppType::OpenCode, "opencode-go").unwrap_err();
    assert!(error.to_string().contains("npm"));
    assert_eq!(fs::read(&fixture.config_path).unwrap(), previous);
}

#[test]
#[serial]
fn opencode_builtin_credential_only_import_does_not_create_config() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT, integration_id TEXT, label TEXT, value TEXT,
            connector_id TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go', 'opencode-go', 'default',
            '{\"type\":\"key\",\"key\":\"credential-test-key\"}', NULL, 1, 1);",
    )
    .unwrap();
    drop(db);
    let original_db = fs::read(&db_path).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    assert!(!fixture.config_path.exists());
    let imported = fixture.imported();
    assert_eq!(imported.name, "OpenCode Go");
    assert_eq!(
        imported.settings_config,
        json!({"options": {"apiKey": "credential-test-key"}})
    );
    assert_eq!(imported.category.as_deref(), Some("third_party"));
    assert_eq!(
        imported.website_url.as_deref(),
        Some("https://opencode.ai/go")
    );
    let meta = imported.meta.as_ref().unwrap();
    assert_eq!(meta.live_config_managed, Some(true));
    assert_eq!(
        meta.opencode_credential_integration.as_deref(),
        Some("opencode-go")
    );
    assert_eq!(
        meta.usage_script
            .as_ref()
            .and_then(|s| s.coding_plan_provider.as_deref()),
        Some("opencode_go")
    );
    assert_eq!(meta.usage_script.as_ref().map(|s| s.enabled), Some(true));
    assert_eq!(fs::read(&db_path).unwrap(), original_db);
}

#[test]
#[serial]
fn opencode_go_v2_sqlite_bidirectional_lifecycle_without_and_with_time_updated() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    for with_time_updated in [false, true] {
        let fixture = Fixture::new();
        let db_path = opencode_config::get_opencode_db_path();
        let db = rusqlite::Connection::open(&db_path).unwrap();
        let ddl = if with_time_updated {
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
             CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT NOT NULL,
                value TEXT NOT NULL, connector_id TEXT, method_id TEXT, active INTEGER,
                time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL);
             INSERT INTO credential VALUES ('go', 'opencode-go', 'API key',
                '{\"type\":\"key\",\"key\":\"initial-key\",\"metadata\":{\"note\":\"keep\"}}',
                NULL, NULL, 1, 100, 100);"
        } else {
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
             CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
                value TEXT, connector_id TEXT, active INTEGER, time_created INTEGER);
             INSERT INTO credential VALUES ('go', 'opencode-go', 'default',
                '{\"type\":\"key\",\"key\":\"initial-key\",\"metadata\":{\"note\":\"keep\"}}',
                NULL, 1, 100);"
        };
        db.execute_batch(ddl).unwrap();
        drop(db);

        // Import via list()
        let listed = ProviderService::list(&fixture.state, AppType::OpenCode).unwrap();
        assert!(listed.contains_key("opencode-go"));
        assert!(!fixture.config_path.exists());

        // Edit API key -> updates opencode.db preserving metadata, never creates opencode.json
        let mut edited = fixture.imported();
        edited.settings_config["options"]["apiKey"] = json!("updated-key");
        ProviderService::update(&fixture.state, AppType::OpenCode, None, edited).unwrap();
        assert!(!fixture.config_path.exists());
        let db = rusqlite::Connection::open(&db_path).unwrap();
        let raw: String = db
            .query_row(
                "SELECT value FROM credential WHERE integration_id = 'opencode-go' AND active = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        drop(db);
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["type"], "key");
        assert_eq!(parsed["key"], "updated-key");
        assert_eq!(parsed["metadata"]["note"], "keep");

        // Invalid edit fails without changing DB row
        let mut invalid = fixture.imported();
        invalid.settings_config = json!({"models": []});
        assert!(ProviderService::update(&fixture.state, AppType::OpenCode, None, invalid).is_err());
        assert_eq!(
            opencode_config::read_opencode_go_credential_with_hint(Some("opencode-go"))
                .unwrap()
                .unwrap()
                .api_key,
            "updated-key"
        );

        // Remove from live -> deletes key row from opencode.db, marks card unmanaged
        ProviderService::remove_from_live_config(&fixture.state, AppType::OpenCode, "opencode-go")
            .unwrap();
        assert!(!fixture.config_path.exists());
        assert!(
            opencode_config::read_opencode_go_credential_with_hint(Some("opencode-go"))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            fixture.imported().meta.unwrap().live_config_managed,
            Some(false)
        );

        // Re-add via switch() -> inserts key row back into opencode.db
        ProviderService::switch(&fixture.state, AppType::OpenCode, "opencode-go").unwrap();
        assert!(!fixture.config_path.exists());
        assert_eq!(
            opencode_config::read_opencode_go_credential_with_hint(Some("opencode-go"))
                .unwrap()
                .unwrap()
                .api_key,
            "updated-key"
        );

        // Delete -> removes key row and DB card; subsequent import does not resurrect
        ProviderService::delete(&fixture.state, AppType::OpenCode, "opencode-go").unwrap();
        assert!(fixture
            .state
            .db
            .get_provider_by_id("opencode-go", &AppType::OpenCode)
            .unwrap()
            .is_none());
        assert_eq!(
            import_opencode_providers_from_live(&fixture.state).unwrap(),
            0
        );
    }
}

#[test]
#[serial]
fn opencode_go_unified_opencode_integration_requires_go_trace_and_preserves_oauth() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let state_dir = fixture._dir.path().join("state");
    let _xdg_state = EnvVars::new().set("XDG_STATE_HOME", &state_dir);
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT NOT NULL,
            value TEXT NOT NULL, connector_id TEXT, method_id TEXT, active INTEGER,
            time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL);
         INSERT INTO credential VALUES ('k1', 'opencode', 'API key',
            '{\"type\":\"key\",\"key\":\"zen-or-go-key\"}', NULL, NULL, 1, 100, 100);",
    )
    .unwrap();
    drop(db);

    // No Go trace -> pure Zen user must not be imported as Go
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );

    // Add an OAuth row and make it active with a Go trace -> must not import OAuth
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "UPDATE credential SET active = 0 WHERE id = 'k1';
         INSERT INTO credential VALUES ('o1', 'opencode', 'OAuth',
            '{\"type\":\"oauth\",\"methodID\":\"device\",\"refresh\":\"r\",\"access\":\"a\",\"expires\":9999999999}',
            NULL, 'device', 1, 200, 200);",
    )
    .unwrap();
    drop(db);
    fs::write(&fixture.config_path, r#"{"model":"opencode-go/kimi-k3"}"#).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );

    // Make key row active -> now imported as opencode-go bound to integration_id "opencode"
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "UPDATE credential SET active = 0 WHERE id = 'o1';
         UPDATE credential SET active = 1 WHERE id = 'k1';",
    )
    .unwrap();
    drop(db);
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let imported = fixture.imported();
    assert_eq!(
        imported
            .meta
            .as_ref()
            .unwrap()
            .opencode_credential_integration
            .as_deref(),
        Some("opencode")
    );

    // Updating API key updates only the key row and leaves OAuth row untouched
    let mut edited = imported.clone();
    edited.settings_config["options"]["apiKey"] = json!("new-go-key");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, edited).unwrap();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let oauth_still_there: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM credential WHERE id = 'o1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(oauth_still_there, 1);
    drop(db);

    // Removing from live deletes only the key row and promotes OAuth back to active
    ProviderService::remove_from_live_config(&fixture.state, AppType::OpenCode, "opencode-go")
        .unwrap();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let key_count: i64 = db
        .query_row("SELECT COUNT(*) FROM credential WHERE id = 'k1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let oauth_active: i64 = db
        .query_row("SELECT active FROM credential WHERE id = 'o1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(key_count, 0);
    assert_eq!(oauth_active, 1);
}

#[test]
#[serial]
fn opencode_go_detects_model_pref_and_session_message_traces() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    // 1. model.json trace
    {
        let fixture = Fixture::new();
        let state_dir = fixture._dir.path().join("state");
        let _xdg_state = EnvVars::new().set("XDG_STATE_HOME", &state_dir);
        let opencode_state = state_dir.join("opencode");
        fs::create_dir_all(&opencode_state).unwrap();
        fs::write(
            opencode_state.join("model.json"),
            r#"{"recent":[{"providerID":"opencode-go","modelID":"kimi-k3"}]}"#,
        )
        .unwrap();
        let db = rusqlite::Connection::open(opencode_config::get_opencode_db_path()).unwrap();
        db.execute_batch(
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
             CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
                value TEXT, active INTEGER, time_created INTEGER);
             INSERT INTO credential VALUES ('k1', 'opencode', 'API key',
                '{\"type\":\"key\",\"key\":\"model-pref-key\"}', 1, 100);",
        )
        .unwrap();
        drop(db);
        assert_eq!(
            import_opencode_providers_from_live(&fixture.state).unwrap(),
            1
        );
        assert_eq!(
            fixture.imported().settings_config["options"]["apiKey"],
            "model-pref-key"
        );
    }

    // 2. session_message trace
    {
        let fixture = Fixture::new();
        let state_dir = fixture._dir.path().join("state");
        let _xdg_state = EnvVars::new().set("XDG_STATE_HOME", &state_dir);
        let db = rusqlite::Connection::open(opencode_config::get_opencode_db_path()).unwrap();
        db.execute_batch(
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
             CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
                value TEXT, active INTEGER, time_created INTEGER);
             CREATE TABLE session_message (id TEXT PRIMARY KEY, data TEXT);
             INSERT INTO credential VALUES ('k1', 'opencode', 'API key',
                '{\"type\":\"key\",\"key\":\"session-trace-key\"}', 1, 100);
             INSERT INTO session_message VALUES ('m1',
                '{\"model\":{\"providerID\":\"opencode-go\",\"id\":\"glm-5.3\"}}');",
        )
        .unwrap();
        drop(db);
        assert_eq!(
            import_opencode_providers_from_live(&fixture.state).unwrap(),
            1
        );
        assert_eq!(
            fixture.imported().settings_config["options"]["apiKey"],
            "session-trace-key"
        );
    }
}

#[test]
#[serial]
fn opencode_go_v1_auth_json_lifecycle_and_v2_precedence() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let data_home = fixture._dir.path().join("xdg-data");
    let _xdg_data = EnvVars::new().set("XDG_DATA_HOME", &data_home);
    let auth_path = opencode_config::get_opencode_auth_path();
    fs::create_dir_all(auth_path.parent().unwrap()).unwrap();
    fs::write(
        &auth_path,
        json!({
            "anthropic": {"type": "api", "key": "anth-keep"},
            "opencode-go": {"type": "api", "key": "v1-go-key"}
        })
        .to_string(),
    )
    .unwrap();

    // Import V1 auth.json without creating opencode.json
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    assert!(!fixture.config_path.exists());
    assert_eq!(
        fixture.imported().settings_config["options"]["apiKey"],
        "v1-go-key"
    );

    // Edit preserves sibling anthropic entry
    let mut edited = fixture.imported();
    edited.settings_config["options"]["apiKey"] = json!("v1-go-updated");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, edited).unwrap();
    let auth_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&auth_path).unwrap()).unwrap();
    assert_eq!(auth_val["anthropic"]["key"], "anth-keep");
    assert_eq!(auth_val["opencode-go"]["key"], "v1-go-updated");
    assert!(!fixture.config_path.exists());

    // Delete removes only opencode-go
    ProviderService::delete(&fixture.state, AppType::OpenCode, "opencode-go").unwrap();
    let auth_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&auth_path).unwrap()).unwrap();
    assert_eq!(auth_val["anthropic"]["key"], "anth-keep");
    assert!(auth_val.get("opencode-go").is_none());

    // OpenCode 1.19.6: unused `credential` table WITHOUT `session_v2` must still read/write auth.json.
    fs::write(
        &auth_path,
        json!({
            "opencode": {"type": "api", "key": "zen-19-key"},
            "opencode-go": {"type": "api", "key": "v1-19-key"}
        })
        .to_string(),
    )
    .unwrap();
    let db = rusqlite::Connection::open(opencode_config::get_opencode_db_path()).unwrap();
    db.execute_batch(
        "CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);",
    )
    .unwrap();
    drop(db);
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let mut imported_19 = fixture.imported();
    assert_eq!(
        imported_19.settings_config["options"]["apiKey"],
        "v1-19-key"
    );
    imported_19.settings_config["options"]["apiKey"] = json!("v1-19-updated");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, imported_19).unwrap();
    let auth_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&auth_path).unwrap()).unwrap();
    assert_eq!(auth_val["opencode"]["key"], "zen-19-key");
    assert_eq!(auth_val["opencode-go"]["key"], "v1-19-updated");
    let db = rusqlite::Connection::open(opencode_config::get_opencode_db_path()).unwrap();
    let count_19: i64 = db
        .query_row("SELECT COUNT(*) FROM credential", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count_19, 0);
    ProviderService::delete(&fixture.state, AppType::OpenCode, "opencode-go").unwrap();

    // Stale auth.json is ignored once V2 opencode.db has both `session_v2` and `credential` (even empty).
    fs::write(
        &auth_path,
        json!({"opencode-go": {"type": "api", "key": "stale-v1-key"}}).to_string(),
    )
    .unwrap();
    db.execute_batch("CREATE TABLE session_v2 (id TEXT PRIMARY KEY);")
        .unwrap();
    drop(db);
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
}

#[test]
#[serial]
fn opencode_go_external_logout_marks_card_unmanaged() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go', 'opencode-go', 'default',
            '{\"type\":\"key\",\"key\":\"temp-key\"}', 1, 1);",
    )
    .unwrap();
    drop(db);

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    assert_eq!(
        fixture.imported().meta.unwrap().live_config_managed,
        Some(true)
    );

    // User logs out externally in OpenCode
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute("DELETE FROM credential WHERE id = 'go'", [])
        .unwrap();
    drop(db);

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    assert_eq!(
        fixture.imported().meta.unwrap().live_config_managed,
        Some(false)
    );
}

#[test]
#[serial]
fn opencode_go_coexistence_logout_clears_stale_credential_integration() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go', 'opencode-go', 'default',
            '{\"type\":\"key\",\"key\":\"coexist-key\"}', 1, 1);",
    )
    .unwrap();
    drop(db);
    fs::write(
        &fixture.config_path,
        json!({
            "providers": {
                "opencode-go": {
                    "models": {
                        "glm-5.3": { "name": "GLM 5.3" }
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let imported = fixture.imported();
    assert_eq!(
        imported.opencode_credential_integration(),
        Some("opencode-go")
    );
    assert_eq!(
        imported.settings_config["settings"]["apiKey"],
        "coexist-key"
    );

    // User logs out externally while opencode.json still keeps the model override entry
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute("DELETE FROM credential WHERE id = 'go'", [])
        .unwrap();
    drop(db);

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let mut after_logout = fixture.imported();
    assert_eq!(after_logout.opencode_credential_integration(), None);
    assert!(after_logout
        .settings_config
        .pointer("/settings/apiKey")
        .is_none());

    // Subsequent edit on model overrides succeeds without requiring an API key
    after_logout.settings_config["models"]["glm-5.3"]["name"] = json!("GLM 5.3 Edited");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, after_logout).unwrap();
    let live_config = opencode_config::read_opencode_config().unwrap();
    assert_eq!(
        live_config["providers"]["opencode-go"]["models"]["glm-5.3"]["name"],
        "GLM 5.3 Edited"
    );
}

#[test]
#[serial]
fn opencode_go_switch_persists_normalized_credential_integration() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('o1', 'opencode', 'OAuth',
            '{\"type\":\"oauth\",\"methodID\":\"device\",\"refresh\":\"r\",\"access\":\"a\",\"expires\":9999999999}', 1, 100);",
    )
    .unwrap();
    drop(db);

    let mut provider = Provider::with_id(
        "opencode-go".to_string(),
        "OpenCode Go".to_string(),
        json!({ "options": { "apiKey": "fallback-key" } }),
        Some("https://opencode.ai/go".to_string()),
    );
    provider.meta = Some(crate::provider::ProviderMeta {
        live_config_managed: Some(false),
        opencode_credential_integration: Some("opencode".to_string()),
        ..Default::default()
    });
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &provider)
        .unwrap();

    // Active OAuth row on "opencode" forces fallback write to "opencode-go",
    // and switch() must persist the normalized integration ID + live_config_managed=true.
    ProviderService::switch(&fixture.state, AppType::OpenCode, "opencode-go").unwrap();
    let saved = fixture.imported();
    assert_eq!(saved.opencode_credential_integration(), Some("opencode-go"));
    assert_eq!(
        saved.meta.as_ref().and_then(|m| m.live_config_managed),
        Some(true)
    );
    assert_eq!(
        opencode_config::read_opencode_go_credential_with_hint(Some("opencode-go"))
            .unwrap()
            .unwrap()
            .api_key,
        "fallback-key"
    );
}

#[cfg(unix)]
#[test]
#[serial]
fn opencode_builtin_import_preserves_symlink() {
    let fixture = Fixture::new();
    let target = fixture.config_path.with_file_name("dotfiles.json");
    fs::write(&target, KEY_ONLY_CONFIG).unwrap();
    std::os::unix::fs::symlink(&target, &fixture.config_path).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    assert!(fs::symlink_metadata(&fixture.config_path)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_to_string(target).unwrap(), KEY_ONLY_CONFIG);
}

#[test]
#[serial]
fn opencode_jsonc_provider_and_mcp_workflows_preserve_comments() {
    let fixture = Fixture::new();
    let path = fixture.config_path.with_extension("jsonc");
    let other = r#"{"provider":{"ignored":{"options":{"apiKey":"json-only"}}},"mcp":{"ignored":{"type":"local","command":["ignored"]}}}"#;
    fs::write(&fixture.config_path, other).unwrap();
    let source = r#"{
  /* 用户配置 */
  "model": "keep-this", // 默认模型
  "provider": {"opencode-go": {"options": {"apiKey": "old"}}},
  "mcp": {"existing": {"type": "local", "command": ["npx", "old"], "enabled": true}},
}"#;
    fs::write(&path, source).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    let mut provider = fixture.imported();
    provider.settings_config["options"]["apiKey"] = json!("updated");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, provider).unwrap();
    let added = Provider::with_id(
        "custom".into(),
        "Custom".into(),
        json!({
            "npm":"@ai-sdk/openai-compatible", "models":{"test":{"name":"Test"}}
        }),
        None,
    );
    ProviderService::add(&fixture.state, AppType::OpenCode, added, false).unwrap();
    ProviderService::switch(&fixture.state, AppType::OpenCode, "custom").unwrap();
    assert!(opencode_config::get_providers()
        .unwrap()
        .contains_key("custom"));
    assert_eq!(
        opencode_config::get_providers().unwrap()["opencode-go"]["options"]["apiKey"],
        "updated"
    );
    ProviderService::remove_from_live_config(&fixture.state, AppType::OpenCode, "custom").unwrap();
    ProviderService::delete(&fixture.state, AppType::OpenCode, "opencode-go").unwrap();
    assert!(opencode_config::get_providers().unwrap().is_empty());

    let mut config = crate::app_config::MultiAppConfig::default();
    let before_import = fs::read(&path).unwrap();
    assert_eq!(crate::mcp::import_from_opencode(&mut config).unwrap(), 1);
    assert_eq!(fs::read(&path).unwrap(), before_import);
    assert_eq!(
        config.mcp.servers.as_ref().unwrap()["existing"].server["command"],
        "npx"
    );
    for (id, spec) in [
        ("existing", json!({"command":"npx","args":["updated"]})),
        (
            "added",
            json!({"type":"http","url":"https://example.com/mcp"}),
        ),
    ] {
        crate::mcp::sync_single_server_to_opencode(id, &spec).unwrap();
    }
    let servers = opencode_config::get_mcp_servers().unwrap();
    assert_eq!(servers["existing"]["command"], json!(["npx", "updated"]));
    assert_eq!(servers["added"]["type"], "remote");
    for id in ["existing", "added"] {
        crate::mcp::remove_server_from_opencode(id).unwrap();
    }
    assert!(opencode_config::get_mcp_servers().unwrap().is_empty());
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.contains("/* 用户配置 */"));
    assert!(saved.contains("\"model\": \"keep-this\", // 默认模型"));
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), other);
}

#[test]
#[serial]
fn opencode_jsonc_omo_registration_removal_and_failure_rollback() {
    use crate::services::omo::{OmoService, STANDARD};
    let fixture = Fixture::new();
    let path = fixture.config_path.with_extension("jsonc");
    let other = "{\"plugin\":[\"ignored\"]}";
    fs::write(&fixture.config_path, other).unwrap();
    let source = "{/* OpenCode 注释 */\"model\":\"keep\",\"plugin\":[\"unrelated\"]}";
    fs::write(&path, source).unwrap();
    let unified = fixture._dir.path().join(".omo/omo.jsonc");
    fs::create_dir_all(unified.parent().unwrap()).unwrap();
    let original_omo = "{/* OMO 注释 */\"[codex]\":{\"agents\":{}},\"_migrations\":[\"keep\"]}";
    fs::write(&unified, original_omo).unwrap();
    OmoService::write_config_to_file(&fixture.state, &STANDARD).unwrap();
    assert_eq!(
        opencode_config::read_opencode_config().unwrap()["plugin"],
        json!(["unrelated", "oh-my-openagent@latest"])
    );
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains("/* OpenCode 注释 */"));
    assert!(fs::read_to_string(&unified)
        .unwrap()
        .contains("/* OMO 注释 */"));
    OmoService::delete_config_file(&STANDARD).unwrap();
    assert_eq!(
        opencode_config::read_opencode_config().unwrap()["plugin"],
        json!(["unrelated"])
    );
    let omo: serde_json::Value = json5::from_str(&fs::read_to_string(&unified).unwrap()).unwrap();
    assert!(omo.get("[opencode]").is_none());
    assert_eq!(omo["_migrations"], json!(["keep"]));

    // Plugin sync failure must restore the exact OMO bytes for both enable and disable.
    for original in [
        original_omo,
        "{/*keep*/\"[opencode]\":{\"agents\":{\"old\":{}}},\"[codex]\":{}}",
    ] {
        fs::write(&unified, original).unwrap();
        fs::write(&path, "{broken").unwrap();
        assert!(OmoService::write_config_to_file(&fixture.state, &STANDARD).is_err());
        assert_eq!(fs::read_to_string(&unified).unwrap(), original);
        assert!(OmoService::delete_config_file(&STANDARD).is_err());
        assert_eq!(fs::read_to_string(&unified).unwrap(), original);
        assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
    }
    assert_eq!(fs::read_to_string(&fixture.config_path).unwrap(), other);
}

#[test]
#[serial]
fn opencode_go_remove_deletes_only_bound_credential_id_and_preserves_siblings() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go_backup', 'opencode-go', 'backup',
            '{\"type\":\"key\",\"key\":\"oc_sk_backup\"}', 0, 1);
         INSERT INTO credential VALUES ('go_active', 'opencode-go', 'active',
            '{\"type\":\"key\",\"key\":\"oc_sk_active\"}', 1, 2);
         INSERT INTO credential VALUES ('zen_other', 'opencode', 'zen',
            '{\"type\":\"key\",\"key\":\"oc_sk_zen\"}', 1, 3);",
    )
    .unwrap();
    drop(db);

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let imported = fixture.imported();
    assert_eq!(imported.opencode_credential_id(), Some("go_active"));
    assert_eq!(
        imported.settings_config["options"]["apiKey"],
        "oc_sk_active"
    );

    ProviderService::delete(&fixture.state, AppType::OpenCode, "opencode-go").unwrap();

    let db = rusqlite::Connection::open(&db_path).unwrap();
    let rows: Vec<(String, String, i64)> = db
        .prepare("SELECT id, integration_id, active FROM credential ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        rows,
        vec![
            ("go_backup".to_string(), "opencode-go".to_string(), 1),
            ("zen_other".to_string(), "opencode".to_string(), 1),
        ]
    );
}

#[test]
#[serial]
fn opencode_go_explicit_file_key_and_custom_name_survive_list_and_edit() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go_db', 'opencode-go', 'db',
            '{\"type\":\"key\",\"key\":\"db-key-B\"}', 1, 1);",
    )
    .unwrap();
    drop(db);

    fs::write(
        &fixture.config_path,
        json!({
            "provider": {
                "opencode-go": {
                    "name": "OpenCode Go",
                    "options": { "apiKey": "file-key-A" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let mut imported = fixture.imported();
    assert_eq!(imported.settings_config["options"]["apiKey"], "file-key-A");
    assert_eq!(imported.opencode_credential_integration(), None);
    assert_eq!(imported.opencode_credential_id(), None);

    // Rename display name without modifying settingsConfig.name; list() must preserve both
    imported.name = "公司 Go".to_string();
    ProviderService::update(&fixture.state, AppType::OpenCode, None, imported).unwrap();
    let listed = ProviderService::list(&fixture.state, AppType::OpenCode).unwrap();
    let card = listed.get("opencode-go").unwrap();
    assert_eq!(card.name, "公司 Go");
    assert_eq!(card.settings_config["options"]["apiKey"], "file-key-A");
    assert_eq!(card.opencode_credential_integration(), None);

    let live_config = opencode_config::get_providers().unwrap();
    assert_eq!(
        live_config["opencode-go"]["options"]["apiKey"],
        "file-key-A"
    );
}

#[test]
#[serial]
fn opencode_go_removed_unbound_card_preserves_config_and_bound_card_preserves_models() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go_db', 'opencode-go', 'db',
            '{\"type\":\"key\",\"key\":\"db-key-B\"}', 1, 1);",
    )
    .unwrap();
    drop(db);

    fs::write(
        &fixture.config_path,
        json!({
            "provider": {
                "opencode-go": {
                    "npm": "@ai-sdk/openai-compatible",
                    "models": { "glm-5": { "name": "GLM-5" } },
                    "options": { "apiKey": "file-key-A", "timeout": 60000 }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    ProviderService::remove_from_live_config(&fixture.state, AppType::OpenCode, "opencode-go")
        .unwrap();

    // Unbound removed card must NOT be reported as live or overwritten by db-key-B.
    assert!(!super::live::get_opencode_live_provider_ids(&fixture.state)
        .unwrap()
        .contains(&"opencode-go".to_string()));
    let listed = ProviderService::list(&fixture.state, AppType::OpenCode).unwrap();
    let card = listed.get("opencode-go").unwrap();
    assert_eq!(card.settings_config["options"]["apiKey"], "file-key-A");
    assert_eq!(card.settings_config["options"]["timeout"], 60000);
    assert_eq!(card.settings_config["models"]["glm-5"]["name"], "GLM-5");
    assert_eq!(card.opencode_credential_integration(), None);
    assert_eq!(
        card.meta.as_ref().and_then(|m| m.live_config_managed),
        Some(false)
    );
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    let card_after_import = fixture.imported();
    assert_eq!(
        card_after_import.settings_config["options"]["apiKey"],
        "file-key-A"
    );
    assert_eq!(
        card_after_import.settings_config["models"]["glm-5"]["name"],
        "GLM-5"
    );

    // Bound card with custom models updates only apiKey in-place when native key rotates.
    let mut bound = card_after_import;
    let meta = bound.meta.get_or_insert_with(Default::default);
    meta.opencode_credential_integration = Some("opencode-go".to_string());
    meta.opencode_credential_id = Some("go_db".to_string());
    meta.live_config_managed = Some(true);
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &bound)
        .unwrap();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute(
        "UPDATE credential SET value = '{\"type\":\"key\",\"key\":\"db-key-C\"}' WHERE id = 'go_db'",
        [],
    )
    .unwrap();
    drop(db);

    let listed2 = ProviderService::list(&fixture.state, AppType::OpenCode).unwrap();
    let bound_after = listed2.get("opencode-go").unwrap();
    assert_eq!(bound_after.settings_config["options"]["apiKey"], "db-key-C");
    assert_eq!(
        bound_after.settings_config["models"]["glm-5"]["name"],
        "GLM-5"
    );
    assert_eq!(bound_after.settings_config["options"]["timeout"], 60000);
}

#[test]
#[serial]
fn opencode_go_custom_relay_base_url_skips_official_usage_script_and_native_key() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go_db', 'opencode-go', 'db',
            '{\"type\":\"key\",\"key\":\"oc_sk_official\"}', 1, 1);",
    )
    .unwrap();
    drop(db);

    fs::write(
        &fixture.config_path,
        json!({
            "provider": {
                "opencode-go": {
                    "npm": "@ai-sdk/openai-compatible",
                    "models": { "m1": { "name": "M1" } },
                    "options": {
                        "baseURL": "https://relay.example.com/v1",
                        "apiKey": "rk-relay-secret"
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let imported = fixture.imported();
    assert_eq!(imported.opencode_credential_integration(), None);
    assert!(imported
        .meta
        .as_ref()
        .and_then(|m| m.usage_script.as_ref())
        .is_none());
    assert!(imported
        .meta
        .as_ref()
        .and_then(|m| m.partner_promotion_key.as_ref())
        .is_none());
    assert_eq!(
        imported.resolve_usage_credentials(&AppType::OpenCode),
        (
            "https://relay.example.com/v1".to_string(),
            "rk-relay-secret".to_string()
        )
    );

    // Even with an empty apiKey, a relay baseURL must never read native OpenCode Go credentials.
    let mut relay_no_key = imported;
    relay_no_key.settings_config["options"]
        .as_object_mut()
        .unwrap()
        .remove("apiKey");
    assert_eq!(
        relay_no_key.resolve_usage_credentials(&AppType::OpenCode),
        ("https://relay.example.com/v1".to_string(), String::new())
    );
}

#[test]
#[serial]
fn opencode_go_remove_with_two_keys_keeps_card_removed_with_original_key_until_readded() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go_a', 'opencode-go', 'key A',
            '{\"type\":\"key\",\"key\":\"key-A\"}', 1, 2);
         INSERT INTO credential VALUES ('go_b', 'opencode-go', 'key B',
            '{\"type\":\"key\",\"key\":\"key-B\"}', 0, 1);",
    )
    .unwrap();
    drop(db);

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let imported = fixture.imported();
    assert_eq!(imported.opencode_credential_id(), Some("go_a"));
    assert_eq!(imported.settings_config["options"]["apiKey"], "key-A");

    ProviderService::remove_from_live_config(&fixture.state, AppType::OpenCode, "opencode-go")
        .unwrap();

    // Only go_a should be removed; go_b remains active in opencode.db.
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let remaining: Vec<(String, i64)> = db
        .prepare("SELECT id, active FROM credential ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    drop(db);
    assert_eq!(remaining, vec![("go_b".to_string(), 1)]);

    // Card must stay removed with key-A intact across live ID query, list(), and full import.
    assert!(!super::live::get_opencode_live_provider_ids(&fixture.state)
        .unwrap()
        .contains(&"opencode-go".to_string()));
    let listed = ProviderService::list(&fixture.state, AppType::OpenCode).unwrap();
    let card = listed.get("opencode-go").unwrap();
    assert_eq!(card.settings_config["options"]["apiKey"], "key-A");
    assert_eq!(
        card.meta.as_ref().and_then(|m| m.live_config_managed),
        Some(false)
    );
    assert!(card.is_opencode_credential_removed());
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    assert_eq!(
        fixture.imported().settings_config["options"]["apiKey"],
        "key-A"
    );

    // Editing immediately after remove with a stale pre-removal snapshot must NOT re-add the card.
    let mut stale_after_remove = imported.clone();
    stale_after_remove.notes = Some("edited right after remove".to_string());
    ProviderService::update(&fixture.state, AppType::OpenCode, None, stale_after_remove).unwrap();
    let after_stale_edit = fixture.imported();
    assert_eq!(
        after_stale_edit
            .meta
            .as_ref()
            .and_then(|m| m.live_config_managed),
        Some(false)
    );
    assert!(after_stale_edit.is_opencode_credential_removed());
    assert_eq!(after_stale_edit.opencode_credential_id(), None);
    assert_eq!(
        after_stale_edit.notes.as_deref(),
        Some("edited right after remove")
    );
    assert!(!super::live::get_opencode_live_provider_ids(&fixture.state)
        .unwrap()
        .contains(&"opencode-go".to_string()));
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let remaining_after_stale: Vec<(String, i64)> = db
        .prepare("SELECT id, active FROM credential ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    drop(db);
    assert_eq!(remaining_after_stale, vec![("go_b".to_string(), 1)]);

    // Editing the removed card keeps it removed and does not touch go_b in opencode.db.
    let mut edited = fixture.imported();
    edited.settings_config["options"]["apiKey"] = json!("key-A-edited");
    ProviderService::update(&fixture.state, AppType::OpenCode, None, edited).unwrap();
    let after_edit = fixture.imported();
    assert_eq!(
        after_edit.meta.as_ref().and_then(|m| m.live_config_managed),
        Some(false)
    );
    assert!(after_edit.is_opencode_credential_removed());
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let go_b_key: String = db
        .query_row("SELECT value FROM credential WHERE id = 'go_b'", [], |r| {
            r.get(0)
        })
        .unwrap();
    drop(db);
    assert!(go_b_key.contains("key-B"));

    // Re-adding via switch() inserts key-A-edited as a new active row without overwriting go_b.
    ProviderService::switch(&fixture.state, AppType::OpenCode, "opencode-go").unwrap();
    let readded = fixture.imported();
    assert_eq!(
        readded.meta.as_ref().and_then(|m| m.live_config_managed),
        Some(true)
    );
    assert!(!readded.is_opencode_credential_removed());
    assert!(super::live::get_opencode_live_provider_ids(&fixture.state)
        .unwrap()
        .contains(&"opencode-go".to_string()));
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let rows: Vec<(String, String, i64)> = db
        .prepare("SELECT id, value, active FROM credential ORDER BY active DESC, id ASC")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    drop(db);
    assert_eq!(rows.len(), 2);
    assert!(rows[0].1.contains("key-A-edited") && rows[0].2 == 1);
    assert_eq!(rows[1].0, "go_b");
    assert!(rows[1].1.contains("key-B") && rows[1].2 == 0);
}

#[test]
#[serial]
fn opencode_go_editing_bound_card_to_relay_base_url_is_rejected_without_touching_store_or_config() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = Fixture::new();
    let db_path = opencode_config::get_opencode_db_path();
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
         CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
            value TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go_official', 'opencode-go', 'official',
            '{\"type\":\"key\",\"key\":\"oc_sk_official\"}', 1, 1);",
    )
    .unwrap();
    drop(db);

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let mut card = fixture.imported();
    assert_eq!(card.opencode_credential_integration(), Some("opencode-go"));

    // Editing an active bound Go card to a third-party relay baseURL must be rejected.
    card.settings_config = json!({
        "options": {
            "baseURL": "https://relay.example.com/v1",
            "apiKey": "rk-relay-secret"
        }
    });
    assert!(
        ProviderService::update(&fixture.state, AppType::OpenCode, None, card.clone()).is_err()
    );
    assert!(!fixture.config_path.exists());
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let official_val: String = db
        .query_row(
            "SELECT value FROM credential WHERE id = 'go_official'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(db);
    assert!(official_val.contains("oc_sk_official"));
    let saved = fixture.imported();
    assert_eq!(saved.opencode_credential_integration(), Some("opencode-go"));
    assert_eq!(saved.settings_config["options"]["apiKey"], "oc_sk_official");

    // Removing the card first still rejects non-official baseURL edits on the bound card.
    ProviderService::remove_from_live_config(&fixture.state, AppType::OpenCode, "opencode-go")
        .unwrap();
    let before_removed_edit = fixture.imported();
    assert!(ProviderService::update(&fixture.state, AppType::OpenCode, None, card).is_err());
    let after_removed_edit = fixture.imported();
    assert_eq!(
        after_removed_edit.settings_config,
        before_removed_edit.settings_config
    );
    assert_eq!(
        after_removed_edit.opencode_credential_integration(),
        Some("opencode-go")
    );
    assert!(after_removed_edit.is_opencode_credential_removed());
    assert!(!fixture.config_path.exists());
}

#[test]
#[serial]
fn opencode_go_custom_relay_preserves_non_token_plan_usage_script_on_reimport() {
    let fixture = Fixture::new();
    fs::write(
        &fixture.config_path,
        json!({
            "provider": {
                "opencode-go": {
                    "npm": "@ai-sdk/openai-compatible",
                    "models": { "m1": { "name": "M1" } },
                    "options": {
                        "baseURL": "https://relay.example.com/v1",
                        "apiKey": "rk-relay-secret"
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    let mut card = fixture.imported();
    let meta = card.meta.get_or_insert_with(Default::default);
    meta.usage_script = Some(crate::provider::UsageScript {
        enabled: true,
        language: "javascript".to_string(),
        code: "return { isValid: true };".to_string(),
        timeout: None,
        api_key: None,
        base_url: None,
        access_token: Some("new-api-token".to_string()),
        user_id: None,
        template_type: Some("new_api".to_string()),
        auto_query_interval: Some(5),
        // Simulate switching template in UsageScriptModal where stale coding_plan_provider remains.
        coding_plan_provider: Some("opencode_go".to_string()),
        access_key_id: None,
        secret_access_key: None,
        team_organization_id: None,
        team_project_id: None,
    });
    fixture
        .state
        .db
        .save_provider(&AppType::OpenCode, &card)
        .unwrap();

    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    let after = fixture.imported();
    let script = after
        .meta
        .as_ref()
        .and_then(|m| m.usage_script.as_ref())
        .expect("custom non-token_plan usage_script must be preserved");
    assert_eq!(script.template_type.as_deref(), Some("new_api"));
    assert_eq!(script.access_token.as_deref(), Some("new-api-token"));
}
