use crate::app_config::AppType;
use crate::provider::UsageResult;
use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;
use std::str::FromStr;
use tauri::{AppHandle, State};
use uuid::Uuid;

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
    let sessions = &state.usage_cache.qwen;
    let (provider, guard) = sessions.saved_provider(&state.db, &card).await?;
    state.usage_cache.invalidate_qwen_browser(&card.0, &card.1);
    sessions
        .login(&card, &provider, flow_id, guard, |url| {
            crate::host_open::open_url(&app_handle, url).is_ok()
        })
        .await?;
    if !sessions
        .saved_provider(&state.db, &card)
        .await
        .is_ok_and(|(p, _guard)| sessions.connected_flow(&card, &p, flow_id))
    {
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
    let guard = state.usage_cache.qwen.revision(&card).lock_owned().await;
    if state.usage_cache.qwen.remove(&card, flow_id) {
        guard.advance();
        state.usage_cache.invalidate_qwen_browser(&card.0, &card.1);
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
    let sessions = &state.usage_cache.qwen;
    let (provider, _guard) = sessions.saved_provider(&state.db, &card).await?;
    Ok(sessions.connected(&card, &provider))
}

/// Test before saving the script. No inference key or account tokens in IPC.
#[tauri::command]
pub async fn qwen_plan_usage(
    state: State<'_, AppState>,
    app: String,
    provider_id: String,
) -> Result<UsageResult, String> {
    let card = (AppType::from_str(&app)?, provider_id);
    let sessions = &state.usage_cache.qwen;
    let revision = sessions.revision(&card);
    let (provider, guard) = sessions.saved_provider(&state.db, &card).await?;
    let version = guard.version;
    let result = sessions.query(&card, &provider, guard).await;
    let _publication =
        crate::services::qwen_token_plan::lock_for_publish(revision, version).await?;
    result.map_err(str::to_owned)
}
