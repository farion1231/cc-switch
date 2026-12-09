use crate::services::quota::{self, QuotaPresentation};
use crate::services::subscription::SubscriptionQuota;

/// 用量配置弹窗「测试」Coding Plan 的结果：试查到的各档（弹窗写成一句摘要），连同卡片按
/// 这份结果会画成什么（`view`：照卡片查到时存的那种形状——每档一条的脚本结果——算的，
/// 测试成功后弹窗把它写进这张卡的额度缓存）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct CodingPlanTestResult {
    #[serde(flatten)]
    pub quota: SubscriptionQuota,
    pub view: QuotaPresentation,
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
) -> Result<CodingPlanTestResult, String> {
    let quota = crate::services::coding_plan::get_coding_plan_quota(
        &base_url,
        &api_key,
        access_key_id.as_deref(),
        secret_access_key.as_deref(),
        coding_plan_provider.as_deref(),
        team_organization_id.as_deref(),
        team_project_id.as_deref(),
    )
    .await?;
    let as_usage = crate::commands::coding_plan_as_usage(quota.clone());
    Ok(CodingPlanTestResult {
        view: quota::preview_view(as_usage.into()),
        quota,
    })
}
