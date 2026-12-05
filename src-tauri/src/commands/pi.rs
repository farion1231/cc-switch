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
        // 关掉用量查询、换了模板：这张卡原来的额度快照不再有卡指向，一并清掉
        let updated =
            ProviderService::update_pi_usage_script(state, app_type.clone(), &id, usageScript);
        super::provider::forgetting_unused_quota(state, &[app_type], updated)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub(crate) fn get_pi_session_discovery() -> PiSessionDiscovery {
    crate::session_manager::providers::pi::session_discovery()
}
