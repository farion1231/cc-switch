//! Step Plan account usage & quota queries (`GET /step_plan/v1/usage`).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::codex_config::codex_url_host_matches_any;
use crate::error::AppError;
use crate::services::subscription::{
    CredentialStatus, ExtraUsage, QuotaTier, SubscriptionQuota, TIER_CREDITS, TIER_FIVE_HOUR,
    TIER_WEEKLY_LIMIT,
};

pub(super) const QUOTA_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_BODY: usize = 256 * 1024;

const CN_USAGE_URL: &str = "https://api.stepfun.com/step_plan/v1/usage";
const OVERSEA_USAGE_URL: &str = "https://api.stepfun.ai/step_plan/v1/usage";

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn millis_to_iso8601(ms: i64) -> Option<String> {
    if ms <= 0 {
        return None;
    }
    let secs = ms / 1000;
    let nsecs = ((ms % 1000) * 1_000_000) as u32;
    chrono::DateTime::from_timestamp(secs, nsecs).map(|dt| dt.to_rfc3339())
}

fn parse_nonneg_decimal(value: Option<&Value>) -> Option<f64> {
    let parsed = match value? {
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    (parsed.is_finite() && parsed >= 0.0).then_some(parsed)
}

fn parse_percent(value: Option<&Value>) -> Option<f64> {
    let parsed = value?.as_f64()?;
    (parsed.is_finite() && (0.0..=100.0).contains(&parsed)).then_some(parsed)
}

fn trimmed_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(crate) fn usage_url(base_url_or_profile: &str) -> &'static str {
    if base_url_or_profile == super::PROFILE_OVERSEA
        || codex_url_host_matches_any(base_url_or_profile, &["api.stepfun.ai"])
    {
        OVERSEA_USAGE_URL
    } else {
        CN_USAGE_URL
    }
}

/// Fetch Step Plan quota for either CN (`api.stepfun.com`) or Oversea (`api.stepfun.ai`).
///
/// Transport errors return `Err` (transient); HTTP auth/status/parse errors return
/// `Ok(SubscriptionQuota { success: false, .. })` so callers avoid blind retries.
pub(crate) async fn fetch_step_plan_quota(
    base_url: &str,
    api_key: &str,
) -> Result<SubscriptionQuota, AppError> {
    let url = usage_url(base_url);
    fetch_step_plan_quota_at(url, api_key).await
}

pub(crate) async fn fetch_step_plan_quota_at(
    url: &str,
    api_key: &str,
) -> Result<SubscriptionQuota, AppError> {
    let client = crate::proxy::http_client::no_redirect_for_url(url).map_err(AppError::Message)?;
    let resp = client
        .get(url)
        .header("Authorization", format!("Bearer {}", api_key.trim()))
        .header("Accept", "application/json")
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| AppError::Message(format!("Network error: {e}")))?;

    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Ok(SubscriptionQuota::error(
            "stepcode",
            CredentialStatus::Expired,
            "Authentication failed (HTTP 401). Please re-login or check your Step Plan key."
                .to_string(),
        ));
    }
    if status == reqwest::StatusCode::FORBIDDEN {
        return Ok(SubscriptionQuota::error(
            "stepcode",
            CredentialStatus::Expired,
            "Personal Plan usage does not support this credential scope (HTTP 403).".to_string(),
        ));
    }
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(SubscriptionQuota::error(
            "stepcode",
            CredentialStatus::Valid,
            "Usage API is not available on this platform yet (HTTP 404).".to_string(),
        ));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Ok(SubscriptionQuota::error(
            "stepcode",
            CredentialStatus::Valid,
            "Too many queries (HTTP 429). Please retry after the cooldown.".to_string(),
        ));
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let snippet: String = body.chars().take(240).collect();
        return Ok(SubscriptionQuota::error(
            "stepcode",
            CredentialStatus::Valid,
            format!("API error (HTTP {status}): {snippet}"),
        ));
    }

    let raw = resp
        .bytes()
        .await
        .map_err(|e| AppError::Message(format!("Failed to read response: {e}")))?;
    if raw.len() > MAX_BODY {
        return Ok(SubscriptionQuota::error(
            "stepcode",
            CredentialStatus::Valid,
            "Usage response exceeded maximum size".to_string(),
        ));
    }

    let body: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(e) => {
            return Ok(SubscriptionQuota::error(
                "stepcode",
                CredentialStatus::Valid,
                format!("Failed to parse usage response: {e}"),
            ));
        }
    };

    match parse_step_plan_usage(&body) {
        Ok(quota) => Ok(quota),
        Err(err) => Ok(SubscriptionQuota::error(
            "stepcode",
            CredentialStatus::Valid,
            err.to_string(),
        )),
    }
}

