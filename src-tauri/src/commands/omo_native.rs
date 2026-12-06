use super::run_db_task;
use crate::services::omo_native_state::{OmoNativeCurrentState, OmoNativeStateService};
use crate::store::AppState;
use tauri::State;

#[tauri::command]
pub(crate) async fn get_omo_native_current_state(
    state: State<'_, AppState>,
) -> Result<OmoNativeCurrentState, String> {
    run_db_task(&state, |state| {
        OmoNativeStateService::current(state).map_err(|error| error.to_string())
    })
    .await
}
