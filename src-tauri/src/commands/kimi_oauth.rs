use crate::app_config::AppType;
use crate::services::kimi_oauth::{
    KimiLoginPoll, KimiLoginStart, KimiOAuthManager, KimiOAuthStatus, KimiRegion,
};
use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;
use tauri::State;

/// Accounts changed: a new sign-in can reuse an account ID for another person,
/// so drop the quotas the tray remembers. Open cards query again.
fn accounts_changed(app: &tauri::AppHandle, app_state: &AppState) {
    app_state.usage_cache.invalidate_kimi_accounts();
    crate::tray::schedule_tray_refresh(app);
    crate::commands::official_cards_sync::emit_official_cards_updated(app, &AppType::Kimi);
}

#[tauri::command]
pub async fn kimi_oauth_status(
    identify: bool,
    state: State<'_, KimiOAuthManager>,
) -> Result<KimiOAuthStatus, String> {
    state.status(identify).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_start(
    region: KimiRegion,
    account_id: Option<String>,
    state: State<'_, KimiOAuthManager>,
) -> Result<KimiLoginStart, String> {
    state.start(region, account_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_poll(
    app: tauri::AppHandle,
    flow_id: String,
    state: State<'_, KimiOAuthManager>,
    app_state: State<'_, AppState>,
) -> Result<KimiLoginPoll, String> {
    let poll = state.poll(&flow_id).await?;
    if poll.authenticated {
        accounts_changed(&app, &app_state);
    }
    Ok(poll)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_cancel(
    flow_id: String,
    state: State<'_, KimiOAuthManager>,
) -> Result<bool, String> {
    Ok(state.cancel(&flow_id).await)
}

/// Separate accounts are deleted with their saved profile; Kimi's own default
/// login is only removed from the list.
#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_remove(
    app: tauri::AppHandle,
    account_id: String,
    state: State<'_, KimiOAuthManager>,
    app_state: State<'_, AppState>,
) -> Result<(), String> {
    // Listing Kimi providers writes native entries back to the database too.
    let _guard = app_state.proxy_service.lock_switch_for_app("kimi").await;
    let result = state
        .remove(&account_id, || {
            app_state.db.delete_provider(&AppType::Kimi, &account_id)?;
            Ok(())
        })
        .await;
    if result.is_ok() {
        accounts_changed(&app, &app_state);
    }
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_quota(
    app: tauri::AppHandle,
    account_id: String,
    state: State<'_, KimiOAuthManager>,
    app_state: State<'_, AppState>,
) -> Result<SubscriptionQuota, String> {
    let quota = state.quota(&account_id).await?;
    // The tray's provider list shows the last result under this account's card.
    app_state
        .usage_cache
        .put_kimi_account(account_id, quota.clone());
    crate::tray::schedule_tray_refresh(&app);
    Ok(quota)
}

/// The account's current official model catalog, for editing its card.
#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_models(
    account_id: String,
    state: State<'_, KimiOAuthManager>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    state.models(&account_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_use_account(
    account_id: String,
    state: State<'_, KimiOAuthManager>,
) -> Result<(), String> {
    state.use_account(&account_id).await
}
