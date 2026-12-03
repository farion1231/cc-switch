use super::{ProviderService, SwitchResult};
use crate::{
    app_config::AppType,
    error::AppError,
    provider::{Provider, ProviderMeta},
    stepcode_config::{self, Change},
    store::AppState,
};
use indexmap::IndexMap;
use serde_json::Value;
use std::collections::HashSet;

fn prepare(provider: &mut Provider) -> Result<(), AppError> {
    provider.in_failover_queue = false;
    provider.meta = provider.meta.take().map(|meta| ProviderMeta {
        usage_script: meta.usage_script,
        is_partner: meta.is_partner,
        partner_promotion_key: meta.partner_promotion_key,
        ..Default::default()
    });
    ProviderService::validate_provider_settings(&AppType::StepCode, provider)?;
    ProviderService::normalize_usage_script_credential_overrides(&AppType::StepCode, provider);
    Ok(())
}

fn align_native_display_name(provider: &mut Provider) {
    let Some(config) = provider.settings_config.as_object_mut() else {
        return;
    };
    if config.contains_key("name") {
        config.insert("name".to_string(), Value::String(provider.name.clone()));
    }
}

pub(super) fn list(state: &AppState) -> Result<IndexMap<String, Provider>, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    if let Err(error) = sync_native(state) {
        log::warn!("Failed to read Step Code providers; showing saved catalog: {error}");
    }
    Ok(state.db.get_provider_rows(&AppType::StepCode)?.readable)
}

fn sync_native(state: &AppState) -> Result<usize, AppError> {
    let native = stepcode_config::get_providers()?;
    let rows = state.db.get_provider_rows(&AppType::StepCode)?;
    for entry in &rows.unreadable {
        log::warn!(
            "Skipping unreadable Step Code provider row '{}' during native sync: {}",
            entry.id,
            entry.error
        );
    }
    let (saved, unreadable_ids) = rows.into_readable_and_unreadable_ids();
    let unreadable: HashSet<&str> = unreadable_ids.iter().map(String::as_str).collect();
    let mut changed = 0;
    for (id, config) in native {
        if id.eq_ignore_ascii_case("step") || unreadable.contains(id.as_str()) {
            continue;
        }
        if let Err(error) = stepcode_config::validate_provider(&id, &config) {
            log::warn!("Skipping invalid native Step Code provider '{id}': {error}");
            continue;
        }
        let mut provider = saved.get(&id).cloned().unwrap_or_else(|| {
            let name = config
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&id);
            let mut provider = Provider::with_id(id.clone(), name.into(), config.clone(), None);
            provider.category = Some("custom".into());
            provider.icon = Some("stepfun".into());
            provider
        });
        if saved.contains_key(&id) && provider.settings_config == config {
            continue;
        }
        provider.settings_config = config;
        state.db.save_provider(&AppType::StepCode, &provider)?;
        changed += 1;
    }
    Ok(changed)
}

pub(super) fn import_from_live(state: &AppState) -> Result<usize, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    sync_native(state)
}

pub(super) fn add(
    state: &AppState,
    mut provider: Provider,
    add_to_live: bool,
) -> Result<bool, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    prepare(&mut provider)?;
    align_native_display_name(&mut provider);
    if state
        .db
        .get_provider_by_id(&provider.id, &AppType::StepCode)?
        .is_some()
    {
        return Err(AppError::Config("stepcode.errors.duplicateProvider".into()));
    }
    let commit = |_| {
        state.db.save_provider(&AppType::StepCode, &provider)?;
        Ok(true)
    };
    if add_to_live {
        stepcode_config::change_and_commit(
            &provider.id,
            Some(&provider.settings_config),
            Change::Insert,
            commit,
        )
    } else {
        if stepcode_config::get_providers()?.contains_key(&provider.id) {
            return Err(AppError::Config("stepcode.errors.duplicateProvider".into()));
        }
        commit(None)
    }
}

pub(super) fn update(
    state: &AppState,
    original_id: Option<&str>,
    mut provider: Provider,
) -> Result<bool, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    if original_id.is_some_and(|id| id != provider.id) {
        return Err(AppError::Config("stepcode.errors.renameProvider".into()));
    }
    let existing = state
        .db
        .get_provider_by_id(&provider.id, &AppType::StepCode)?
        .ok_or_else(|| AppError::Config("stepcode.errors.providerMissing".into()))?;
    prepare(&mut provider)?;
    align_native_display_name(&mut provider);
    stepcode_config::change_and_commit(
        &provider.id,
        Some(&provider.settings_config),
        Change::ReplaceIfPresent(Some(&existing.settings_config)),
        |_| {
            state.db.save_provider(&AppType::StepCode, &provider)?;
            Ok(true)
        },
    )
}

