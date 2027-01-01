use crate::services::subscription::SubscriptionQuota;

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn get_coding_plan_quota(
    state: tauri::State<'_, crate::store::AppState>,
    dsh_provider_id: Option<String>,
    base_url: String,
    api_key: String,
    // 火山方舟用控制面 AK/SK 签名查询用量；其他供应商不传，沿用 api_key。
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    // 智谱团队版（zhipu_team）靠显式标识路由（base_url 与个人版相同无法区分）。
    coding_plan_provider: Option<String>,
    team_organization_id: Option<String>,
    team_project_id: Option<String>,
    // 所属供应商的代理（用量设置里测试时传入）；启用全局代理时忽略
    proxy_url: Option<String>,
) -> Result<Option<SubscriptionQuota>, String> {
    let (base_url, api_key) = super::provider::resolve_usage_preview(
        &state.db,
        dsh_provider_id.as_deref(),
        base_url,
        api_key,
        coding_plan_provider.as_deref(),
    )?;
    let outcome = crate::proxy::http_client::scope_provider_proxy(
        proxy_url.as_deref(),
        crate::services::coding_plan::query_coding_plan(
            &base_url,
            &api_key,
            access_key_id.as_deref(),
            secret_access_key.as_deref(),
            coding_plan_provider.as_deref(),
            team_organization_id.as_deref(),
            team_project_id.as_deref(),
        ),
    )
    .await?;
    // Only the backend can classify a DSH-managed key. None requests the Admin Key balance.
    match outcome {
        crate::services::coding_plan::CodingPlanOutcome::MiniMaxPayg(_)
            if dsh_provider_id.is_some() =>
        {
            Ok(None)
        }
        other => Ok(Some(other.into_quota())),
    }
}
