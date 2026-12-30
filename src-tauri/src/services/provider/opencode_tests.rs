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
        "CREATE TABLE credential (id TEXT, integration_id TEXT, label TEXT, value TEXT,
            connector_id TEXT, active INTEGER, time_created INTEGER);
         INSERT INTO credential VALUES ('go', 'opencode-go', 'default',
            '{\"type\":\"key\",\"key\":\"credential-test-key\"}', NULL, 1, 1);",
    )
    .unwrap();
    drop(db);
    let original_db = fs::read(&db_path).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );
    assert!(!fixture.config_path.exists());
    assert!(fixture
        .state
        .db
        .get_all_providers(&AppType::OpenCode)
        .unwrap()
        .is_empty());
    assert_eq!(fs::read(&db_path).unwrap(), original_db);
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
fn opencode_reimport_tracks_external_variants_order_and_preserves_it_on_save() {
    let fixture = Fixture::new();
    let jsonc_path = fixture.config_path.with_extension("jsonc");
    let initial = r#"{
  "provider": {
    "demo": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "Demo",
      "models": {
        "gpt-5": {
          "name": "GPT-5",
          "variants": {
            "low": {},
            "high": {}
          }
        }
      }
    }
  }
}
"#;
    fs::write(&jsonc_path, initial).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );

    // Externally swap key order to `high, low` in opencode.jsonc.
    let reordered = r#"{
  "provider": {
    "demo": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "Demo",
      "models": {
        "gpt-5": {
          "name": "GPT-5",
          "variants": {
            "high": {},
            "low": {}
          }
        }
      }
    }
  }
}
"#;
    fs::write(&jsonc_path, reordered).unwrap();

    // First re-import updates 1 provider; second re-import is a no-op (0).
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        0
    );

    // Updating only the provider's display name must preserve `high, low` on disk.
    let mut stored = fixture
        .state
        .db
        .get_provider_by_id("demo", &AppType::OpenCode)
        .unwrap()
        .unwrap();
    stored.name = "Demo Renamed".into();
    ProviderService::update(&fixture.state, AppType::OpenCode, None, stored).unwrap();

    let live = opencode_config::read_opencode_config().unwrap();
    let keys: Vec<&str> = live["provider"]["demo"]["models"]["gpt-5"]["variants"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["high", "low"]);
}

#[test]
#[serial]
fn opencode_update_rejects_duplicate_variants_parent_field_and_rolls_back_db() {
    let fixture = Fixture::new();
    let jsonc_path = fixture.config_path.with_extension("jsonc");
    let original = r#"{
  "provider": {
    "demo": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "Demo",
      "models": {
        "gpt-5": {
          "name": "GPT-5",
          "variants": { "moderate": { "other": true } },
          "variants": { "low": {}, "high": {} }
        }
      }
    }
  }
}
"#;
    fs::write(&jsonc_path, original).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );

    let before_db = fixture
        .state
        .db
        .get_provider_by_id("demo", &AppType::OpenCode)
        .unwrap()
        .unwrap();
    let mut edited = before_db.clone();
    let mut reordered = serde_json::Map::new();
    reordered.insert("high".into(), json!({}));
    reordered.insert("low".into(), json!({}));
    edited.settings_config["models"]["gpt-5"]["variants"] = serde_json::Value::Object(reordered);

    let err = ProviderService::update(&fixture.state, AppType::OpenCode, None, edited)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Cannot edit duplicate JSONC key: variants"),
        "unexpected error: {err}"
    );
    assert_eq!(fs::read_to_string(&jsonc_path).unwrap(), original);

    let after_db = fixture
        .state
        .db
        .get_provider_by_id("demo", &AppType::OpenCode)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(after_db).unwrap(),
        serde_json::to_value(before_db).unwrap()
    );
}

#[test]
#[serial]
fn opencode_update_preserves_comments_with_variant_renames_and_strips_transient_meta() {
    use std::collections::HashMap;

    let fixture = Fixture::new();
    let jsonc_path = fixture.config_path.with_extension("jsonc");
    let initial = r#"{
  "provider": {
    "demo": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "Demo",
      "models": {
        "gpt-5": {
          "name": "GPT-5",
          "variants": {
            // low lead
            "low": {}, // low inline
            // mid lead
            "mid": {}, // mid inline
            "high": {}
          }
        }
      }
    }
  }
}
"#;
    fs::write(&jsonc_path, initial).unwrap();
    assert_eq!(
        import_opencode_providers_from_live(&fixture.state).unwrap(),
        1
    );

    // Rename `low` -> `fast` and delete `mid` in one save with explicit rename hints.
    let mut renamed = fixture
        .state
        .db
        .get_provider_by_id("demo", &AppType::OpenCode)
        .unwrap()
        .unwrap();
    renamed.settings_config["models"]["gpt-5"]["variants"] = json!({
        "fast": {},
        "high": {}
    });
    let mut variant_renames = HashMap::new();
    variant_renames.insert(
        "gpt-5".to_string(),
        HashMap::from([("low".to_string(), "fast".to_string())]),
    );
    renamed
        .meta
        .get_or_insert_with(Default::default)
        .opencode_variant_renames = Some(variant_renames);

    ProviderService::update(&fixture.state, AppType::OpenCode, None, renamed).unwrap();

    // Transient rename hints must never be persisted in SQLite.
    let stored_after_rename = fixture
        .state
        .db
        .get_provider_by_id("demo", &AppType::OpenCode)
        .unwrap()
        .unwrap();
    assert!(stored_after_rename
        .meta
        .as_ref()
        .is_none_or(|meta| meta.opencode_variant_renames.is_none()));

    let after_rename_text = fs::read_to_string(&jsonc_path).unwrap();
    assert!(
        after_rename_text.contains("// low lead"),
        "{after_rename_text}"
    );
    assert!(
        after_rename_text.contains("// low inline"),
        "{after_rename_text}"
    );
    assert!(
        !after_rename_text.contains("// mid lead"),
        "{after_rename_text}"
    );
    assert!(
        !after_rename_text.contains("// mid inline"),
        "{after_rename_text}"
    );
    assert!(
        after_rename_text.find("\"fast\"").unwrap() < after_rename_text.find("\"high\"").unwrap()
    );

    // Now reorder `fast` after `high` and verify comments move with `fast`.
    let mut reordered = stored_after_rename;
    reordered.settings_config["models"]["gpt-5"]["variants"] = json!({
        "high": {},
        "fast": {}
    });
    ProviderService::update(&fixture.state, AppType::OpenCode, None, reordered).unwrap();

    let after_reorder_text = fs::read_to_string(&jsonc_path).unwrap();
    let high_pos = after_reorder_text.find("\"high\"").unwrap();
    let lead_pos = after_reorder_text.find("// low lead").unwrap();
    let fast_pos = after_reorder_text.find("\"fast\"").unwrap();
    let inline_pos = after_reorder_text.find("// low inline").unwrap();
    assert!(
        high_pos < lead_pos && lead_pos < fast_pos && fast_pos < inline_pos,
        "comments did not move with `fast`:\n{after_reorder_text}"
    );
}
