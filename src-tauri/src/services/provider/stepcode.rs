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

const STEP_BUILTIN_MODEL_IDS: &[&str] = &[
    "step-5-preview",
    "step-3.7-flash",
    "step-3.5-flash-2603",
    "step-3.5-flash",
    "step-router-v1",
];

fn official_not_a_model() -> AppError {
    AppError::localized(
        "stepcode.official.not_a_model",
        "Step Code 官方登录卡不会写进 models.json，请在供应商列表里点这张卡切换它的账号",
        "Step Code official sign-in cards are not written to models.json; switch its account from the provider card instead",
    )
}

fn first_custom_model_id(config: &Value) -> Option<String> {
    let models = config.get("models")?.as_array()?;
    let mut first_any: Option<&str> = None;
    for model in models {
        let Some(id) = model
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if first_any.is_none() {
            first_any = Some(id);
        }
        if !STEP_BUILTIN_MODEL_IDS.contains(&id) {
            return Some(id.to_string());
        }
    }
    first_any.map(str::to_string)
}

fn maybe_set_initial_default(provider: &Provider) {
    if stepcode_config::is_official_provider(provider) || stepcode_config::has_native_step_login() {
        return;
    }
    match stepcode_config::read_stepcode_native_defaults() {
        Ok(defaults) if defaults.default_provider.is_none() => {}
        Ok(_) => return,
        Err(error) => {
            log::warn!(
                "Skipping Step Code initial default for '{}': failed to read config.toml: {error}",
                provider.id
            );
            return;
        }
    }
    let first_model = first_custom_model_id(&provider.settings_config);
    if let Err(error) =
        stepcode_config::set_stepcode_default_model(&provider.id, first_model.as_deref())
    {
        log::warn!(
            "Failed to set initial Step Code default provider '{}': {error}",
            provider.id
        );
    }
}

fn clear_default_if_matches(id: &str) {
    if let Err(error) = stepcode_config::clear_stepcode_default_if_matches(id) {
        log::warn!("Failed to clear Step Code default provider '{id}': {error}");
    }
}

fn prepare(provider: &mut Provider) -> Result<(), AppError> {
    let official = stepcode_config::is_official_provider(provider);
    provider.in_failover_queue = false;
    provider.meta = provider.meta.take().map(|meta| ProviderMeta {
        usage_script: meta.usage_script,
        is_partner: meta.is_partner,
        partner_promotion_key: meta.partner_promotion_key,
        auth_binding: if official { meta.auth_binding } else { None },
        ..Default::default()
    });
    if official && stepcode_config::official_account_id(provider).is_none() {
        return Err(AppError::localized(
            "stepcode.official.unbound",
            "Step Code 官方登录卡必须绑定一个托管账号",
            "Step Code official sign-in card must be bound to a managed account",
        ));
    }
    ProviderService::validate_provider_settings(&AppType::StepCode, provider)?;
    ProviderService::normalize_usage_script_credential_overrides(&AppType::StepCode, provider);
    Ok(())
}

fn align_native_display_name(provider: &mut Provider) {
    if let Some(config) = provider.settings_config.as_object_mut() {
        if config.contains_key("name") {
            config.insert("name".to_string(), Value::String(provider.name.clone()));
        }
    }
}

