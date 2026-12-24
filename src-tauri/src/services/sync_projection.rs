//! Refresh derived live state after restoring shared configuration.

use std::sync::Mutex;

use crate::database::Database;
use crate::error::AppError;
use crate::proxy::http_client;
use crate::services::{model_pricing, McpService, PromptService, ProviderService, SkillService};
use crate::settings;
use crate::store::AppState;

/// Call inside the sync lock, including when recovery applied data before a later error.
pub(crate) async fn project_sync_result(
    result: Result<serde_json::Value, AppError>,
    state: AppState,
    applied: bool,
) -> Result<serde_json::Value, AppError> {
    let applied = applied
        || result.as_ref().is_ok_and(|value| {
            value.get("applied").and_then(serde_json::Value::as_bool) == Some(true)
        });
    if !applied {
        return result;
    }
    let projection =
        tauri::async_runtime::spawn_blocking(move || run_post_import_sync(&state)).await;
    let warning = match projection {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(error.to_string()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(warning) = warning {
        log::warn!("[Sync] post-application projection failed: {warning}");
        if let Ok(mut value) = result {
            value["warning"] = serde_json::Value::String(warning);
            return Ok(value);
        }
    }
    result
}

/// Serialize database writes and proxy projection in the same order.
pub(crate) static PROXY_UPDATE: Mutex<()> = Mutex::new(());

/// Invalid restored routes fall back to a direct connection and report a warning.
pub(crate) fn reload_global_proxy_from_db(db: &Database) -> Result<(), String> {
    let _update = PROXY_UPDATE
        .lock()
        .map_err(|_| "Failed to lock global proxy update".to_string())?;
    let stored = db.get_global_proxy_url().map_err(|e| e.to_string())?;
    if let Err(error) = http_client::apply_proxy(stored.as_deref()) {
        let _ = http_client::apply_proxy(None);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn run_post_import_sync(app_state: &AppState) -> Result<(), AppError> {
    let mut failures = Vec::new();

    if let Err(error) = ProviderService::sync_current_to_live(app_state) {
        failures.push(format!("live configuration: {error}"));
    }
    if let Err(error) = PromptService::sync_all_to_live(app_state) {
        failures.push(format!("prompts: {error}"));
    }
    if let Err(error) = McpService::sync_all_enabled(app_state) {
        failures.push(format!("MCP: {error}"));
    }
    for outcome in SkillService::resync_all_apps(&app_state.db) {
        if !outcome.ok {
            failures.push(format!(
                "Skills {}: {}",
                outcome.app,
                outcome.error.unwrap_or_else(|| outcome
                    .failed_skills
                    .into_iter()
                    .map(|skill| format!("{} {}", skill.directory, skill.error))
                    .collect::<Vec<_>>()
                    .join(", "))
            ));
        }
    }
    if let Err(error) = model_pricing::sync_local_model_pricing(&app_state.db) {
        failures.push(format!("model pricing: {error}"));
    }
    if let Err(error) = settings::reload_settings() {
        failures.push(format!("settings cache: {error}"));
    }

    match app_state.db.get_log_config() {
        Ok(log_config) => log::set_max_level(log_config.to_level_filter()),
        Err(error) => {
            log::set_max_level(log::LevelFilter::Info);
            failures.push(format!("runtime log level: {error}"));
        }
    }
    if let Err(error) = reload_global_proxy_from_db(&app_state.db) {
        failures.push(format!("global proxy: {error}"));
    }
    app_state.usage_cache.invalidate_all();

    if failures.is_empty() {
        Ok(())
    } else {
        Err(AppError::Message(format!(
            "部分导入后同步失败: {}",
            failures.join("; ")
        )))
    }
}
