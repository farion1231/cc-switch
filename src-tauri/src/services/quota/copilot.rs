//! GitHub Copilot 账号的额度：仓库里存 GitHub 回的原始用量（三项额度各带次数，同一个重置
//! 日期），卡片、授权中心、托盘都读这一份，各自转成要画的样子。

use serde::{Deserialize, Serialize};

use super::failure::QuotaFailureKind;
use crate::proxy::providers::copilot_auth::CopilotUsageResponse;

/// 一次 Copilot 额度查询的结果。查到了 `usage` 就是 GitHub 的原始用量；没查到时为 `None`，
/// 原因在 `failure_kind` 和 `error` 里。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotQuota {
    pub usage: Option<CopilotUsageResponse>,
    /// 没查到的原因类别（见 `services::quota::classify`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<QuotaFailureKind>,
    pub error: Option<String>,
    /// 查到的时间（毫秒时间戳）；没查到为 `None`
    pub queried_at: Option<i64>,
}

impl CopilotQuota {
    /// 刚查到的一份用量。
    pub fn fetched(usage: CopilotUsageResponse) -> Self {
        Self {
            usage: Some(usage),
            failure_kind: None,
            error: None,
            queried_at: Some(chrono::Utc::now().timestamp_millis()),
        }
    }

    /// 没查到。
    pub fn failed(kind: QuotaFailureKind, message: Option<String>) -> Self {
        Self {
            usage: None,
            failure_kind: Some(kind),
            error: message,
            queried_at: None,
        }
    }

    /// Credits（高级请求）用掉的百分比；当前计划不含这一项（Free，总额 0）或没查到时为 `None`。
    pub fn premium_utilization(&self) -> Option<f64> {
        let premium = &self.usage.as_ref()?.quota_snapshots.premium_interactions;
        if premium.entitlement <= 0 {
            return None;
        }
        let (total, remaining) = (premium.entitlement as f64, premium.remaining as f64);
        Some((total - remaining) / total * 100.0)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// 一份 GitHub 用量回包：Credits 总额 `entitlement`、剩 `remaining`，补全和聊天不限量。
    pub(crate) fn usage(entitlement: i64, remaining: i64) -> CopilotUsageResponse {
        let unlimited = json!({
            "entitlement": 0, "remaining": 0, "percent_remaining": 100.0, "unlimited": true
        });
        serde_json::from_value(json!({
            "copilot_plan": "individual",
            "access_type_sku": "monthly_subscriber_quota",
            "quota_reset_date": "2026-12-01",
            "quota_snapshots": {
                "chat": unlimited,
                "completions": unlimited,
                "premium_interactions": {
                    "entitlement": entitlement,
                    "remaining": remaining,
                    "percent_remaining": 0.0,
                    "unlimited": false
                }
            }
        }))
        .expect("usage fixture")
    }

    #[test]
    fn premium_utilization_is_the_used_share_of_credits() {
        let used = |entitlement, remaining| {
            CopilotQuota::fetched(usage(entitlement, remaining)).premium_utilization()
        };
        assert_eq!(used(300, 180), Some(40.0));
        assert_eq!(used(300, 0), Some(100.0));
        // Free 计划不含 Credits（总额 0）、接口给 -1 当「不适用」：都不算一行额度
        assert_eq!(used(0, 0), None);
        assert_eq!(used(-1, 0), None);
        let failed = CopilotQuota::failed(QuotaFailureKind::LoginExpired, None);
        assert_eq!(failed.premium_utilization(), None);
    }

    #[test]
    fn serializes_camel_case_with_the_raw_usage_inside() {
        let mut quota = CopilotQuota::fetched(usage(300, 180));
        quota.queried_at = Some(7);
        let value = serde_json::to_value(&quota).expect("serialize");
        assert_eq!(value["queriedAt"], json!(7));
        assert_eq!(value["usage"]["copilot_plan"], json!("individual"));
        assert_eq!(
            value["usage"]["quota_snapshots"]["premium_interactions"]["remaining"],
            json!(180)
        );
        assert!(value.get("failureKind").is_none());

        // 没查到：界面按 `failureKind` 分类，`usage` 为 null
        let failed = CopilotQuota::failed(QuotaFailureKind::LoginExpired, Some("boom".into()));
        let value = serde_json::to_value(&failed).expect("serialize");
        assert_eq!(value["usage"], json!(null));
        assert_eq!(value["failureKind"], json!("loginExpired"));
        assert_eq!(value["error"], json!("boom"));
        assert_eq!(value["queriedAt"], json!(null));
    }
}