fn load_provider(state: &AppState, id: &str) -> Result<Provider, AppError> {
    state
        .db
        .get_provider_by_id(id, &AppType::StepCode)?
        .ok_or_else(|| AppError::Config("stepcode.errors.providerMissing".into()))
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
        if id.eq_ignore_ascii_case("step")
            || unreadable.contains(id.as_str())
            || saved
                .get(&id)
                .is_some_and(stepcode_config::is_official_provider)
        {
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
            let mut p = Provider::with_id(id.clone(), name.into(), config.clone(), None);
            p.category = Some("custom".into());
            p.icon = Some("stepfun".into());
            p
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
    if state
        .db
        .get_provider_by_id(&provider.id, &AppType::StepCode)?
        .is_some()
    {
        return Err(AppError::Config("stepcode.errors.duplicateProvider".into()));
    }
    if stepcode_config::is_official_provider(&provider) {
        state.db.save_provider(&AppType::StepCode, &provider)?;
        return Ok(true);
    }
    align_native_display_name(&mut provider);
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
        )?;
        maybe_set_initial_default(&provider);
        Ok(true)
    } else if stepcode_config::get_providers()?.contains_key(&provider.id) {
        Err(AppError::Config("stepcode.errors.duplicateProvider".into()))
    } else {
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
    let existing = load_provider(state, &provider.id)?;
    prepare(&mut provider)?;
    let was_official = stepcode_config::is_official_provider(&existing);
    let is_official = stepcode_config::is_official_provider(&provider);
    if was_official != is_official {
        return Err(AppError::InvalidInput(
            "Cannot change Step Code provider between official and custom".into(),
        ));
    }
    if is_official {
        state.db.save_provider(&AppType::StepCode, &provider)?;
        return Ok(true);
    }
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
    if state
        .db
        .get_provider_by_id(id, &AppType::StepCode)?
        .is_some_and(|provider| stepcode_config::is_official_provider(&provider))
    {
        return state.db.delete_provider(&AppType::StepCode, id);
    }
    stepcode_config::change_and_commit(id, None, Change::Remove, |_| {
        state.db.delete_provider(&AppType::StepCode, id)
    })?;
    clear_default_if_matches(id);
    Ok(())
}

pub(super) fn remove(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    let mut provider = load_provider(state, id)?;
    if stepcode_config::is_official_provider(&provider) {
        return Err(official_not_a_model());
    }
    stepcode_config::change_and_commit(id, None, Change::Remove, |old| {
        if let Some(config) = old {
            provider.settings_config = config;
            state.db.save_provider(&AppType::StepCode, &provider)?;
        }
        Ok(())
    })?;
    clear_default_if_matches(id);
    Ok(())
}

pub(super) fn enable(state: &AppState, id: &str) -> Result<SwitchResult, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    let mut provider = load_provider(state, id)?;
    if stepcode_config::is_official_provider(&provider) {
        return Err(official_not_a_model());
    }
    if let Some(native) = stepcode_config::get_providers()?.get(id) {
        stepcode_config::validate_provider(id, native)?;
        provider.settings_config = native.clone();
        state.db.save_provider(&AppType::StepCode, &provider)?;
        maybe_set_initial_default(&provider);
        return Ok(SwitchResult::default());
    }
    ProviderService::validate_provider_settings(&AppType::StepCode, &provider)?;
    stepcode_config::change_and_commit(
        id,
        Some(&provider.settings_config),
        Change::Insert,
        |_| Ok(()),
    )?;
    maybe_set_initial_default(&provider);
    Ok(SwitchResult::default())
}

