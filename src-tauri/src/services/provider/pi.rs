use super::{ProviderService, SwitchResult};
use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider::{Provider, ProviderMeta, UsageScript};
use crate::store::AppState;
use indexmap::IndexMap;
use serde_json::Value;

const PI_APP: &str = "pi";
/// Warning code carried in [`SwitchResult::warnings`] when enabling a provider
/// succeeded but its Pi default-model sync failed. The frontend maps it to a
/// toast; the provider switch itself must never fail because of it.
pub(crate) const PI_DEFAULT_MODEL_SYNC_FAILED_WARNING: &str = "pi_default_model_sync_failed";

pub(super) fn list(state: &AppState) -> Result<IndexMap<String, Provider>, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(PI_APP));
    match crate::pi_config::read_pi_native_providers() {
        Ok(native) => {
            if let Err(error) = sync_native_locked(state, &native) {
                log::warn!("Failed to sync Pi providers from native config: {error}");
            }
        }
        Err(error) => {
            log::warn!("Failed to read Pi providers; showing saved catalog: {error}");
        }
    }
    Ok(state.db.get_provider_rows(&AppType::Pi)?.readable)
}

pub(super) fn import_from_live(state: &AppState) -> Result<usize, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(PI_APP));
    let native = crate::pi_config::read_pi_native_providers()?;
    sync_native_locked(state, &native)
}

pub(super) fn add(
    state: &AppState,
    mut provider: Provider,
    add_to_live: bool,
) -> Result<bool, AppError> {
    let app_type = AppType::Pi;
    let _guard =
        futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
    strip_unsupported_pi_metadata(&mut provider);
    ProviderService::validate_provider_settings(&app_type, &provider)?;
    align_native_display_name(&mut provider);
    ProviderService::normalize_usage_script_credential_overrides(&app_type, &mut provider);

    if state
        .db
        .get_provider_by_id(&provider.id, &app_type)?
        .is_some()
    {
        return Err(AppError::InvalidInput(format!(
            "Pi provider '{}' already exists",
            provider.id
        )));
    }

    if !add_to_live && crate::pi_config::pi_provider_exists(&provider.id)? {
        return Err(AppError::InvalidInput(format!(
            "Pi provider key '{}' already exists in models.json",
            provider.id
        )));
    }

    let native_inserted = if add_to_live {
        crate::pi_config::insert_pi_provider(&provider.id, &provider.settings_config)?
    } else {
        false
    };

    if let Err(error) = state.db.save_provider(&app_type, &provider) {
        if native_inserted {
            if let Err(rollback) = crate::pi_config::remove_pi_provider_if_matches(
                &provider.id,
                &provider.settings_config,
            ) {
                return Err(AppError::Config(format!(
                    "failed to save Pi provider: {error}; native rollback failed: {rollback}"
                )));
            }
        }
        return Err(error);
    }
    Ok(true)
}

// Pi、Omp、StepCode 的用量脚本只更新数据库，避免用旧快照覆盖外部修改过的原生配置。
pub(super) fn update_usage_script(
    state: &AppState,
    app_type: AppType,
    id: &str,
    script: UsageScript,
) -> Result<bool, AppError> {
    if !matches!(app_type, AppType::Pi | AppType::Omp | AppType::StepCode) {
        return Err(AppError::InvalidInput(
            "Usage metadata updates only support Pi, Omp, and Step Code".into(),
        ));
    }
    let _guard =
        futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
    super::validate_usage_script(&script)?;

    let mut provider = state.db.get_provider_by_id(id, &app_type)?.ok_or_else(|| {
        AppError::InvalidInput(format!("{} provider '{id}' not found", app_type.as_str()))
    })?;
    provider
        .meta
        .get_or_insert_with(ProviderMeta::default)
        .usage_script = Some(script);
    strip_unsupported_pi_metadata(&mut provider);
    ProviderService::normalize_usage_script_credential_overrides(&app_type, &mut provider);
    state.db.save_provider(&app_type, &provider)?;
    Ok(true)
}

/// Save the provider's row and its live `models.json` node.
///
/// The save never writes Pi's `settings.json` default: that is the one explicit
/// [`sync_native_default`] request the form sends after a successful save, so
/// one save is one write and a conflict reaches the user instead of being
/// retried by a second request.
pub(super) fn update(
    state: &AppState,
    original_id: Option<&str>,
    mut provider: Provider,
) -> Result<bool, AppError> {
    let app_type = AppType::Pi;
    let _guard =
        futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
    let original_id = original_id.unwrap_or(&provider.id).to_string();

    state
        .db
        .get_provider_by_id(&original_id, &app_type)?
        .ok_or_else(|| AppError::InvalidInput(format!("Pi provider '{original_id}' not found")))?;

    strip_unsupported_pi_metadata(&mut provider);
    ProviderService::validate_provider_settings(&app_type, &provider)?;
    ProviderService::normalize_usage_script_credential_overrides(&app_type, &mut provider);

    if original_id != provider.id {
        return super::pi_family::rename(state, &app_type, &original_id, &provider);
    }

    let previous_native =
        crate::pi_config::replace_pi_provider_if_present(&original_id, &provider.settings_config)?;
    if let Err(error) = state.db.save_provider(&app_type, &provider) {
        if let Some(previous_native) = previous_native.as_ref() {
            if let Err(rollback) = crate::pi_config::replace_pi_provider(
                &original_id,
                &provider.settings_config,
                previous_native,
            ) {
                return Err(AppError::Config(format!(
                    "failed to save Pi provider: {error}; native rollback failed: {rollback}"
                )));
            }
        }
        return Err(error);
    }
    Ok(true)
}