/// Pure parser for Step Plan `/step_plan/v1/usage` JSON responses.
pub(crate) fn parse_step_plan_usage(body: &Value) -> Result<SubscriptionQuota, AppError> {
    let root = body.as_object().ok_or_else(|| {
        AppError::Message("Invalid Step Plan usage response: expected object".into())
    })?;
    if let Some(version) = root.get("schema_version").and_then(Value::as_i64) {
        if version != 1 {
            return Err(AppError::Message(format!(
                "Unsupported Step Plan usage schema_version: {version}"
            )));
        }
    }

    let plan = root.get("plan").and_then(Value::as_object).ok_or_else(|| {
        AppError::Message("Invalid Step Plan usage response: missing plan".into())
    })?;
    let quota = root
        .get("quota")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            AppError::Message("Invalid Step Plan usage response: missing quota".into())
        })?;

    let family = plan.get("family").and_then(Value::as_str).ok_or_else(|| {
        AppError::Message("Invalid Step Plan usage response: missing plan.family".into())
    })?;

    let plan_name = trimmed_str(plan.get("name"));
    let sub_expires_ms = plan
        .get("subscription")
        .and_then(|s| s.get("expires_at_ms"))
        .and_then(Value::as_i64);
    let sub_expires_iso = sub_expires_ms.and_then(millis_to_iso8601);
    let reason = trimmed_str(quota.get("reason"));

    match family {
        "coding" => {
            let windows = quota
                .get("windows")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    AppError::Message(
                        "Invalid Step Plan usage response: missing quota.windows".into(),
                    )
                })?;

            let mut five_hour: Option<QuotaTier> = None;
            let mut weekly: Option<QuotaTier> = None;
            for item in windows {
                let Some(win) = item.as_object() else {
                    continue;
                };
                let limited = win.get("limited").and_then(Value::as_bool).unwrap_or(false);
                if !limited {
                    continue;
                }
                let Some(used_percent) = parse_percent(win.get("used_percent")) else {
                    continue;
                };
                let resets_at = win
                    .get("resets_at_ms")
                    .and_then(Value::as_i64)
                    .and_then(millis_to_iso8601);
                match win.get("id").and_then(Value::as_str) {
                    Some("five_hour") if five_hour.is_none() => {
                        five_hour = Some(QuotaTier {
                            name: TIER_FIVE_HOUR.to_string(),
                            utilization: used_percent,
                            resets_at,
                            used_value_usd: None,
                            max_value_usd: None,
                        });
                    }
                    Some("weekly") if weekly.is_none() => {
                        weekly = Some(QuotaTier {
                            name: TIER_WEEKLY_LIMIT.to_string(),
                            utilization: used_percent,
                            resets_at,
                            used_value_usd: None,
                            max_value_usd: None,
                        });
                    }
                    _ => {}
                }
            }

            let mut tiers = Vec::new();
            if let Some(t) = five_hour {
                tiers.push(t);
            }
            if let Some(t) = weekly {
                tiers.push(t);
            }

            Ok(SubscriptionQuota {
                tool: "stepcode".to_string(),
                credential_status: CredentialStatus::Valid,
                credential_message: sub_expires_iso,
                success: true,
                tiers,
                extra_usage: None,
                reset_credits: None,
                credits_balance: None,
                plan_name: plan_name.or_else(|| Some("Step Plan".to_string())),
                error: None,
                queried_at: Some(now_millis()),
            })
        }
        "token" => {
            let mut sub_total = 0.0_f64;
            let mut sub_remaining = 0.0_f64;
            let mut sub_count = 0usize;
            let mut sub_single_pct: Option<f64> = None;
            let mut sub_reset_ms: Option<i64> = None;

            let mut topup_total = 0.0_f64;
            let mut topup_remaining = 0.0_f64;
            let mut topup_count = 0usize;
            let mut topup_single_pct: Option<f64> = None;
            let mut topup_reset_ms: Option<i64> = None;

            if let Some(buckets) = quota.get("credit_buckets").and_then(Value::as_array) {
                for item in buckets {
                    let Some(bucket) = item.as_object() else {
                        continue;
                    };
                    let kind = bucket.get("type").and_then(Value::as_str).unwrap_or("");
                    let Some(total) = parse_nonneg_decimal(bucket.get("total")) else {
                        continue;
                    };
                    let Some(remaining) = parse_nonneg_decimal(bucket.get("remaining")) else {
                        continue;
                    };
                    let pct = parse_percent(bucket.get("used_percent"));
                    let reset_ms = bucket
                        .get("resets_at_ms")
                        .and_then(Value::as_i64)
                        .filter(|&ms| ms > 0)
                        .or_else(|| {
                            bucket
                                .get("expires_at_ms")
                                .and_then(Value::as_i64)
                                .filter(|&ms| ms > 0)
                        });

                    match kind {
                        "subscription" => {
                            sub_count += 1;
                            sub_total += total;
                            sub_remaining += remaining;
                            sub_single_pct = if sub_count == 1 { pct } else { None };
                            if let Some(ms) = reset_ms {
                                sub_reset_ms = Some(sub_reset_ms.map_or(ms, |cur| cur.min(ms)));
                            }
                        }
                        "topup" => {
                            topup_count += 1;
                            topup_total += total;
                            topup_remaining += remaining;
                            topup_single_pct = if topup_count == 1 { pct } else { None };
                            if let Some(ms) = reset_ms {
                                topup_reset_ms = Some(topup_reset_ms.map_or(ms, |cur| cur.min(ms)));
                            }
                        }
                        _ => {}
                    }
                }
            }

            let compute_pct = |total: f64, remaining: f64, direct: Option<f64>| -> f64 {
                if let Some(p) = direct {
                    return p;
                }
                if total > 0.0 {
                    (((total - remaining).max(0.0) / total) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                }
            };

            let mut tiers = Vec::new();
            if sub_count > 0 {
                tiers.push(QuotaTier {
                    name: TIER_CREDITS.to_string(),
                    utilization: compute_pct(sub_total, sub_remaining, sub_single_pct),
                    resets_at: sub_reset_ms.or(sub_expires_ms).and_then(millis_to_iso8601),
                    used_value_usd: None,
                    max_value_usd: None,
                });
            } else if topup_count > 0 {
                tiers.push(QuotaTier {
                    name: TIER_CREDITS.to_string(),
                    utilization: compute_pct(topup_total, topup_remaining, topup_single_pct),
                    resets_at: topup_reset_ms
                        .or(sub_expires_ms)
                        .and_then(millis_to_iso8601),
                    used_value_usd: None,
                    max_value_usd: None,
                });
            }

            let extra_usage = if topup_count > 0 {
                let used = (topup_total - topup_remaining).max(0.0);
                Some(ExtraUsage {
                    is_enabled: true,
                    monthly_limit: Some(topup_total),
                    used_credits: Some(used),
                    utilization: (topup_total > 0.0)
                        .then(|| compute_pct(topup_total, topup_remaining, topup_single_pct)),
                    currency: Some("credits".to_string()),
                })
            } else {
                None
            };

            if tiers.is_empty() {
                return Ok(SubscriptionQuota {
                    tool: "stepcode".to_string(),
                    credential_status: CredentialStatus::Valid,
                    credential_message: sub_expires_iso,
                    success: false,
                    tiers: vec![],
                    extra_usage,
                    reset_credits: None,
                    credits_balance: None,
                    plan_name: plan_name.or_else(|| Some("Step Plan".to_string())),
                    error: Some(reason.unwrap_or_else(|| {
                        "Step Plan token credit buckets unavailable".to_string()
                    })),
                    queried_at: Some(now_millis()),
                });
            }

            Ok(SubscriptionQuota {
                tool: "stepcode".to_string(),
                credential_status: CredentialStatus::Valid,
                credential_message: sub_expires_iso,
                success: true,
                tiers,
                extra_usage,
                reset_credits: None,
                credits_balance: None,
                plan_name: plan_name.or_else(|| Some("Step Plan".to_string())),
                error: None,
                queried_at: Some(now_millis()),
            })
        }
        "none" => Ok(SubscriptionQuota {
            tool: "stepcode".to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: None,
            success: false,
            tiers: vec![],
            extra_usage: None,
            reset_credits: None,
            credits_balance: None,
            plan_name,
            error: Some(reason.unwrap_or_else(|| "No active Step Plan subscription".to_string())),
            queried_at: Some(now_millis()),
        }),
        other => Err(AppError::Message(format!(
            "Unsupported Step Plan family: {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_cn_and_oversea_usage_urls() {
        assert_eq!(usage_url("step_plan"), CN_USAGE_URL);
        assert_eq!(
            usage_url("https://api.stepfun.com/step_plan/v1"),
            CN_USAGE_URL
        );
        assert_eq!(usage_url("step_plan_oversea"), OVERSEA_USAGE_URL);
        assert_eq!(
            usage_url("https://api.stepfun.ai/step_plan/v1"),
            OVERSEA_USAGE_URL
        );
    }

    #[test]
    fn parses_coding_family_usage() {
        let body = json!({
            "schema_version": 1,
            "observed_at_ms": 1735689600000_i64,
            "scope": "personal_account",
            "account": { "id": "42" },
            "plan": {
                "state": "known",
                "family": "coding",
                "name": "Step Plan Pro",
                "subscription": { "id": "100", "expires_at_ms": 1738368000000_i64 }
            },
            "quota": {
                "state": "known",
                "allowed": true,
                "reason": null,
                "windows": [
                    {
                        "id": "weekly",
                        "limited": true,
                        "used_percent": 65.5,
                        "resets_at_ms": 1736294400000_i64
                    },
                    {
                        "id": "five_hour",
                        "limited": true,
                        "used_percent": 12.0,
                        "resets_at_ms": 1735707600000_i64
                    }
                ],
                "credit_buckets": []
            }
        });

        let quota = parse_step_plan_usage(&body).unwrap();
        assert!(quota.success);
        assert_eq!(quota.plan_name.as_deref(), Some("Step Plan Pro"));
        assert!(quota.credential_message.is_some());
        assert_eq!(quota.tiers.len(), 2);
        assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
        assert!((quota.tiers[0].utilization - 12.0).abs() < 1e-9);
        assert!(quota.tiers[0].resets_at.is_some());
        assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
        assert!((quota.tiers[1].utilization - 65.5).abs() < 1e-9);
    }

    #[test]
    fn parses_token_family_usage_with_subscription_and_topup() {
        let body = json!({
            "schema_version": 1,
            "observed_at_ms": 1735689600000_i64,
            "scope": "personal_account",
            "account": { "id": "42" },
            "plan": {
                "state": "known",
                "family": "token",
                "name": "Token Plus",
                "subscription": { "id": "200", "expires_at_ms": 1738368000000_i64 }
            },
            "quota": {
                "state": "known",
                "allowed": true,
                "reason": null,
                "windows": [],
                "credit_buckets": [
                    {
                        "type": "subscription",
                        "total": "1000000",
                        "remaining": "400000",
                        "used_percent": null,
                        "resets_at_ms": 1738368000000_i64,
                        "expires_at_ms": null
                    },
                    {
                        "type": "topup",
                        "total": "500000",
                        "remaining": "350000",
                        "used_percent": 30.0,
                        "resets_at_ms": null,
                        "expires_at_ms": 1740000000000_i64
                    }
                ]
            }
        });

        let quota = parse_step_plan_usage(&body).unwrap();
        assert!(quota.success);
        assert_eq!(quota.plan_name.as_deref(), Some("Token Plus"));
        assert_eq!(quota.tiers.len(), 1);
        assert_eq!(quota.tiers[0].name, TIER_CREDITS);
        assert!((quota.tiers[0].utilization - 60.0).abs() < 1e-9);
        let extra = quota.extra_usage.expect("topup extra_usage");
        assert!(extra.is_enabled);
        assert_eq!(extra.monthly_limit, Some(500000.0));
        assert_eq!(extra.used_credits, Some(150000.0));
        assert_eq!(extra.utilization, Some(30.0));
    }

    #[test]
    fn parses_none_family_as_no_active_subscription() {
        let body = json!({
            "schema_version": 1,
            "observed_at_ms": 1735689600000_i64,
            "scope": "personal_account",
            "account": { "id": "42" },
            "plan": {
                "state": "known",
                "family": "none",
                "name": null,
                "subscription": null
            },
            "quota": {
                "state": "known",
                "allowed": false,
                "reason": "Subscription expired",
                "windows": [],
                "credit_buckets": []
            }
        });

        let quota = parse_step_plan_usage(&body).unwrap();
        assert!(!quota.success);
        assert!(quota.tiers.is_empty());
        assert_eq!(quota.error.as_deref(), Some("Subscription expired"));
    }
}
