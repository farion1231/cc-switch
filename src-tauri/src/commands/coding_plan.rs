use crate::app_config::AppType;
use crate::provider::{Provider, UsageResult};
use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;
use std::str::FromStr;
use tauri::{AppHandle, State};
use uuid::Uuid;

fn qwen_provider(state: &AppState, card: &(AppType, String)) -> Result<Provider, String> {
    state
        .db
        .get_provider_by_id(&card.1, &card.0)
        .ok()
        .flatten()
        .ok_or_else(|| "qwenUnsupported".to_owned())
}

#[tauri::command]
pub async fn get_coding_plan_quota(
    base_url: String,
    api_key: String,
    // 火山方舟用控制面 AK/SK 签名查询用量；其他供应商不传，沿用 api_key。
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    // 智谱团队版（zhipu_team）靠显式标识路由（base_url 与个人版相同无法区分）。
    coding_plan_provider: Option<String>,
    team_organization_id: Option<String>,
    team_project_id: Option<String>,
) -> Result<SubscriptionQuota, String> {
    crate::services::coding_plan::get_coding_plan_quota(
        &base_url,
        &api_key,
        access_key_id.as_deref(),
        secret_access_key.as_deref(),
        coding_plan_provider.as_deref(),
        team_organization_id.as_deref(),
        team_project_id.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn qwen_plan_login(
    app_handle: AppHandle,
    state: State<'_, AppState>,
    app: String,
    provider_id: String,
    flow_id: Uuid,
) -> Result<(), String> {
    let card = (AppType::from_str(&app)?, provider_id);
    let provider = qwen_provider(&state, &card)?;
    state.usage_cache.invalidate_script(&card.0, &card.1);
    let sessions = &state.usage_cache.qwen;
    sessions
        .login(&card, &provider, flow_id, |url| {
            crate::host_open::open_url(&app_handle, url).is_ok()
        })
        .await?;
    if !qwen_provider(&state, &card).is_ok_and(|p| sessions.connected(&card, &p)) {
        sessions.remove(&card, Some(flow_id));
        return Err("qwenCancelled".to_owned());
    }
    Ok(())
}

#[tauri::command]
pub async fn qwen_plan_disconnect(
    app_handle: AppHandle,
    state: State<'_, AppState>,
    app: String,
    provider_id: String,
    flow_id: Option<Uuid>,
) -> Result<(), String> {
    let card = (AppType::from_str(&app)?, provider_id);
    if state.usage_cache.qwen.remove(&card, flow_id) {
        state.usage_cache.invalidate_script(&card.0, &card.1);
        crate::tray::schedule_tray_refresh(&app_handle);
    }
    Ok(())
}

#[tauri::command]
pub async fn qwen_plan_connected(
    state: State<'_, AppState>,
    app: String,
    provider_id: String,
) -> Result<bool, String> {
    let card = (AppType::from_str(&app)?, provider_id);
    Ok(state
        .usage_cache
        .qwen
        .connected(&card, &qwen_provider(&state, &card)?))
}

/// Test before saving the script. No inference key or account tokens in IPC.
#[tauri::command]
pub async fn qwen_plan_usage(
    state: State<'_, AppState>,
    app: String,
    provider_id: String,
) -> Result<UsageResult, String> {
    let card = (AppType::from_str(&app)?, provider_id);
    let provider = qwen_provider(&state, &card)?;
    state
        .usage_cache
        .qwen
        .query(&card, &provider)
        .await
        .map_err(str::to_owned)
}
