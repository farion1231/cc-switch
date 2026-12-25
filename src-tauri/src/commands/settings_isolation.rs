use tauri::State;

use super::run_db_task;
use crate::services::provider::settings_isolation;
use crate::store::AppState;

#[tauri::command]
pub async fn get_claude_settings_isolation() -> Result<bool, String> {
    Ok(settings_isolation::enabled())
}

#[tauri::command]
pub async fn set_claude_settings_isolation(
    enabled: bool,
    state: State<'_, AppState>,
) -> Result<(), String> {
    run_db_task(&state, move |state| {
        settings_isolation::set_enabled(state, enabled)
    })
    .await
}
