use tauri::{AppHandle, State};

use crate::services::opencode_oauth::{
    self, OpencodeLoginPoll, OpencodeLoginStart, OpencodeOAuthStatus,
};
use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;

fn reconcile_opencode_providers(app: &AppHandle, state: &AppState) {
    if let Err(err) = crate::services::provider::import_opencode_providers_from_live(state) {
        log::warn!("Failed to reconcile OpenCode providers after OAuth change: {err}");
    }
    crate::tray::schedule_tray_status_check(app);
}

#[tauri::command]
pub async fn opencode_oauth_status() -> Result<OpencodeOAuthStatus, String> {
    tauri::async_runtime::spawn_blocking(opencode_oauth::status)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn opencode_oauth_start(
    account_id: Option<String>,
) -> Result<OpencodeLoginStart, String> {
    opencode_oauth::start_login(account_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn opencode_oauth_poll(
    app: AppHandle,
    state: State<'_, AppState>,
    flow_id: String,
) -> Result<OpencodeLoginPoll, String> {
    let poll = opencode_oauth::poll_login(&flow_id).await?;
    if poll.authenticated {
        reconcile_opencode_providers(&app, state.inner());
    }
    Ok(poll)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn opencode_oauth_cancel(flow_id: String) -> Result<bool, String> {
    Ok(opencode_oauth::cancel_login(&flow_id).await)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn opencode_oauth_use_account(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> Result<OpencodeOAuthStatus, String> {
    let status =
        tauri::async_runtime::spawn_blocking(move || opencode_oauth::use_account(&account_id))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    reconcile_opencode_providers(&app, state.inner());
    Ok(status)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn opencode_oauth_remove(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> Result<OpencodeOAuthStatus, String> {
    let status = opencode_oauth::remove_account(&account_id)
        .await
        .map_err(|e| e.to_string())?;
    reconcile_opencode_providers(&app, state.inner());
    Ok(status)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn opencode_oauth_quota(account_id: String) -> Result<SubscriptionQuota, String> {
    opencode_oauth::quota(&account_id).await
}