pub(super) fn delete(state: &AppState, id: &str) -> Result<(), AppError> {
    let app_type = AppType::Pi;
    let _guard =
        futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
    let Some(_) = state.db.get_provider_by_id(id, &app_type)? else {
        return Ok(());
    };
    // Delete is intentionally keyed by provider ID. Once the user confirms
    // deleting the provider itself, supported field edits do not change that
    // intent; the latest native value is retained only for rollback.
    let removed = crate::pi_config::remove_pi_provider(id)?;

    if let Err(error) = state.db.delete_provider(&app_type, id) {
        if let Some(removed) = removed.as_ref() {
            if let Err(rollback) = crate::pi_config::restore_pi_provider_if_missing(id, removed) {
                return Err(AppError::Config(format!(
                    "failed to delete Pi provider: {error}; native rollback failed: {rollback}"
                )));
            }
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn remove(state: &AppState, id: &str) -> Result<(), AppError> {
    let app_type = AppType::Pi;
    let _guard =
        futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
    let provider = state
        .db
        .get_provider_by_id(id, &app_type)?
        .ok_or_else(|| AppError::InvalidInput(format!("Pi provider '{id}' not found")))?;
    let Some(removed) = crate::pi_config::remove_pi_provider(id)? else {
        return Ok(());
    };
    let mut synced = provider;
    merge_native_config(&mut synced, removed.clone());
    if let Err(error) = state.db.save_provider(&app_type, &synced) {
        if let Err(rollback) = crate::pi_config::restore_pi_provider_if_missing(id, &removed) {
            return Err(AppError::Config(format!(
                "failed to preserve Pi provider before removal: {error}; native rollback failed: {rollback}"
            )));
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn enable(state: &AppState, id: &str) -> Result<SwitchResult, AppError> {
    let app_type = AppType::Pi;
    let _guard =
        futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
    let provider = state
        .db
        .get_provider_by_id(id, &app_type)?
        .ok_or_else(|| AppError::InvalidInput(format!("Pi provider '{id}' not found")))?;

    if let Some(native) = crate::pi_config::read_pi_native_provider(id)? {
        let mut synced = provider;
        merge_native_config(&mut synced, native);
        state.db.save_provider(&app_type, &synced)?;
        return Ok(default_sync_result(&synced));
    }

    ProviderService::validate_provider_settings(&app_type, &provider)?;
    crate::pi_config::insert_pi_provider(id, &provider.settings_config)?;
    Ok(default_sync_result(&provider))
}

/// Sync Pi's `settings.json` default for one saved provider on request from the
/// form, which sends it once after a successful save (see [`update`]).
///
/// The provider is re-read from the database so only the persisted switch can
/// authorize the write, and nothing is written for a provider that is not
/// currently live in `models.json` (so saving a disabled provider never writes a
/// dangling default). A failed write is returned so the form can warn about it;
/// it never undoes the save that preceded it.
pub(super) fn sync_native_default(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(PI_APP));
    let provider = state
        .db
        .get_provider_by_id(id, &AppType::Pi)?
        .ok_or_else(|| AppError::InvalidInput(format!("Pi provider '{id}' not found")))?;
    if !crate::pi_config::pi_provider_exists(id)? {
        return Ok(());
    }
    sync_pi_native_default(&provider).map_err(AppError::Config)
}

fn default_sync_result(provider: &Provider) -> SwitchResult {
    let mut result = SwitchResult::default();
    if sync_pi_native_default(provider).is_err() {
        result
            .warnings
            .push(PI_DEFAULT_MODEL_SYNC_FAILED_WARNING.to_string());
    }
    result
}

/// Sync Pi's `settings.json` default to the provider's first model when the
/// user turned on `meta.piDefaultModelSync`.
///
/// Never fails the caller's switch: a missing first model is skipped and a write
/// error is logged. The `Err` payload only tells the caller whether to surface a
/// warning.
fn sync_pi_native_default(provider: &Provider) -> Result<(), String> {
    if !provider
        .meta
        .as_ref()
        .is_some_and(ProviderMeta::pi_default_model_sync_enabled)
    {
        return Ok(());
    }
    let Some(model_id) = first_model_id(&provider.settings_config) else {
        log::warn!(
            "Skip Pi default model sync for '{}': the provider has no model with a non-empty id",
            provider.id
        );
        return Ok(());
    };
    match crate::pi_config::set_pi_native_default(&provider.id, model_id) {
        Ok(()) => Ok(()),
        Err(error) => {
            let message = error.to_string();
            log::warn!(
                "Failed to sync Pi default model for '{}': {message}",
                provider.id
            );
            Err(message)
        }
    }
}

fn first_model_id(config: &Value) -> Option<&str> {
    config
        .get("models")?
        .as_array()?
        .first()?
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
}

fn sync_native_locked(
    state: &AppState,
    native: &IndexMap<String, Value>,
) -> Result<usize, AppError> {
    let saved = state.db.get_all_providers(&AppType::Pi)?;
    let mut changed = 0;

    for (id, config) in native {
        let mut provider = saved.get(id).cloned().unwrap_or_else(|| {
            let name = native_provider_name(config).unwrap_or(id).to_string();
            let mut imported = Provider::with_id(id.clone(), name, config.clone(), None);
            imported.category = Some("custom".to_string());
            imported.icon = Some("pi".to_string());
            imported
        });
        let is_new = !saved.contains_key(id);
        let previous_name = provider.name.clone();
        let previous_config = provider.settings_config.clone();
        merge_native_config(&mut provider, config.clone());
        if !is_new && provider.name == previous_name && provider.settings_config == previous_config
        {
            continue;
        }

        state.db.save_provider(&AppType::Pi, &provider)?;
        changed += 1;
    }

    Ok(changed)
}

fn merge_native_config(provider: &mut Provider, config: Value) {
    if let Some(name) = native_provider_name(&config) {
        provider.name = name.to_string();
    }
    provider.settings_config = config;
}

fn native_provider_name(config: &Value) -> Option<&str> {
    config
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
}

fn align_native_display_name(provider: &mut Provider) {
    let Some(config) = provider.settings_config.as_object_mut() else {
        return;
    };
    if config.contains_key("name") {
        config.insert("name".to_string(), Value::String(provider.name.clone()));
    }
}

fn strip_unsupported_pi_metadata(provider: &mut Provider) {
    provider.in_failover_queue = false;
    let Some(meta) = provider.meta.take() else {
        return;
    };
    provider.meta = Some(ProviderMeta {
        usage_script: meta.usage_script,
        is_partner: meta.is_partner,
        partner_promotion_key: meta.partner_promotion_key,
        proxy_url: meta.proxy_url,
        pi_default_model_sync: meta.pi_default_model_sync,
        ..ProviderMeta::default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::pi_config::test_support::TestAgentDir;
    use crate::provider::ProviderMeta;
    use serde_json::json;
    use serial_test::serial;
    use std::fs;
    use std::sync::Arc;

    fn state() -> AppState {
        AppState::new(Arc::new(
            Database::memory().expect("create in-memory database"),
        ))
    }

    fn input(model_id: &str) -> Provider {
        Provider {
            id: "cc-switch-test".to_string(),
            name: "Test provider".to_string(),
            settings_config: json!({
                "name": "Test provider",
                "baseUrl": "https://api.example.com/v1",
                "apiKey": "secret",
                "api": "openai-completions",
                "models": [{ "id": model_id }]
            }),
            website_url: None,
            category: Some("custom".to_string()),
            created_at: Some(1),
            sort_index: None,
            notes: None,
            meta: Some(ProviderMeta {
                common_config_enabled: Some(true),
                endpoint_auto_select: Some(true),
                live_config_managed: Some(false),
                api_format: Some("openai_chat".to_string()),
                custom_user_agent: Some("legacy-route-agent".to_string()),
                is_partner: Some(true),
                ..ProviderMeta::default()
            }),
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        }
    }

    fn usage_script(code: &str) -> UsageScript {
        UsageScript {
            enabled: true,
            language: "javascript".to_string(),
            code: code.to_string(),
            timeout: Some(5),
            api_key: None,
            base_url: None,
            access_token: None,
            user_id: None,
            template_type: None,
            auto_query_interval: Some(10),
            coding_plan_provider: None,
            access_key_id: None,
            secret_access_key: None,
            team_organization_id: None,
            team_project_id: None,
        }
    }

    #[test]
    #[serial]
    fn membership_is_derived_only_from_models_json() {
        let _agent = TestAgentDir::new();
        let state = state();

        ProviderService::add(&state, AppType::Pi, input("model-a"), false)
            .expect("save disabled provider");
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());

        let saved = state
            .db
            .get_provider_by_id("cc-switch-test", &AppType::Pi)
            .unwrap()
            .unwrap();
        let meta = saved.meta.unwrap_or_default();
        assert_eq!(meta.common_config_enabled, None);
        assert_eq!(meta.live_config_managed, None);
        assert_eq!(meta.endpoint_auto_select, None);
        assert_eq!(meta.api_format, None);
        assert_eq!(meta.custom_user_agent, None);
        assert_eq!(meta.is_partner, Some(true));

        ProviderService::switch(&state, AppType::Pi, "cc-switch-test").expect("enable provider");
        assert!(crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());

        ProviderService::remove_from_live_config(&state, AppType::Pi, "cc-switch-test")
            .expect("remove provider");
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());
        assert!(state
            .db
            .get_provider_by_id("cc-switch-test", &AppType::Pi)
            .unwrap()
            .is_some());
    }

    #[test]
    #[serial]
    fn provider_proxy_survives_add_update_and_usage_metadata_save() {
        let _agent = TestAgentDir::new();
        let state = state();
        let proxy = "socks5://user:pass@127.0.0.1:1080";
        let saved_proxy = |state: &AppState| {
            state
                .db
                .get_provider_by_id("cc-switch-test", &AppType::Pi)
                .unwrap()
                .unwrap()
                .meta
                .and_then(|meta| meta.proxy_url)
        };

        let mut provider = input("model-a");
        provider
            .meta
            .get_or_insert_with(ProviderMeta::default)
            .proxy_url = Some(proxy.into());
        ProviderService::add(&state, AppType::Pi, provider.clone(), true).expect("add provider");
        assert_eq!(saved_proxy(&state).as_deref(), Some(proxy));

        provider.settings_config["models"][0]["id"] = json!("model-b");
        ProviderService::update(&state, AppType::Pi, None, provider).expect("update provider");
        assert_eq!(saved_proxy(&state).as_deref(), Some(proxy));

        ProviderService::update_pi_usage_script(
            &state,
            AppType::Pi,
            "cc-switch-test",
            usage_script("return {}"),
        )
        .expect("save usage metadata");
        assert_eq!(saved_proxy(&state).as_deref(), Some(proxy));
    }

    #[test]
    #[serial]
    fn default_selection_does_not_block_membership_changes() {
        let _agent = TestAgentDir::new();
        let state = state();
        let original = input("model-a");
        ProviderService::add(&state, AppType::Pi, original.clone(), true).expect("add provider");
        let settings_path = crate::pi_config::get_pi_settings_path().unwrap();
        fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        fs::write(
            &settings_path,
            r#"{"defaultProvider":"cc-switch-test","defaultModel":"model-a"}"#,
        )
        .unwrap();

        update(&state, Some("cc-switch-test"), input("model-b"))
            .expect("global default must not block model edits");
        ProviderService::remove_from_live_config(&state, AppType::Pi, "cc-switch-test")
            .expect("global default must not block removal");
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());

        ProviderService::switch(&state, AppType::Pi, "cc-switch-test").expect("re-enable provider");
        ProviderService::delete(&state, AppType::Pi, "cc-switch-test")
            .expect("global default must not block deletion");
        assert!(state
            .db
            .get_provider_by_id("cc-switch-test", &AppType::Pi)
            .unwrap()
            .is_none());
        assert_eq!(
            fs::read_to_string(settings_path).unwrap(),
            r#"{"defaultProvider":"cc-switch-test","defaultModel":"model-a"}"#
        );
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());
    }

    #[test]
    #[serial]
    fn provider_membership_never_changes_pi_auth_or_defaults() {
        let _agent = TestAgentDir::new();
        let state = state();
        let agent_dir = crate::pi_config::get_pi_agent_dir().expect("agent directory");
        fs::create_dir_all(&agent_dir).expect("create agent directory");
        let auth_path = agent_dir.join("auth.json");
        let settings_path = agent_dir.join("settings.json");
        let auth_contents = br#"{
            "anthropic": {"type":"oauth","refresh":"native-secret"},
            "openai": {"type":"api_key","key":"native-api-key"}
        }"#;
        let settings_contents =
            br#"{"defaultProvider":"anthropic","defaultModel":"claude-opus-4-6"}"#;
        fs::write(&auth_path, auth_contents).expect("write auth");
        fs::write(&settings_path, settings_contents).expect("write settings");
        let models_path = agent_dir.join("models.json");
        fs::write(
            &models_path,
            r#"{"providers":{"anthropic":{"futureField":{"keep":true}}}}"#,
        )
        .expect("write explicit provider");

        ProviderService::list(&state, AppType::Pi).expect("import explicit provider");
        ProviderService::remove_from_live_config(&state, AppType::Pi, "anthropic")
            .expect("remove explicit provider");
        ProviderService::switch(&state, AppType::Pi, "anthropic")
            .expect("enable explicit provider");
        let mut edited = state
            .db
            .get_provider_by_id("anthropic", &AppType::Pi)
            .expect("read provider")
            .expect("provider");
        edited.settings_config["anotherField"] = json!(true);
        update(&state, Some("anthropic"), edited).expect("edit explicit provider");

        assert_eq!(fs::read(auth_path).expect("read auth"), auth_contents);
        assert_eq!(
            fs::read(settings_path).expect("read settings"),
            settings_contents
        );
    }

    #[test]
    #[serial]
    fn failed_duplicate_create_rolls_back_native_insertion() {
        let _agent = TestAgentDir::new();
        let state = state();
        ProviderService::add(&state, AppType::Pi, input("model-a"), false)
            .expect("save DB-only provider");

        assert!(ProviderService::add(&state, AppType::Pi, input("model-a"), true).is_err());
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());
    }

    #[test]
    #[serial]
    fn native_edits_sync_to_the_saved_provider_and_survive_removal() {
        let _agent = TestAgentDir::new();
        let state = state();
        ProviderService::add(&state, AppType::Pi, input("model-a"), true).expect("add provider");
        let saved = state
            .db
            .get_provider_by_id("cc-switch-test", &AppType::Pi)
            .unwrap()
            .unwrap();
        let mut external = saved.settings_config.clone();
        external["name"] = json!("External edit");
        external["models"][0]["contextWindow"] = json!(1_000_000.0);
        crate::pi_config::replace_pi_provider("cc-switch-test", &saved.settings_config, &external)
            .expect("edit native provider");

        let listed = ProviderService::list(&state, AppType::Pi).expect("sync native providers");
        assert_eq!(listed["cc-switch-test"].name, "External edit");
        assert_eq!(listed["cc-switch-test"].settings_config, external);

        ProviderService::remove_from_live_config(&state, AppType::Pi, "cc-switch-test")
            .expect("remove externally edited provider");
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());
        let preserved = state
            .db
            .get_provider_by_id("cc-switch-test", &AppType::Pi)
            .unwrap()
            .unwrap();
        assert_eq!(preserved.name, "External edit");
        assert_eq!(preserved.settings_config, external);
    }

    #[test]
    #[serial]
    fn refreshed_native_config_can_be_edited_without_snapshot_state() {
        let _agent = TestAgentDir::new();
        let state = state();
        let baseline = input("model-a");
        ProviderService::add(&state, AppType::Pi, baseline.clone(), true).expect("add provider");

        let mut external = baseline.settings_config.clone();
        external["apiKey"] = json!("rotated-outside");
        external["futureField"] = json!({ "preserve": true });
        crate::pi_config::replace_pi_provider(
            "cc-switch-test",
            &baseline.settings_config,
            &external,
        )
        .expect("edit native provider");

        let listed = ProviderService::list(&state, AppType::Pi).expect("refresh native provider");
        let mut local = listed["cc-switch-test"].clone();
        local.name = "Local edit".to_string();
        local.settings_config["name"] = json!("Local edit");
        update(&state, Some("cc-switch-test"), local).expect("edit the refreshed native provider");
        assert_eq!(
            crate::pi_config::read_pi_native_provider("cc-switch-test")
                .expect("read native provider")
                .expect("native provider")["futureField"],
            json!({ "preserve": true })
        );
    }

    #[test]
    #[serial]
    fn enabled_provider_edit_needs_no_special_snapshot_parameter() {
        let _agent = TestAgentDir::new();
        let state = state();
        ProviderService::add(&state, AppType::Pi, input("model-a"), true).expect("add provider");

        let mut edited = input("model-b");
        edited.settings_config["unknownField"] = json!({ "keep": true });
        ProviderService::update(&state, AppType::Pi, Some("cc-switch-test"), edited.clone())
            .expect("edit enabled provider");

        assert_eq!(
            crate::pi_config::read_pi_native_provider("cc-switch-test")
                .expect("read native provider")
                .expect("native provider"),
            edited.settings_config
        );
    }

    #[test]
    #[serial]
    fn native_sync_imports_every_explicit_provider_node() {
        let _agent = TestAgentDir::new();
        let state = state();
        let mut stale_oauth = input("stale-model");
        stale_oauth.id = "native-oauth".to_string();
        ProviderService::add(&state, AppType::Pi, stale_oauth, false).expect("save stale provider");
        let path = crate::pi_config::get_pi_models_path().unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            r#"{
                "providers": {
                    "native-custom": {
                        "name": "Native custom",
                        "baseUrl": "https://api.example.com/v1",
                        "apiKey": "secret",
                        "api": "openai-completions",
                        "models": [{ "id": "model-a" }]
                    },
                    "anthropic": {
                        "name": "Built in",
                        "baseUrl": "https://api.anthropic.com",
                        "api": "anthropic-messages",
                        "models": [{ "id": "claude" }]
                    },
                    "openai": {},
                    "deepseek": {
                        "futureField": { "preserve": true }
                    },
                    "native-oauth": {
                        "name": "OAuth",
                        "oauth": "example",
                        "baseUrl": "https://api.example.com/v1",
                        "api": "openai-completions",
                        "models": [{ "id": "model-b" }]
                    }
                }
            }"#,
        )
        .unwrap();

        let providers = ProviderService::list(&state, AppType::Pi).expect("sync providers");
        assert_eq!(providers.len(), 5);
        let imported = &providers["native-custom"];
        assert_eq!(imported.name, "Native custom");
        assert_eq!(imported.category.as_deref(), Some("custom"));
        assert_eq!(imported.icon.as_deref(), Some("pi"));
        assert_eq!(providers["anthropic"].name, "Built in");
        assert_eq!(providers["openai"].settings_config, json!({}));
        assert_eq!(
            providers["deepseek"].settings_config["futureField"],
            json!({ "preserve": true })
        );
        assert_eq!(
            providers["native-oauth"].settings_config["oauth"],
            json!("example")
        );
    }

    #[test]
    #[serial]
    fn removal_preserves_and_can_restore_a_minimal_native_node() {
        let _agent = TestAgentDir::new();
        let state = state();
        ProviderService::add(&state, AppType::Pi, input("model-a"), true).expect("add provider");
        let minimal = json!({
            "name": "Extension-owned provider",
            "extension": { "type": "custom" }
        });
        let path = crate::pi_config::get_pi_models_path().expect("models path");
        fs::write(
            &path,
            serde_json::to_vec(&json!({
                "providers": {
                    "cc-switch-test": minimal.clone()
                }
            }))
            .expect("serialize models"),
        )
        .expect("replace native provider");

        ProviderService::remove_from_live_config(&state, AppType::Pi, "cc-switch-test")
            .expect("remove exact native node");
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());
        assert_eq!(
            state
                .db
                .get_provider_by_id("cc-switch-test", &AppType::Pi)
                .expect("read saved provider")
                .expect("saved provider")
                .settings_config,
            minimal
        );

        ProviderService::switch(&state, AppType::Pi, "cc-switch-test")
            .expect("restore the complete native node");
        assert_eq!(
            crate::pi_config::read_pi_native_provider("cc-switch-test")
                .expect("read restored provider"),
            Some(minimal)
        );
    }

    #[test]
    #[serial]
    fn usage_metadata_update_does_not_rewrite_native_provider_settings() {
        let _agent = TestAgentDir::new();
        let state = state();
        let baseline = input("model-a");
        ProviderService::add(&state, AppType::Pi, baseline.clone(), true).expect("add provider");

        let mut external = baseline.settings_config.clone();
        external["apiKey"] = json!("rotated-outside");
        external["futureField"] = json!({ "preserve": true });
        crate::pi_config::replace_pi_provider(
            "cc-switch-test",
            &baseline.settings_config,
            &external,
        )
        .expect("edit native provider");

        ProviderService::update_pi_usage_script(
            &state,
            AppType::Pi,
            "cc-switch-test",
            usage_script("return {}"),
        )
        .expect("save usage metadata");
        assert_eq!(
            crate::pi_config::read_pi_native_provider("cc-switch-test")
                .expect("read native provider")
                .expect("native provider"),
            external
        );

        let providers = ProviderService::list(&state, AppType::Pi).expect("sync provider");
        let saved = &providers["cc-switch-test"];
        assert_eq!(saved.settings_config, external);
        assert_eq!(
            saved
                .meta
                .as_ref()
                .and_then(|meta| meta.usage_script.as_ref())
                .map(|script| script.code.as_str()),
            Some("return {}")
        );
    }

    #[test]
    #[serial]
    fn copied_provider_keeps_its_display_name_after_enable_and_sync() {
        let _agent = TestAgentDir::new();
        let state = state();
        let mut copy = input("model-a");
        copy.id = "cc-switch-test-copy".to_string();
        copy.name = "Test provider copy".to_string();

        ProviderService::add(&state, AppType::Pi, copy, false).expect("save copied provider");
        ProviderService::switch(&state, AppType::Pi, "cc-switch-test-copy")
            .expect("enable copied provider");
        let providers = ProviderService::list(&state, AppType::Pi).expect("sync providers");

        assert_eq!(providers["cc-switch-test-copy"].name, "Test provider copy");
        assert_eq!(
            providers["cc-switch-test-copy"].settings_config["name"],
            json!("Test provider copy")
        );
    }

    #[test]
    #[serial]
    fn database_only_create_does_not_overwrite_an_unsynced_native_key() {
        let _agent = TestAgentDir::new();
        let state = state();
        let path = crate::pi_config::get_pi_models_path().expect("models path");
        fs::create_dir_all(path.parent().expect("models directory"))
            .expect("create models directory");
        fs::write(
            &path,
            r#"{
                "providers": {
                    "cc-switch-test-copy": {
                        "name": "Native OAuth",
                        "oauth": "example",
                        "baseUrl": "https://api.example.com/v1",
                        "api": "openai-completions",
                        "models": [{ "id": "model-a" }]
                    }
                }
            }"#,
        )
        .expect("write native provider");

        let mut copy = input("model-a");
        copy.id = "cc-switch-test-copy".to_string();
        let error = ProviderService::add(&state, AppType::Pi, copy, false)
            .expect_err("an unsynced native provider key must stay reserved");

        assert!(error.to_string().contains("already exists in models.json"));
        assert!(state
            .db
            .get_provider_by_id("cc-switch-test-copy", &AppType::Pi)
            .expect("read saved provider")
            .is_none());
        assert!(crate::pi_config::pi_provider_exists("cc-switch-test-copy")
            .expect("read native provider"));

        let providers = ProviderService::list(&state, AppType::Pi).expect("sync native provider");
        assert_eq!(providers["cc-switch-test-copy"].name, "Native OAuth");
    }

    #[test]
    #[serial]
    fn malformed_native_file_keeps_the_saved_catalog_visible() {
        let _agent = TestAgentDir::new();
        let state = state();
        ProviderService::add(&state, AppType::Pi, input("model-a"), false).expect("save provider");
        let path = crate::pi_config::get_pi_models_path().expect("models path");
        fs::create_dir_all(path.parent().expect("models directory"))
            .expect("create models directory");
        fs::write(path, "{not-json").expect("write malformed models");

        let providers = ProviderService::list(&state, AppType::Pi).expect("read saved catalog");
        assert!(providers.contains_key("cc-switch-test"));
    }

    #[test]
    #[serial]
    fn numeric_json_representation_does_not_block_removal() {
        let _agent = TestAgentDir::new();
        let state = state();
        let mut saved = input("model-a");
        saved.settings_config["models"][0]["contextWindow"] = json!(1_000_000);
        ProviderService::add(&state, AppType::Pi, saved, false).expect("save provider");

        let path = crate::pi_config::get_pi_models_path().unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            r#"{
                "providers": {
                    "cc-switch-test": {
                        "name": "Test provider",
                        "baseUrl": "https://api.example.com/v1",
                        "apiKey": "secret",
                        "api": "openai-completions",
                        "models": [{ "id": "model-a", "contextWindow": 1000000.0 }]
                    }
                }
            }"#,
        )
        .unwrap();

        ProviderService::remove_from_live_config(&state, AppType::Pi, "cc-switch-test")
            .expect("remove provider with equivalent numeric representation");
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());
        assert_eq!(
            state
                .db
                .get_provider_by_id("cc-switch-test", &AppType::Pi)
                .unwrap()
                .unwrap()
                .settings_config["models"][0]["contextWindow"]
                .as_f64(),
            Some(1_000_000.0)
        );
    }

    #[test]
    #[serial]
    fn unreadable_selection_does_not_block_membership_changes() {
        let _agent = TestAgentDir::new();
        let state = state();
        let settings_path = crate::pi_config::get_pi_settings_path().unwrap();
        fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        fs::write(&settings_path, "{not-json").unwrap();

        ProviderService::add(&state, AppType::Pi, input("model-a"), true)
            .expect("selection is unrelated to adding a provider");
        assert!(state
            .db
            .get_provider_by_id("cc-switch-test", &AppType::Pi)
            .unwrap()
            .is_some());
        assert!(crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());

        let original = input("model-a");
        update(&state, Some("cc-switch-test"), original.clone())
            .expect("an edit that keeps every model does not need the default selection");

        ProviderService::remove_from_live_config(&state, AppType::Pi, "cc-switch-test")
            .expect("global selection is advisory for removal");
        ProviderService::switch(&state, AppType::Pi, "cc-switch-test").expect("re-enable provider");
        ProviderService::delete(&state, AppType::Pi, "cc-switch-test")
            .expect("global selection is advisory for deletion");
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());
    }

    fn synced_input(model_ids: &[&str], pi_default_model_sync: Option<bool>) -> Provider {
        let mut provider = input("");
        provider.settings_config["models"] = json!(model_ids
            .iter()
            .map(|id| json!({ "id": id }))
            .collect::<Vec<_>>());
        provider.meta = Some(ProviderMeta {
            pi_default_model_sync,
            is_partner: Some(true),
            ..ProviderMeta::default()
        });
        provider
    }

    fn pi_defaults() -> Option<(Option<String>, Option<String>)> {
        if !crate::pi_config::get_pi_settings_path().unwrap().exists() {
            return None;
        }
        let defaults = crate::pi_config::read_pi_native_defaults().unwrap();
        Some((defaults.default_provider, defaults.default_model))
    }

    #[test]
    #[serial]
    fn default_model_sync_follows_the_first_model_of_live_saves_when_enabled() {
        let _agent = TestAgentDir::new();
        let state = state();

        ProviderService::add(
            &state,
            AppType::Pi,
            synced_input(&["model-a", "model-b"], Some(true)),
            true,
        )
        .expect("add provider");
        let saved = state
            .db
            .get_provider_by_id("cc-switch-test", &AppType::Pi)
            .unwrap()
            .unwrap();
        assert_eq!(
            saved.meta.and_then(|meta| meta.pi_default_model_sync),
            Some(true),
            "the whitelist must keep the switch"
        );
        // The save itself never writes the default; the form's follow-up request does.
        assert_eq!(pi_defaults(), None);
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("the form's sync after the save");
        assert_eq!(
            pi_defaults(),
            Some((
                Some("cc-switch-test".to_string()),
                Some("model-a".to_string())
            ))
        );

        // Reordering makes the new first model the default at the next sync.
        ProviderService::update(
            &state,
            AppType::Pi,
            Some("cc-switch-test"),
            synced_input(&["model-b", "model-a"], Some(true)),
        )
        .expect("reorder models");
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("the form's sync after the reorder");
        assert_eq!(
            pi_defaults(),
            Some((
                Some("cc-switch-test".to_string()),
                Some("model-b".to_string())
            ))
        );
    }

    #[test]
    #[serial]
    fn default_model_sync_never_touches_settings_when_the_switch_is_off() {
        let _agent = TestAgentDir::new();
        let state = state();
        let settings_path = crate::pi_config::get_pi_settings_path().unwrap();
        fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        fs::write(
            &settings_path,
            r#"{"defaultProvider":"anthropic","defaultModel":"claude-opus-4-6"}"#,
        )
        .unwrap();

        for switch in [None, Some(false)] {
            ProviderService::add(
                &state,
                AppType::Pi,
                synced_input(&["model-a"], switch),
                true,
            )
            .expect("add provider without sync");
            ProviderService::update(
                &state,
                AppType::Pi,
                Some("cc-switch-test"),
                synced_input(&["model-b"], switch),
            )
            .expect("edit provider without sync");
            ProviderService::sync_pi_native_default(&state, "cc-switch-test")
                .expect("an explicit sync request is a no-op while the switch is off");
            let result = ProviderService::switch(&state, AppType::Pi, "cc-switch-test")
                .expect("enable provider without sync");
            assert!(result.warnings.is_empty());
            ProviderService::remove_from_live_config(&state, AppType::Pi, "cc-switch-test")
                .expect("remove provider");
            ProviderService::delete(&state, AppType::Pi, "cc-switch-test")
                .expect("delete provider");
        }
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect_err("the provider no longer exists");

        assert_eq!(
            fs::read_to_string(&settings_path).unwrap(),
            r#"{"defaultProvider":"anthropic","defaultModel":"claude-opus-4-6"}"#
        );
    }

    #[test]
    #[serial]
    fn copying_a_provider_card_does_not_rewrite_the_pi_default() {
        let _agent = TestAgentDir::new();
        let state = state();
        let settings_path = crate::pi_config::get_pi_settings_path().unwrap();
        fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        // Deliberately not pretty-printed: any rewrite would change the bytes.
        let original =
            r#"{"defaultProvider":"cc-switch-test","defaultModel":"model-a","theme":"dark"}"#;
        fs::write(&settings_path, original).unwrap();

        // Mirrors App.tsx: the copy deep-clones the meta (switch included) and
        // is saved database-only, without ever opening the form.
        let mut copy = synced_input(&["model-copy"], Some(true));
        copy.id = "cc-switch-test-copy".to_string();
        copy.name = "Test provider copy".to_string();
        ProviderService::add(&state, AppType::Pi, copy, false).expect("save the copied provider");
        assert_eq!(
            state
                .db
                .get_provider_by_id("cc-switch-test-copy", &AppType::Pi)
                .unwrap()
                .unwrap()
                .meta
                .and_then(|meta| meta.pi_default_model_sync),
            Some(true),
            "the copy keeps the inherited switch"
        );
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test-copy").unwrap());
        assert_eq!(fs::read_to_string(&settings_path).unwrap(), original);
    }

    #[test]
    #[serial]
    fn default_model_sync_skips_disabled_providers_until_enabled() {
        let _agent = TestAgentDir::new();
        let state = state();

        ProviderService::add(
            &state,
            AppType::Pi,
            synced_input(&["model-a"], Some(true)),
            false,
        )
        .expect("save a database-only provider");
        assert_eq!(pi_defaults(), None);

        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("sync request for a disabled provider is a no-op");
        assert_eq!(pi_defaults(), None);

        ProviderService::update(
            &state,
            AppType::Pi,
            Some("cc-switch-test"),
            synced_input(&["model-b"], Some(true)),
        )
        .expect("edit the disabled provider");
        assert!(!crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());
        assert_eq!(
            pi_defaults(),
            None,
            "disabled providers must not write a dangling default before being enabled"
        );

        let mut renamed = synced_input(&["model-b"], Some(true));
        renamed.id = "cc-switch-renamed".to_string();
        ProviderService::update(&state, AppType::Pi, Some("cc-switch-test"), renamed)
            .expect("rename the disabled provider");
        ProviderService::sync_pi_native_default(&state, "cc-switch-renamed")
            .expect("sync request after renaming a disabled provider is a no-op");
        assert_eq!(pi_defaults(), None);

        let result = ProviderService::switch(&state, AppType::Pi, "cc-switch-renamed")
            .expect("enable provider");
        assert!(result.warnings.is_empty());
        assert_eq!(
            pi_defaults(),
            Some((
                Some("cc-switch-renamed".to_string()),
                Some("model-b".to_string())
            )),
            "enabling syncs the latest first model"
        );
    }

    #[test]
    #[serial]
    fn default_model_sync_skips_providers_without_a_first_model_id() {
        let _agent = TestAgentDir::new();
        let state = state();

        ProviderService::add(&state, AppType::Pi, synced_input(&[], Some(true)), true)
            .expect("add provider without models");
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("a provider without models is skipped");
        ProviderService::update(
            &state,
            AppType::Pi,
            Some("cc-switch-test"),
            synced_input(&["", "model-b"], Some(true)),
        )
        .expect("edit provider whose first model id is empty");
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("an empty first model id is skipped");
        ProviderService::update(
            &state,
            AppType::Pi,
            Some("cc-switch-test"),
            synced_input(&["   ", "model-b"], Some(true)),
        )
        .expect("edit provider whose first model id is blank");
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("a blank first model id is skipped");
        let result = ProviderService::switch(&state, AppType::Pi, "cc-switch-test")
            .expect("enable provider");
        assert!(result.warnings.is_empty(), "skipping is not a failure");
        assert_eq!(pi_defaults(), None);

        ProviderService::update(
            &state,
            AppType::Pi,
            Some("cc-switch-test"),
            synced_input(&["model-c", ""], Some(true)),
        )
        .expect("edit provider with a valid first model");
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("sync the valid first model");
        assert_eq!(
            pi_defaults(),
            Some((
                Some("cc-switch-test".to_string()),
                Some("model-c".to_string())
            ))
        );
    }

    /// The Rust save phase (add/update) never writes `settings.json`, so a default
    /// the user changed in Pi stands through a later save, asserted byte-for-byte
    /// below. The form's one explicit sync request after each save does re-apply
    /// the form's first model; that is the opt-in switch's documented behaviour,
    /// not a save-time rewrite.
    #[test]
    #[serial]
    fn default_model_sync_never_rewrites_a_default_changed_in_pi_after_the_save() {
        let _agent = TestAgentDir::new();
        let state = state();
        ProviderService::add(
            &state,
            AppType::Pi,
            synced_input(&["model-a"], Some(true)),
            true,
        )
        .expect("add provider");
        assert_eq!(pi_defaults(), None, "saving alone never writes the default");
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("the form's sync after the save");
        assert_eq!(
            pi_defaults(),
            Some((
                Some("cc-switch-test".to_string()),
                Some("model-a".to_string())
            ))
        );

        // The user picks another model in Pi. Deliberately not pretty-printed:
        // any rewrite would change the bytes.
        let settings_path = crate::pi_config::get_pi_settings_path().unwrap();
        let edited = r#"{"defaultProvider":"cc-switch-test","defaultModel":"model-b"}"#;
        fs::write(&settings_path, edited).unwrap();

        ProviderService::update(
            &state,
            AppType::Pi,
            Some("cc-switch-test"),
            synced_input(&["model-a"], Some(true)),
        )
        .expect("save the provider again");
        assert_eq!(
            fs::read_to_string(&settings_path).unwrap(),
            edited,
            "a save must not rewrite the default"
        );

        // Saving with the switch on is followed by the form's sync request, which
        // is the one write per save and therefore writes the form's first model.
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("the form's sync after the second save");
        assert_eq!(
            pi_defaults(),
            Some((
                Some("cc-switch-test".to_string()),
                Some("model-a".to_string())
            ))
        );
    }

    #[test]
    #[serial]
    fn default_model_sync_failure_does_not_fail_the_save_or_switch() {
        let _agent = TestAgentDir::new();
        let state = state();
        let settings_path = crate::pi_config::get_pi_settings_path().unwrap();
        fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        let unreadable = "{not-json";
        fs::write(&settings_path, unreadable).unwrap();

        ProviderService::add(
            &state,
            AppType::Pi,
            synced_input(&["model-a"], Some(true)),
            true,
        )
        .expect("adding must succeed although the default cannot be synced");
        ProviderService::update(
            &state,
            AppType::Pi,
            Some("cc-switch-test"),
            synced_input(&["model-b"], Some(true)),
        )
        .expect("editing must succeed although the default cannot be synced");
        let saved = state
            .db
            .get_provider_by_id("cc-switch-test", &AppType::Pi)
            .unwrap()
            .unwrap();
        assert_eq!(saved.settings_config["models"][0]["id"], json!("model-b"));
        assert_eq!(
            crate::pi_config::read_pi_native_provider("cc-switch-test")
                .unwrap()
                .unwrap()["models"][0]["id"],
            json!("model-b"),
            "the live provider is saved although the default cannot be synced"
        );
        // The form's follow-up request is the one that reports the failed write,
        // as a warning; the save before it already succeeded.
        assert!(
            ProviderService::sync_pi_native_default(&state, "cc-switch-test").is_err(),
            "the sync request must report the failed write"
        );

        ProviderService::remove_from_live_config(&state, AppType::Pi, "cc-switch-test")
            .expect("remove provider");
        let result = ProviderService::switch(&state, AppType::Pi, "cc-switch-test")
            .expect("enabling must succeed although the default cannot be synced");
        assert_eq!(
            result.warnings,
            vec![PI_DEFAULT_MODEL_SYNC_FAILED_WARNING.to_string()]
        );
        assert!(crate::pi_config::pi_provider_exists("cc-switch-test").unwrap());
        assert_eq!(fs::read_to_string(&settings_path).unwrap(), unreadable);
    }

    /// The form's sync request only writes for a provider whose persisted switch
    /// is on and that is live in `models.json`; every other provider leaves
    /// `settings.json` byte-for-byte as it was.
    #[test]
    #[serial]
    fn sync_native_default_only_writes_for_a_live_provider_with_the_switch_on() {
        let _agent = TestAgentDir::new();
        let state = state();
        let settings_path = crate::pi_config::get_pi_settings_path().unwrap();
        fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        // Deliberately not pretty-printed: any rewrite would change the bytes.
        let original = r#"{"defaultProvider":"other","defaultModel":"other-model"}"#;
        fs::write(&settings_path, original).unwrap();

        // Live, but the switch is off.
        ProviderService::add(
            &state,
            AppType::Pi,
            synced_input(&["model-a"], Some(false)),
            true,
        )
        .expect("add a live provider with the switch off");
        ProviderService::sync_pi_native_default(&state, "cc-switch-test")
            .expect("a provider with the switch off is skipped");
        assert_eq!(fs::read_to_string(&settings_path).unwrap(), original);

        // Switch on, but not live (saved without being added to models.json).
        let mut disabled = synced_input(&["model-b"], Some(true));
        disabled.id = "cc-switch-disabled".to_string();
        disabled.name = "Disabled provider".to_string();
        ProviderService::add(&state, AppType::Pi, disabled, false)
            .expect("save a database-only provider");
        ProviderService::sync_pi_native_default(&state, "cc-switch-disabled")
            .expect("a provider that is not live is skipped");
        assert_eq!(fs::read_to_string(&settings_path).unwrap(), original);

        // An unknown provider is a caller mistake, reported instead of skipped.
        assert!(ProviderService::sync_pi_native_default(&state, "cc-switch-unknown").is_err());
    }
}
