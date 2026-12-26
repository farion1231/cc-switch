use super::run_db_task;
use crate::app_config::AppType;
use crate::provider::UsageScript;
use crate::services::pi_state::{PiCurrentState, PiStateService};
use crate::services::ProviderService;
use crate::session_manager::providers::pi::PiSessionDiscovery;
use crate::store::AppState;
use std::str::FromStr;
use tauri::State;

#[tauri::command]
pub(crate) async fn get_pi_current_state(
    state: State<'_, AppState>,
) -> Result<PiCurrentState, String> {
    run_db_task(&state, |state| {
        PiStateService::current(state).map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub(crate) async fn update_pi_provider_usage_script(
    state: State<'_, AppState>,
    app: String,
    id: String,
    #[allow(non_snake_case)] usageScript: UsageScript,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app)?;
    run_db_task(&state, move |state| {
        ProviderService::update_pi_usage_script(state, app_type, &id, usageScript)
            .map_err(|error| error.to_string())
    })
    .await
}

/// Sync Pi's `settings.json` default to the saved provider's first model.
///
/// Only acts when the provider's persisted `meta.piDefaultModelSync` switch is
/// on; the form calls it once after a successful save so a failed write can be
/// shown as a warning toast. It waits for Pi's switch lock and the database, so
/// like the other commands here it runs on the blocking pool.
#[tauri::command]
pub(crate) async fn sync_pi_native_default(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    run_db_task(&state, move |state| {
        ProviderService::sync_pi_native_default(state, &id).map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub(crate) fn get_pi_session_discovery() -> PiSessionDiscovery {
    crate::session_manager::providers::pi::session_discovery()
}