pub(super) fn set_default_model(
    state: &AppState,
    provider_id: &str,
    model_id: Option<&str>,
) -> Result<(), AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    let provider_id = provider_id.trim();
    if provider_id.is_empty() {
        return Err(AppError::InvalidInput(
            "Step Code default provider ID cannot be empty".into(),
        ));
    }
    let explicit_model = model_id.map(str::trim).filter(|m| !m.is_empty());
    if provider_id.eq_ignore_ascii_case("step") {
        return stepcode_config::set_stepcode_default_model("step", explicit_model);
    }
    if let Some(provider) = state
        .db
        .get_provider_by_id(provider_id, &AppType::StepCode)?
    {
        if stepcode_config::is_official_provider(&provider) {
            return Err(official_not_a_model());
        }
        if !stepcode_config::provider_exists(&provider.id)? {
            ProviderService::validate_provider_settings(&AppType::StepCode, &provider)?;
            stepcode_config::change_and_commit(
                &provider.id,
                Some(&provider.settings_config),
                Change::Insert,
                |_| Ok(()),
            )?;
        }
        let resolved_model = explicit_model
            .map(str::to_string)
            .or_else(|| first_custom_model_id(&provider.settings_config));
        return stepcode_config::set_stepcode_default_model(
            &provider.id,
            resolved_model.as_deref(),
        );
    }
    if let Some(native) = stepcode_config::get_providers()?.get(provider_id) {
        let resolved_model = explicit_model
            .map(str::to_string)
            .or_else(|| first_custom_model_id(native));
        return stepcode_config::set_stepcode_default_model(provider_id, resolved_model.as_deref());
    }
    Err(AppError::Config("stepcode.errors.providerMissing".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::Database, stepcode_config::test_support::TestAgentDir};
    use serde_json::json;
    use std::{fs, path::PathBuf, sync::Arc};

    fn env() -> (TestAgentDir, AppState) {
        (
            TestAgentDir::new(),
            AppState::new(Arc::new(Database::memory().unwrap())),
        )
    }

    fn models_path() -> PathBuf {
        stepcode_config::get_stepcode_models_path().unwrap()
    }

    fn live() -> IndexMap<String, Value> {
        stepcode_config::get_providers().unwrap()
    }

    fn p() -> Provider {
        let cfg = json!({
            "baseUrl": "https://example.com/v1", "apiKey": "sk-test",
            "api": "openai-completions", "models": [{"id": "model-a"}]
        });
        Provider::with_id("cc-switch-test".into(), "Test".into(), cfg, None)
    }

    fn rotate_live_key(id: &str, base: &Value, key: &str) -> Value {
        let mut rotated = base.clone();
        rotated["apiKey"] = json!(key);
        let ch = Change::ReplaceIfPresent(None);
        stepcode_config::change_and_commit(id, Some(&rotated), ch, |_| Ok(())).unwrap();
        rotated
    }

    #[test]
    #[serial_test::serial]
    fn rejects_reserved_step_key_on_add() {
        let (_agent, state) = env();
        let mut reserved = p();
        reserved.id = "STEP".into();
        let err = ProviderService::add(&state, AppType::StepCode, reserved, true).unwrap_err();
        assert!(
            matches!(err, AppError::InvalidInput(ref k) if k == "stepcode.errors.reservedStepKey")
        );
        assert!(!models_path().exists());
    }

    #[test]
    #[serial_test::serial]
    fn membership_add_update_remove_enable_delete_preserves_config_toml() {
        let (_agent, state) = env();
        let cfg_path = stepcode_config::get_stepcode_config_path().unwrap();
        let defaults = "defaultProvider = \"step\"\ndefaultModel = \"step-3.5-flash\"\n";
        fs::write(&cfg_path, defaults).unwrap();

        ProviderService::add(&state, AppType::StepCode, p(), true).unwrap();
        assert!(live().contains_key("cc-switch-test"));

        let mut changed = p();
        changed.settings_config["models"][0]["id"] = json!("model-b");
        ProviderService::update(&state, AppType::StepCode, None, changed).unwrap();
        assert_eq!(live()["cc-switch-test"]["models"][0]["id"], "model-b");

        ProviderService::remove_from_live_config(&state, AppType::StepCode, "cc-switch-test")
            .unwrap();
        assert!(live().is_empty());

        ProviderService::switch(&state, AppType::StepCode, "cc-switch-test").unwrap();
        assert_eq!(live()["cc-switch-test"]["models"][0]["id"], "model-b");

        ProviderService::delete(&state, AppType::StepCode, "cc-switch-test").unwrap();
        assert!(live().is_empty());
        assert_eq!(fs::read_to_string(&cfg_path).unwrap(), defaults);
    }

    #[test]
    #[serial_test::serial]
    fn native_sync_imports_custom_providers_with_stepfun_icon_and_skips_reserved_step() {
        let (_agent, state) = env();
        let raw = r#"{"providers":{"step":{"baseUrl":"https://api.stepfun.com/v1"},"deepseek":{"name":"DeepSeek","baseUrl":"https://api.deepseek.com/v1","api":"openai-completions","models":[{"id":"deepseek-chat"}]}}}"#;
        fs::write(models_path(), raw).unwrap();
        let listed = list(&state).unwrap();
        assert!(!listed.contains_key("step"));
        assert_eq!(listed["deepseek"].name, "DeepSeek");
        assert_eq!(listed["deepseek"].icon.as_deref(), Some("stepfun"));
        assert_eq!(listed["deepseek"].category.as_deref(), Some("custom"));
    }

    #[test]
    #[serial_test::serial]
    fn usage_metadata_update_preserves_native_settings() {
        let (_agent, state) = env();
        let base = p();
        add(&state, base.clone(), true).unwrap();
        let ext = rotate_live_key(&base.id, &base.settings_config, "rotated-outside");
        let bytes = fs::read(models_path()).unwrap();
        let val = json!({"enabled": true, "language": "javascript", "code": "return {}"});
        let script = serde_json::from_value(val).unwrap();
        ProviderService::update_pi_usage_script(&state, AppType::StepCode, &base.id, script)
            .unwrap();
        assert_eq!(fs::read(models_path()).unwrap(), bytes);
        let saved = &list(&state).unwrap()[&base.id];
        assert_eq!(saved.settings_config, ext);
        let code = &saved
            .meta
            .as_ref()
            .unwrap()
            .usage_script
            .as_ref()
            .unwrap()
            .code;
        assert_eq!(code, "return {}");
    }

    #[test]
    #[serial_test::serial]
    fn db_failure_restores_native_bytes_and_catalog_only_add_does_not_write() {
        let (_agent, state) = env();
        add(&state, p(), false).unwrap();
        assert!(!models_path().exists());
        enable(&state, "cc-switch-test").unwrap();
        let bytes = fs::read(models_path()).unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        assert!(remove(&state, "cc-switch-test").is_err());
        assert_eq!(fs::read(models_path()).unwrap(), bytes);
        assert!(delete(&state, "cc-switch-test").is_err());
        assert_eq!(fs::read(models_path()).unwrap(), bytes);
    }

    #[test]
    #[serial_test::serial]
    fn sync_native_skips_invalid_entries_and_unreadable_db_rows() {
        let (_agent, state) = env();
        let save = |id: &str| {
            let mut item = p();
            item.id = id.into();
            state.db.save_provider(&AppType::StepCode, &item).unwrap();
        };
        save("corrupted");
        let sql = "UPDATE providers SET settings_config = '{not-json' WHERE app_type = 'stepcode' AND id = 'corrupted'";
        state.db.conn.lock().unwrap().execute(sql, []).unwrap();
        let raw = r#"{"providers":{"good":{"name":"Good","baseUrl":"https://good.example/v1","api":"google-generative-ai","models":[{"id":"gemini-2.5-pro","contextWindow":1000000}]},"broken":{"baseUrl":"https://broken.example/v1","models":[{"id":"bad","contextWindow":0.5}]},"corrupted":{"baseUrl":"https://corrupted.example/v1","models":[{"id":"m"}]}}}"#;
        fs::write(models_path(), raw).unwrap();

        let listed = list(&state).unwrap();
        assert!(listed.contains_key("good"));
        assert!(!listed.contains_key("broken") && !listed.contains_key("corrupted"));
        let rows = state.db.get_provider_rows(&AppType::StepCode).unwrap();
        assert_eq!(rows.unreadable.len(), 1);
        assert_eq!(rows.unreadable[0].id, "corrupted");

        save("broken");
        assert!(enable(&state, "broken").is_err());
    }

    #[test]
    #[serial_test::serial]
    fn update_rejects_stale_overwrite_after_external_api_key_rotation() {
        let (_agent, state) = env();
        let base = p();
        add(&state, base.clone(), true).unwrap();
        rotate_live_key(&base.id, &base.settings_config, "sk-rotated-outside");

        let mut stale = base.clone();
        stale.settings_config["models"][0]["id"] = json!("model-b");
        let err = update(&state, Some(&base.id), stale).unwrap_err();
        assert!(matches!(err, AppError::Conflict(ref k) if k == "stepcode.errors.externalChange"));
        assert_eq!(live()[&base.id]["apiKey"], json!("sk-rotated-outside"));

        let mut fresh = list(&state).unwrap()[&base.id].clone();
        fresh.settings_config["models"][0]["id"] = json!("model-b");
        update(&state, Some(&base.id), fresh).unwrap();
        assert_eq!(live()[&base.id]["apiKey"], json!("sk-rotated-outside"));
        assert_eq!(live()[&base.id]["models"][0]["id"], json!("model-b"));
    }

    #[test]
    #[serial_test::serial]
    fn display_name_edit_persists_across_subsequent_list() {
        let (_agent, state) = env();
        let mut initial = p();
        initial.name = "Initial Name".into();
        initial.settings_config["name"] = json!("Initial Name");
        add(&state, initial.clone(), true).unwrap();

        let mut renamed = initial;
        renamed.name = "Renamed Provider".into();
        update(&state, Some(&renamed.id), renamed.clone()).unwrap();
        assert_eq!(live()[&renamed.id]["name"], json!("Renamed Provider"));
        let listed = &list(&state).unwrap()[&renamed.id];
        assert_eq!(listed.name, "Renamed Provider");
        assert_eq!(listed.settings_config["name"], json!("Renamed Provider"));
    }

    #[test]
    #[serial_test::serial]
    fn add_and_update_validate_icon_and_usage_script_interval() {
        let (_agent, state) = env();
        let bad_cases = |base: &Provider| {
            let mut icon = base.clone();
            icon.icon = Some("data:image/png;base64,not-a-valid-png".into());
            let mut script = base.clone();
            let val = json!({"enabled": true, "language": "javascript", "code": "return {}", "autoQueryInterval": 1441});
            script.meta = Some(ProviderMeta {
                usage_script: Some(serde_json::from_value(val).unwrap()),
                ..Default::default()
            });
            [icon, script]
        };
        let valid = p();
        for bad in bad_cases(&valid) {
            assert!(ProviderService::add(&state, AppType::StepCode, bad, false).is_err());
        }
        ProviderService::add(&state, AppType::StepCode, valid.clone(), false).unwrap();
        for bad in bad_cases(&valid) {
            assert!(
                ProviderService::update(&state, AppType::StepCode, Some(&valid.id), bad).is_err()
            );
        }
    }

    fn official_card(id: &str, account_id: Option<&str>) -> Provider {
        let mut card = Provider::with_id(id.into(), "Step Official".into(), json!({}), None);
        card.category = Some("official".into());
        if let Some(acc) = account_id {
            card.meta = Some(
                serde_json::from_value(json!({"authBinding": {
                    "source": "managed_account",
                    "authProvider": "stepcode_oauth",
                    "accountId": acc
                }}))
                .unwrap(),
            );
        }
        card
    }

    #[test]
    #[serial_test::serial]
    fn official_card_never_touches_models_json_and_requires_account_binding() {
        let _clean = crate::test_support::EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_agent, state) = env();

        // Missing auth binding is rejected
        let unbound = official_card("step-off-1", None);
        assert!(ProviderService::add(&state, AppType::StepCode, unbound, true).is_err());
        assert!(!models_path().exists());

        // Valid official card saves only to SQLite DB (never models.json)
        let card = official_card("step-off-1", Some("acc-1"));
        ProviderService::add(&state, AppType::StepCode, card.clone(), true).unwrap();
        assert!(!models_path().exists());
        assert!(stepcode_config::read_stepcode_native_defaults()
            .unwrap()
            .default_provider
            .is_none());
        let saved = &list(&state).unwrap()["step-off-1"];
        assert_eq!(
            stepcode_config::official_account_id(saved).as_deref(),
            Some("acc-1")
        );

        // Update saves only to DB and still validates icon/account binding
        let mut updated = card.clone();
        updated.name = "Step Work".into();
        ProviderService::update(&state, AppType::StepCode, Some(&card.id), updated).unwrap();
        assert!(!models_path().exists());
        assert_eq!(list(&state).unwrap()["step-off-1"].name, "Step Work");

        let mut bad_icon = card.clone();
        bad_icon.icon = Some("data:image/png;base64,not-a-valid-png".into());
        assert!(
            ProviderService::update(&state, AppType::StepCode, Some(&card.id), bad_icon).is_err()
        );

        // Enable/remove reject official cards without touching models.json
        assert!(ProviderService::switch(&state, AppType::StepCode, "step-off-1").is_err());
        assert!(
            ProviderService::remove_from_live_config(&state, AppType::StepCode, "step-off-1")
                .is_err()
        );
        assert!(!models_path().exists());

        // Delete removes from DB only
        ProviderService::delete(&state, AppType::StepCode, "step-off-1").unwrap();
        assert!(!list(&state).unwrap().contains_key("step-off-1"));
        assert!(!models_path().exists());
    }

    #[test]
    #[serial_test::serial]
    fn first_custom_provider_auto_sets_default_unless_native_login_or_existing_default() {
        let _clean = crate::test_support::EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_agent, state) = env();

        // Skips Step built-in model IDs when selecting the first custom model
        let mut first = p();
        first.id = "deepseek".into();
        first.settings_config["models"] =
            json!([{"id": "step-3.5-flash"}, {"id": "deepseek-chat"}]);
        ProviderService::add(&state, AppType::StepCode, first, true).unwrap();
        let defaults = stepcode_config::read_stepcode_native_defaults().unwrap();
        assert_eq!(defaults.default_provider.as_deref(), Some("deepseek"));
        assert_eq!(defaults.default_model.as_deref(), Some("deepseek-chat"));

        // Second custom provider does not overwrite existing defaultProvider
        let mut second = p();
        second.id = "openrouter".into();
        ProviderService::add(&state, AppType::StepCode, second, true).unwrap();
        let defaults = stepcode_config::read_stepcode_native_defaults().unwrap();
        assert_eq!(defaults.default_provider.as_deref(), Some("deepseek"));

        // Removing the active default custom provider clears defaultProvider/defaultModel
        ProviderService::remove_from_live_config(&state, AppType::StepCode, "deepseek").unwrap();
        let defaults = stepcode_config::read_stepcode_native_defaults().unwrap();
        assert_eq!(defaults.default_provider, None);
        assert_eq!(defaults.default_model, None);

        // When native Step login exists in auth.json, enabling a custom provider does not auto-default
        fs::write(
            stepcode_config::get_stepcode_auth_path().unwrap(),
            r#"{"step":{"type":"oauth","access":"tok-live"}}"#,
        )
        .unwrap();
        ProviderService::switch(&state, AppType::StepCode, "deepseek").unwrap();
        let defaults = stepcode_config::read_stepcode_native_defaults().unwrap();
        assert_eq!(defaults.default_provider, None);
    }

    #[test]
    #[serial_test::serial]
    fn set_default_model_activates_catalog_provider_and_preserves_comments() {
        let _clean = crate::test_support::EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_agent, state) = env();
        let cfg_path = stepcode_config::get_stepcode_config_path().unwrap();
        fs::write(
            &cfg_path,
            "#:schema https://stepcode.example/schema.json\n# User comment\n\n[mcp_servers.fs]\ncommand = \"npx\"\n",
        )
        .unwrap();

        // Add catalog-only provider (not in models.json yet)
        let mut catalog = p();
        catalog.id = "relay".into();
        catalog.settings_config["models"] = json!([{"id": "claude-sonnet-4"}, {"id": "gpt-4.1"}]);
        ProviderService::add(&state, AppType::StepCode, catalog, false).unwrap();
        assert!(!models_path().exists());

        // set_stepcode_default_model writes provider to models.json and updates config.toml
        ProviderService::set_stepcode_default_model(&state, "relay", None).unwrap();
        assert!(live().contains_key("relay"));
        let text = fs::read_to_string(&cfg_path).unwrap();
        assert!(text.contains("#:schema https://stepcode.example/schema.json"));
        assert!(text.contains("# User comment"));
        assert!(text.contains("[mcp_servers.fs]"));
        let defaults = stepcode_config::read_stepcode_native_defaults().unwrap();
        assert_eq!(defaults.default_provider.as_deref(), Some("relay"));
        assert_eq!(defaults.default_model.as_deref(), Some("claude-sonnet-4"));

        // Explicit model override
        ProviderService::set_stepcode_default_model(&state, "relay", Some("gpt-4.1")).unwrap();
        let defaults = stepcode_config::read_stepcode_native_defaults().unwrap();
        assert_eq!(defaults.default_model.as_deref(), Some("gpt-4.1"));

        // Deleting the default custom provider clears defaultProvider/defaultModel
        ProviderService::delete(&state, AppType::StepCode, "relay").unwrap();
        let defaults = stepcode_config::read_stepcode_native_defaults().unwrap();
        assert_eq!(defaults.default_provider, None);
        assert_eq!(defaults.default_model, None);
        let text = fs::read_to_string(&cfg_path).unwrap();
        assert!(text.contains("#:schema https://stepcode.example/schema.json"));
        assert!(text.contains("[mcp_servers.fs]"));
    }
}
