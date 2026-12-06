use super::{ProviderService, SwitchResult};
use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider::{Provider, ProviderMeta};
use crate::store::AppState;
use indexmap::IndexMap;
use serde_json::Value;

const OMO_NATIVE_APP: &str = "omo-native";

pub(super) fn list(state: &AppState) -> Result<IndexMap<String, Provider>, AppError> {
    let _guard = futures::executor::block_on(
        state
            .proxy_service
            .lock_switch_for_app(OMO_NATIVE_APP),
    );
    match crate::omo_native_config::read_omo_native_providers() {
        Ok(native) => {
            if let Err(error) = sync_native_locked(state, &native) {
                log::warn!("Failed to sync OmO Native providers from native config: {error}");
            }
        }
        Err(error) => {
            log::warn!("Failed to read OmO Native providers; showing saved catalog: {error}");
        }
    }
    Ok(state.db.get_provider_rows(&AppType::OmoNative)?.readable)
}

pub(super) fn import_from_live(state: &AppState) -> Result<usize, AppError> {
    let _guard = futures::executor::block_on(
        state
            .proxy_service
            .lock_switch_for_app(OMO_NATIVE_APP),
    );
    let native = crate::omo_native_config::read_omo_native_providers()?;
    sync_native_locked(state, &native)
}

pub(super) fn add(
    state: &AppState,
    mut provider: Provider,
    add_to_live: bool,
) -> Result<bool, AppError> {
    let app_type = AppType::OmoNative;
    let _guard = futures::executor::block_on(
        state
            .proxy_service
            .lock_switch_for_app(app_type.as_str()),
    );
    prepare(&mut provider)?;
    if state
        .db
        .get_provider_by_id(&provider.id, &app_type)?
        .is_some()
    {
        return Err(AppError::InvalidInput(format!(
            "OmO Native provider '{}' already exists",
            provider.id
        )));
    }
    if !add_to_live && crate::omo_native_config::omo_native_provider_exists(&provider.id)? {
        return Err(AppError::InvalidInput(format!(
            "OmO Native provider key '{}' already exists in models.json",
            provider.id
        )));
    }

    let native_inserted = if add_to_live {
        crate::omo_native_config::insert_omo_native_provider(
            &provider.id,
            &provider.settings_config,
        )?
    } else {
        false
    };
    if let Err(error) = state.db.save_provider(&app_type, &provider) {
        if native_inserted {
            if let Err(rollback) = crate::omo_native_config::remove_omo_native_provider_if_matches(
                &provider.id,
                &provider.settings_config,
            ) {
                return Err(AppError::Config(format!(
                    "failed to save OmO Native provider: {error}; native rollback failed: {rollback}"
                )));
            }
        }
        return Err(error);
    }
    Ok(true)
}

pub(super) fn update(
    state: &AppState,
    original_id: Option<&str>,
    mut provider: Provider,
) -> Result<bool, AppError> {
    let app_type = AppType::OmoNative;
    let _guard = futures::executor::block_on(
        state
            .proxy_service
            .lock_switch_for_app(app_type.as_str()),
    );
    let original_id = original_id.unwrap_or(&provider.id).to_string();
    if original_id != provider.id {
        return Err(AppError::InvalidInput(
            "OmO Native provider keys cannot be renamed".to_string(),
        ));
    }

    let existing = state
        .db
        .get_provider_by_id(&original_id, &app_type)?
        .ok_or_else(|| {
            AppError::InvalidInput(format!("OmO Native provider '{original_id}' not found"))
        })?;
    prepare(&mut provider)?;
    preserve_api_key(&existing.settings_config, &mut provider.settings_config);

    let previous_native = crate::omo_native_config::read_omo_native_provider(&original_id)?;
    if let Some(previous_native) = previous_native.as_ref() {
        crate::omo_native_config::replace_omo_native_provider(
            &original_id,
            previous_native,
            &provider.settings_config,
        )?;
    }
    if let Err(error) = state.db.save_provider(&app_type, &provider) {
        if let Some(previous_native) = previous_native.as_ref() {
            if let Err(rollback) = crate::omo_native_config::replace_omo_native_provider(
                &original_id,
                &provider.settings_config,
                previous_native,
            ) {
                return Err(AppError::Config(format!(
                    "failed to save OmO Native provider: {error}; native rollback failed: {rollback}"
                )));
            }
        }
        return Err(error);
    }
    Ok(true)
}