pub(super) fn delete(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    stepcode_config::change_and_commit(id, None, Change::Remove, |_| {
        state.db.delete_provider(&AppType::StepCode, id)
    })
}

pub(super) fn remove(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    let mut provider = state
        .db
        .get_provider_by_id(id, &AppType::StepCode)?
        .ok_or_else(|| AppError::Config("stepcode.errors.providerMissing".into()))?;
    stepcode_config::change_and_commit(id, None, Change::Remove, |old| {
        if let Some(config) = old {
            provider.settings_config = config;
            state.db.save_provider(&AppType::StepCode, &provider)?;
        }
        Ok(())
    })
}

pub(super) fn enable(state: &AppState, id: &str) -> Result<SwitchResult, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    let mut provider = state
        .db
        .get_provider_by_id(id, &AppType::StepCode)?
        .ok_or_else(|| AppError::Config("stepcode.errors.providerMissing".into()))?;
    if let Some(native) = stepcode_config::get_providers()?.get(id) {
        stepcode_config::validate_provider(id, native)?;
        provider.settings_config = native.clone();
        state.db.save_provider(&AppType::StepCode, &provider)?;
        return Ok(SwitchResult::default());
    }
    ProviderService::validate_provider_settings(&AppType::StepCode, &provider)?;
    stepcode_config::change_and_commit(id, Some(&provider.settings_config), Change::Insert, |_| {
        Ok(SwitchResult::default())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::Database, stepcode_config::test_support::TestAgentDir};
    use serde_json::json;
    use std::{fs, sync::Arc};

    fn provider() -> Provider {
        Provider::with_id(
            "cc-switch-test".into(),
            "Test".into(),
            json!({
                "baseUrl": "https://example.com/v1",
                "apiKey": "sk-test",
                "api": "openai-completions",
                "models": [{"id": "model-a"}]
            }),
            None,
        )
    }

    #[test]
    #[serial_test::serial]
    fn rejects_reserved_step_key_on_add() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut reserved = provider();
        reserved.id = "STEP".into();
        let err = ProviderService::add(&state, AppType::StepCode, reserved, true).unwrap_err();
        assert!(
            matches!(err, AppError::InvalidInput(ref k) if k == "stepcode.errors.reservedStepKey")
        );
        assert!(!stepcode_config::get_stepcode_models_path()
            .unwrap()
            .exists());
    }

    #[test]
    #[serial_test::serial]
    fn membership_add_update_remove_enable_delete_preserves_config_toml() {
        let _agent = TestAgentDir::new();
        let config_path = stepcode_config::get_stepcode_config_path().unwrap();
        let defaults = "defaultProvider = \"step\"\ndefaultModel = \"step-3.5-flash\"\n";
        fs::write(&config_path, defaults).unwrap();

        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        ProviderService::add(&state, AppType::StepCode, provider(), true).unwrap();
        assert!(stepcode_config::get_providers()
            .unwrap()
            .contains_key("cc-switch-test"));

        let mut changed = provider();
        changed.settings_config["models"][0]["id"] = json!("model-b");
        ProviderService::update(&state, AppType::StepCode, None, changed).unwrap();
        assert_eq!(
            stepcode_config::get_providers().unwrap()["cc-switch-test"]["models"][0]["id"],
            "model-b"
        );

        ProviderService::remove_from_live_config(&state, AppType::StepCode, "cc-switch-test")
            .unwrap();
        assert!(stepcode_config::get_providers().unwrap().is_empty());

        ProviderService::switch(&state, AppType::StepCode, "cc-switch-test").unwrap();
        assert_eq!(
            stepcode_config::get_providers().unwrap()["cc-switch-test"]["models"][0]["id"],
            "model-b"
        );

        ProviderService::delete(&state, AppType::StepCode, "cc-switch-test").unwrap();
        assert!(stepcode_config::get_providers().unwrap().is_empty());
        assert_eq!(fs::read_to_string(&config_path).unwrap(), defaults);
    }

    #[test]
    #[serial_test::serial]
    fn native_sync_imports_custom_providers_with_stepfun_icon_and_skips_reserved_step() {
        let _agent = TestAgentDir::new();
        let path = stepcode_config::get_stepcode_models_path().unwrap();
        fs::write(
            &path,
            r#"{
                "providers": {
                    "step": { "baseUrl": "https://api.stepfun.com/v1" },
                    "deepseek": {
                        "name": "DeepSeek",
                        "baseUrl": "https://api.deepseek.com/v1",
                        "api": "openai-completions",
                        "models": [{"id": "deepseek-chat"}]
                    }
                }
            }"#,
        )
        .unwrap();

        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let listed = list(&state).unwrap();
        assert!(!listed.contains_key("step"));
        assert!(listed.contains_key("deepseek"));
        assert_eq!(listed["deepseek"].name, "DeepSeek");
        assert_eq!(listed["deepseek"].icon.as_deref(), Some("stepfun"));
        assert_eq!(listed["deepseek"].category.as_deref(), Some("custom"));
    }

    #[test]
    #[serial_test::serial]
    fn usage_metadata_update_preserves_native_settings() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let baseline = provider();
        add(&state, baseline.clone(), true).unwrap();

        let mut external = baseline.settings_config.clone();
        external["apiKey"] = json!("rotated-outside");
        stepcode_config::change_and_commit(
            &baseline.id,
            Some(&external),
            Change::ReplaceIfPresent(None),
            |_| Ok(()),
        )
        .unwrap();
        let path = stepcode_config::get_stepcode_models_path().unwrap();
        let native_bytes = fs::read(&path).unwrap();
        let script = serde_json::from_value(json!({
            "enabled": true,
            "language": "javascript",
            "code": "return {}",
        }))
        .unwrap();

        ProviderService::update_pi_usage_script(&state, AppType::StepCode, &baseline.id, script)
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), native_bytes);
        let saved = list(&state).unwrap();
        let saved = &saved[&baseline.id];
        assert_eq!(saved.settings_config, external);
        assert_eq!(
            saved
                .meta
                .as_ref()
                .unwrap()
                .usage_script
                .as_ref()
                .unwrap()
                .code,
            "return {}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn db_failure_restores_native_bytes_and_catalog_only_add_does_not_write() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        add(&state, provider(), false).unwrap();
        assert!(!stepcode_config::get_stepcode_models_path()
            .unwrap()
            .exists());

        enable(&state, "cc-switch-test").unwrap();
        let path = stepcode_config::get_stepcode_models_path().unwrap();
        let bytes = fs::read(&path).unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        assert!(remove(&state, "cc-switch-test").is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(delete(&state, "cc-switch-test").is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    #[serial_test::serial]
    fn sync_native_skips_invalid_entries_and_unreadable_db_rows() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));

        // Seed one DB row and corrupt its stored JSON so get_provider_rows marks it unreadable
        let mut corrupted = provider();
        corrupted.id = "corrupted".into();
        state
            .db
            .save_provider(&AppType::StepCode, &corrupted)
            .unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE providers SET settings_config = '{not-json' WHERE app_type = 'stepcode' AND id = 'corrupted'",
                [],
            )
            .unwrap();

        let path = stepcode_config::get_stepcode_models_path().unwrap();
        fs::write(
            &path,
            r#"{
                "providers": {
                    "good": {
                        "name": "Good",
                        "baseUrl": "https://good.example/v1",
                        "api": "google-generative-ai",
                        "models": [{"id": "gemini-2.5-pro", "contextWindow": 1000000}]
                    },
                    "broken": {
                        "baseUrl": "https://broken.example/v1",
                        "models": [{"id": "bad", "contextWindow": 0.5}]
                    },
                    "corrupted": {
                        "baseUrl": "https://corrupted.example/v1",
                        "models": [{"id": "m"}]
                    }
                }
            }"#,
        )
        .unwrap();

        let listed = list(&state).unwrap();
        assert!(listed.contains_key("good"));
        assert!(!listed.contains_key("broken"));
        assert!(!listed.contains_key("corrupted"));

        // Unreadable DB row was left untouched rather than overwritten
        let rows = state.db.get_provider_rows(&AppType::StepCode).unwrap();
        assert_eq!(rows.unreadable.len(), 1);
        assert_eq!(rows.unreadable[0].id, "corrupted");

        // Enabling a DB provider whose live entry is invalid must fail instead of copying it
        let mut bad_saved = provider();
        bad_saved.id = "broken".into();
        state
            .db
            .save_provider(&AppType::StepCode, &bad_saved)
            .unwrap();
        assert!(enable(&state, "broken").is_err());
    }

    #[test]
    #[serial_test::serial]
    fn update_rejects_stale_overwrite_after_external_api_key_rotation() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let baseline = provider();
        add(&state, baseline.clone(), true).unwrap();

        // Simulate external credential rotation directly in models.json
        let mut rotated = baseline.settings_config.clone();
        rotated["apiKey"] = json!("sk-rotated-outside");
        stepcode_config::change_and_commit(
            &baseline.id,
            Some(&rotated),
            Change::ReplaceIfPresent(None),
            |_| Ok(()),
        )
        .unwrap();

        // Stale edit carrying old apiKey must fail with externalChange instead of clobbering
        let mut stale = baseline.clone();
        stale.settings_config["models"][0]["id"] = json!("model-b");
        let err = update(&state, Some(&baseline.id), stale).unwrap_err();
        assert!(
            matches!(err, AppError::Conflict(ref k) if k == "stepcode.errors.externalChange"),
            "expected externalChange conflict, got: {err:?}"
        );
        assert_eq!(
            stepcode_config::get_providers().unwrap()[&baseline.id]["apiKey"],
            json!("sk-rotated-outside")
        );

        // Refreshing via list() syncs the rotated credential; subsequent update succeeds
        let refreshed = list(&state).unwrap();
        let mut fresh = refreshed[&baseline.id].clone();
        fresh.settings_config["models"][0]["id"] = json!("model-b");
        update(&state, Some(&baseline.id), fresh).unwrap();
        let live = stepcode_config::get_providers().unwrap();
        assert_eq!(live[&baseline.id]["apiKey"], json!("sk-rotated-outside"));
        assert_eq!(live[&baseline.id]["models"][0]["id"], json!("model-b"));
    }

    #[test]
    #[serial_test::serial]
    fn display_name_edit_persists_across_subsequent_list() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut initial = provider();
        initial.name = "Initial Name".into();
        initial.settings_config["name"] = json!("Initial Name");
        add(&state, initial.clone(), true).unwrap();

        let mut renamed = initial;
        renamed.name = "Renamed Provider".into();
        // Caller updates provider.name while settings_config still holds old native name
        update(&state, Some(&renamed.id), renamed.clone()).unwrap();

        assert_eq!(
            stepcode_config::get_providers().unwrap()[&renamed.id]["name"],
            json!("Renamed Provider")
        );
        let listed = list(&state).unwrap();
        assert_eq!(listed[&renamed.id].name, "Renamed Provider");
        assert_eq!(
            listed[&renamed.id].settings_config["name"],
            json!("Renamed Provider")
        );
    }

    #[test]
    #[serial_test::serial]
    fn add_and_update_validate_icon_and_usage_script_interval() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));

        let mut bad_icon = provider();
        bad_icon.icon = Some("data:image/png;base64,not-a-valid-png".into());
        assert!(ProviderService::add(&state, AppType::StepCode, bad_icon, false).is_err());

        let mut bad_script = provider();
        bad_script.meta = Some(ProviderMeta {
            usage_script: Some(
                serde_json::from_value(json!({
                    "enabled": true,
                    "language": "javascript",
                    "code": "return {}",
                    "autoQueryInterval": 1441
                }))
                .unwrap(),
            ),
            ..Default::default()
        });
        assert!(ProviderService::add(&state, AppType::StepCode, bad_script, false).is_err());

        // Add valid provider, then verify update also rejects invalid icon & usage script interval
        let valid = provider();
        ProviderService::add(&state, AppType::StepCode, valid.clone(), false).unwrap();

        let mut bad_icon_update = valid.clone();
        bad_icon_update.icon = Some("data:image/png;base64,not-a-valid-png".into());
        assert!(ProviderService::update(
            &state,
            AppType::StepCode,
            Some(&valid.id),
            bad_icon_update
        )
        .is_err());

        let mut bad_script_update = valid.clone();
        bad_script_update.meta = Some(ProviderMeta {
            usage_script: Some(
                serde_json::from_value(json!({
                    "enabled": true,
                    "language": "javascript",
                    "code": "return {}",
                    "autoQueryInterval": 1441
                }))
                .unwrap(),
            ),
            ..Default::default()
        });
        assert!(ProviderService::update(
            &state,
            AppType::StepCode,
            Some(&valid.id),
            bad_script_update
        )
        .is_err());
    }
}
