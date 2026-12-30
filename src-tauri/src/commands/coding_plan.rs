use crate::app_config::AppType;
use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;
use std::str::FromStr;
use tauri::State;

fn needs_backend_credential_fallback(base_url: &str, api_key: &str) -> bool {
    let trimmed_key = api_key.trim();
    base_url.trim().is_empty()
        || trimmed_key.is_empty()
        || trimmed_key.starts_with("{env:")
        || trimmed_key.starts_with("{file:")
        || trimmed_key.starts_with('$')
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_coding_plan_quota(
    state: State<'_, AppState>,
    base_url: String,
    api_key: String,
    // 火山方舟用控制面 AK/SK 签名查询用量；其他供应商不传，沿用 api_key。
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    // 智谱团队版（zhipu_team）靠显式标识路由（base_url 与个人版相同无法区分）。
    coding_plan_provider: Option<String>,
    team_organization_id: Option<String>,
    team_project_id: Option<String>,
    app: Option<String>,
    provider_id: Option<String>,
) -> Result<SubscriptionQuota, String> {
    let is_zenmux = coding_plan_provider
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case("zenmux"));
    let mut effective_base_url = base_url;
    let mut effective_api_key = api_key;

    if !is_zenmux && needs_backend_credential_fallback(&effective_base_url, &effective_api_key) {
        if let (Some(app_str), Some(pid)) = (app.as_deref(), provider_id.as_deref()) {
            if let Ok(app_type) = AppType::from_str(app_str) {
                if let Ok(Some(provider)) = state.db.get_provider_by_id(pid, &app_type) {
                    let (resolved_base, resolved_key) =
                        provider.resolve_usage_credentials(&app_type);
                    if effective_base_url.trim().is_empty() && !resolved_base.is_empty() {
                        effective_base_url = resolved_base;
                    }
                    let trimmed_key = effective_api_key.trim();
                    if trimmed_key.is_empty()
                        || trimmed_key.starts_with("{env:")
                        || trimmed_key.starts_with("{file:")
                        || trimmed_key.starts_with('$')
                    {
                        effective_api_key = resolved_key;
                    }
                }
            }
        }
    }

    crate::services::coding_plan::get_coding_plan_quota(
        &effective_base_url,
        &effective_api_key,
        access_key_id.as_deref(),
        secret_access_key.as_deref(),
        coding_plan_provider.as_deref(),
        team_organization_id.as_deref(),
        team_project_id.as_deref(),
    )
    .await
}