pub(super) fn delete(state: &AppState, id: &str) -> Result<(), AppError> {
    let app_type = AppType::OmoNative;
    let _guard = futures::executor::block_on(
        state
            .proxy_service
            .lock_switch_for_app(app_type.as_str()),
    );
    if state.db.get_provider_by_id(id, &app_type)?.is_none() {
        return Ok(());
    }
    let removed = crate::omo_native_config::remove_omo_native_provider(id)?;
    if let Err(error) = state.db.delete_provider(&app_type, id) {
        if let Some(removed) = removed.as_ref() {
            if let Err(rollback) =
                crate::omo_native_config::restore_omo_native_provider_if_missing(id, removed)
            {
                return Err(AppError::Config(format!(
                    "failed to delete OmO Native provider: {error}; native rollback failed: {rollback}"
                )));
            }
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn remove(state: &AppState, id: &str) -> Result<(), AppError> {
    let app_type = AppType::OmoNative;
    let _guard = futures::executor::block_on(
        state
            .proxy_service
            .lock_switch_for_app(app_type.as_str()),
    );
    let provider = state
        .db
        .get_provider_by_id(id, &app_type)?
        .ok_or_else(|| AppError::InvalidInput(format!("OmO Native provider '{id}' not found")))?;
    let Some(removed) = crate::omo_native_config::remove_omo_native_provider(id)? else {
        return Ok(());
    };
    let mut saved = provider;
    merge_native_config(&mut saved, removed.clone());
    if let Err(error) = state.db.save_provider(&app_type, &saved) {
        if let Err(rollback) =
            crate::omo_native_config::restore_omo_native_provider_if_missing(id, &removed)
        {
            return Err(AppError::Config(format!(
                "failed to preserve OmO Native provider before removal: {error}; native rollback failed: {rollback}"
            )));
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn enable(state: &AppState, id: &str) -> Result<SwitchResult, AppError> {
    let app_type = AppType::OmoNative;
    let _guard = futures::executor::block_on(
        state
            .proxy_service
            .lock_switch_for_app(app_type.as_str()),
    );
    let provider = state
        .db
        .get_provider_by_id(id, &app_type)?
        .ok_or_else(|| AppError::InvalidInput(format!("OmO Native provider '{id}' not found")))?;

    if let Some(native) = crate::omo_native_config::read_omo_native_provider(id)? {
        let mut synced = provider;
        merge_native_config(&mut synced, native);
        state.db.save_provider(&app_type, &synced)?;
        return Ok(SwitchResult::default());
    }
    ProviderService::validate_provider_settings(&app_type, &provider)?;
    crate::omo_native_config::insert_omo_native_provider(id, &provider.settings_config)?;
    Ok(SwitchResult::default())
}

fn sync_native_locked(
    state: &AppState,
    native: &IndexMap<String, Value>,
) -> Result<usize, AppError> {
    let app_type = AppType::OmoNative;
    let saved = state.db.get_all_providers(&app_type)?;
    let mut changed = 0;
    for (id, config) in native {
        let mut provider = saved.get(id).cloned().unwrap_or_else(|| {
            let name = native_provider_name(config).unwrap_or(id).to_string();
            let mut provider = Provider::with_id(id.clone(), name, config.clone(), None);
            provider.category = Some("custom".to_string());
            provider.icon = Some("opencode".to_string());
            provider
        });
        let is_new = !saved.contains_key(id);
        let previous_name = provider.name.clone();
        let previous_config = provider.settings_config.clone();
        merge_native_config(&mut provider, config.clone());
        if !is_new && provider.name == previous_name && provider.settings_config == previous_config {
            continue;
        }
        state.db.save_provider(&app_type, &provider)?;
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

fn prepare(provider: &mut Provider) -> Result<(), AppError> {
    crate::omo_native_config::validate_provider_node(&provider.id, &provider.settings_config)?;
    provider.in_failover_queue = false;
    if let Some(meta) = provider.meta.take() {
        provider.meta = Some(ProviderMeta {
            usage_script: meta.usage_script,
            is_partner: meta.is_partner,
            partner_promotion_key: meta.partner_promotion_key,
            ..ProviderMeta::default()
        });
    }
    if let Some(config) = provider.settings_config.as_object_mut() {
        if config.contains_key("name") {
            config.insert("name".to_string(), Value::String(provider.name.clone()));
        }
    }
    ProviderService::normalize_usage_script_credential_overrides(&AppType::OmoNative, provider);
    Ok(())
}

fn preserve_api_key(previous: &Value, replacement: &mut Value) {
    let has_replacement_key = replacement
        .get("apiKey")
        .and_then(Value::as_str)
        .is_some_and(|key| !key.trim().is_empty());
    if has_replacement_key {
        return;
    }
    let Some(previous_key) = previous.get("apiKey").and_then(Value::as_str) else {
        return;
    };
    if let Some(replacement) = replacement.as_object_mut() {
        replacement.insert("apiKey".to_string(), Value::String(previous_key.to_string()));
    }
}
