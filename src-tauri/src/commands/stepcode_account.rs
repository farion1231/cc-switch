//! Step Code official Step Plan account state and dedicated Tauri commands.

use std::sync::Arc;

use crate::app_config::AppType;
use crate::commands::auth::{map_stepcode_account, ManagedAuthAccount};
use crate::error::AppError;
use crate::services::stepcode_account::{StepCodeAccountManager, StepCodeLiveSummary};
use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;

pub struct StepCodeAccountState(pub Arc<StepCodeAccountManager>);

#[tauri::command]
pub async fn stepcode_account_live(
    state: tauri::State<'_, StepCodeAccountState>,
) -> Result<StepCodeLiveSummary, String> {
    state.0.live_summary().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn stepcode_account_import_current(
    app: tauri::AppHandle,
    app_state: tauri::State<'_, AppState>,
    state: tauri::State<'_, StepCodeAccountState>,
) -> Result<ManagedAuthAccount, String> {
    let account = state.0.import_current().await.map_err(|e| e.to_string())?;
    super::official_cards_sync::sync_official_cards_and_emit(
        &app,
        app_state.inner(),
        &AppType::StepCode,
        None,
        true,
    )
    .await;
    crate::tray::schedule_tray_status_check(&app);
    let current = Some(account.id.clone());
    Ok(map_stepcode_account(account, current.as_deref()))
}

fn official_card_account_id(provider: &crate::provider::Provider) -> Result<String, AppError> {
    if !crate::stepcode_config::is_official_provider(provider) {
        return Err(AppError::localized(
            "stepcode.official.not_official",
            "这张卡不是 Step Code 官方登录卡",
            "This card is not a Step Code official sign-in card",
        ));
    }
    crate::stepcode_config::official_account_id(provider).ok_or_else(|| {
        AppError::localized(
            "stepcode.official.unbound",
            "这张卡未绑定 Step Plan 账号，请在授权中心管理账号",
            "Manage Step Plan accounts in the Authorization Center to sign in.",
        )
    })
}

#[tauri::command(rename_all = "camelCase")]
pub async fn stepcode_account_switch_provider(
    provider_id: String,
    app_state: tauri::State<'_, AppState>,
    state: tauri::State<'_, StepCodeAccountState>,
) -> Result<String, String> {
    crate::scope::require_enabled(&AppType::StepCode).map_err(|e| e.to_string())?;
    let _guard = app_state
        .proxy_service
        .lock_switch_for_app(AppType::StepCode.as_str())
        .await;
    let provider = app_state
        .db
        .get_provider_by_id(&provider_id, &AppType::StepCode)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("供应商 {provider_id} 不存在"))?;
    let account_id = official_card_account_id(&provider).map_err(|e| e.to_string())?;
    state
        .0
        .switch_to(&account_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(account_id)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn stepcode_account_quota(
    account_id: String,
    force: Option<bool>,
    state: tauri::State<'_, StepCodeAccountState>,
) -> Result<SubscriptionQuota, String> {
    state
        .0
        .quota(&account_id, force.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}
