//! Step Plan account usage & quota queries (`GET /step_plan/v1/usage`).

use std::time::Duration;

use serde_json::{Map, Value};

use crate::codex_config::codex_url_host_matches_any;
use crate::error::AppError;
use crate::services::subscription::{
    CredentialStatus::{self, Expired, Valid},
    ExtraUsage, QuotaTier, SubscriptionQuota, TIER_CREDITS, TIER_FIVE_HOUR, TIER_WEEKLY_LIMIT,
};

pub(super) const QUOTA_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_BODY: usize = 256 * 1024;
const CN_USAGE_URL: &str = "https://api.stepfun.com/step_plan/v1/usage";
const OVERSEA_USAGE_URL: &str = "https://api.stepfun.ai/step_plan/v1/usage";

fn millis_to_iso(ms: i64) -> Option<String> {
    (ms > 0)
        .then(|| chrono::DateTime::from_timestamp_millis(ms).map(|dt| dt.to_rfc3339()))
        .flatten()
}

fn nonneg_decimal(value: Option<&Value>) -> Option<f64> {
    let n = match value? {
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    (n.is_finite() && n >= 0.0).then_some(n)
}

fn percent(value: Option<&Value>) -> Option<f64> {
    value?
        .as_f64()
        .filter(|p| p.is_finite() && (0.0..=100.0).contains(p))
}

fn make_tier(name: &str, utilization: f64, resets_at: Option<String>) -> QuotaTier {
    QuotaTier {
        name: name.to_string(),
        utilization,
        resets_at,
        pace_window: Default::default(),
        used_value_usd: None,
        max_value_usd: None,
    }
}

#[derive(Default)]
struct BucketAgg {
    total: f64,
    rem: f64,
    count: usize,
    single_pct: Option<f64>,
    reset_ms: Option<i64>,
}

impl BucketAgg {
    fn push(&mut self, b: &Map<String, Value>) {
        let dec = |k| nonneg_decimal(b.get(k));
        let (Some(t), Some(r)) = (dec("total"), dec("remaining")) else {
            return;
        };
        self.count += 1;
        self.total += t;
        self.rem += r;
        self.single_pct = (self.count == 1)
            .then(|| percent(b.get("used_percent")))
            .flatten();
        let pos = |k| b.get(k).and_then(Value::as_i64).filter(|&ms| ms > 0);
        if let Some(ms) = pos("resets_at_ms").or_else(|| pos("expires_at_ms")) {
            self.reset_ms = Some(self.reset_ms.map_or(ms, |cur| cur.min(ms)));
        }
    }

    fn pct(&self) -> f64 {
        self.single_pct.unwrap_or_else(|| {
            if self.total > 0.0 {
                (((self.total - self.rem).max(0.0) / self.total) * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            }
        })
    }
}

pub(crate) fn usage_url(base_url_or_profile: &str) -> &'static str {
    let oversea = base_url_or_profile == super::PROFILE_OVERSEA
        || codex_url_host_matches_any(base_url_or_profile, &["api.stepfun.ai"]);
    if oversea {
        OVERSEA_USAGE_URL
    } else {
        CN_USAGE_URL
    }
}

/// Fetch Step Plan quota for CN or Oversea. Transport errors return `Err`;
/// HTTP auth/status/parse errors return `Ok(SubscriptionQuota { success: false, .. })`.
pub(crate) async fn fetch_step_plan_quota(
    base_url: &str,
    api_key: &str,
) -> Result<SubscriptionQuota, AppError> {
    fetch_step_plan_quota_at(usage_url(base_url), api_key).await
}

pub(crate) async fn fetch_step_plan_quota_at(
    url: &str,
    api_key: &str,
) -> Result<SubscriptionQuota, AppError> {
    let qerr = |s: CredentialStatus, m: String| Ok(SubscriptionQuota::error("stepcode", s, m));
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
    if !status.is_success() {
        let code = status.as_u16();
        let cs = matches!(code, 401 | 403)
            .then_some(Expired)
            .unwrap_or(Valid);
        let msg = match code {
            401 => "Authentication failed (HTTP 401). Please re-login or check your Step Plan key."
                .into(),
            403 => "Personal Plan usage does not support this credential scope (HTTP 403).".into(),
            404 => "Usage API is not available on this platform yet (HTTP 404).".into(),
            429 => "Too many queries (HTTP 429). Please retry after the cooldown.".into(),
            _ => {
                let body = resp.text().await.unwrap_or_default();
                let snippet: String = body.chars().take(240).collect();
                format!("API error (HTTP {status}): {snippet}")
            }
        };
        return qerr(cs, msg);
    }

    let raw = resp
        .bytes()
        .await
        .map_err(|e| AppError::Message(format!("Failed to read response: {e}")))?;
    if raw.len() > MAX_BODY {
        return qerr(Valid, "Usage response exceeded maximum size".into());
    }
    let body: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(e) => return qerr(Valid, format!("Failed to parse usage response: {e}")),
    };
    Ok(parse_step_plan_usage(&body)
        .unwrap_or_else(|e| SubscriptionQuota::error("stepcode", Valid, e.to_string())))
}

/// Pure parser for Step Plan `/step_plan/v1/usage` JSON responses.
pub(crate) fn parse_step_plan_usage(body: &Value) -> Result<SubscriptionQuota, AppError> {
    let invalid = |m: &str| AppError::Message(format!("Invalid Step Plan usage response: {m}"));
    let root = body.as_object().ok_or_else(|| invalid("expected object"))?;
    let bad_ver = root.get("schema_version").and_then(Value::as_i64);
    if let Some(v) = bad_ver.filter(|&v| v != 1) {
        return Err(AppError::Message(format!(
            "Unsupported Step Plan usage schema_version: {v}"
        )));
    }
    let obj = |k| {
        root.get(k)
            .and_then(Value::as_object)
            .ok_or_else(|| invalid(&format!("missing {k}")))
    };
    let (plan, quota) = (obj("plan")?, obj("quota")?);
    let family = plan
        .get("family")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing plan.family"))?;

    let sub_exp_ms = plan
        .get("subscription")
        .and_then(|s| s.get("expires_at_ms"))
        .and_then(Value::as_i64);
    let reason = super::trimmed(quota.get("reason"));
    let mut out = SubscriptionQuota {
        credential_status: Valid,
        credential_message: sub_exp_ms.and_then(millis_to_iso),
        success: true,
        plan_name: super::trimmed(plan.get("name"))
            .or_else(|| (family != "none").then(|| "Step Plan".into())),
        queried_at: Some(chrono::Utc::now().timestamp_millis()),
        ..SubscriptionQuota::not_found("stepcode")
    };

    match family {
        "coding" => {
            let wins = quota
                .get("windows")
                .and_then(Value::as_array)
                .ok_or_else(|| invalid("missing quota.windows"))?;
            for (id, name) in [("five_hour", TIER_FIVE_HOUR), ("weekly", TIER_WEEKLY_LIMIT)] {
                out.tiers
                    .extend(wins.iter().filter_map(Value::as_object).find_map(|w| {
                        let ok = w.get("id").and_then(Value::as_str) == Some(id)
                            && w.get("limited").and_then(Value::as_bool).unwrap_or(false);
                        let pct = ok.then(|| percent(w.get("used_percent"))).flatten()?;
                        let reset = w.get("resets_at_ms").and_then(Value::as_i64);
                        Some(make_tier(name, pct, reset.and_then(millis_to_iso)))
                    }));
            }
        }
        "token" => {
            let (mut sub, mut topup) = (BucketAgg::default(), BucketAgg::default());
            let buckets = quota.get("credit_buckets").and_then(Value::as_array);
            for b in buckets.into_iter().flatten().filter_map(Value::as_object) {
                match b.get("type").and_then(Value::as_str) {
                    Some("subscription") => sub.push(b),
                    Some("topup") => topup.push(b),
                    _ => {}
                }
            }
            let primary = if sub.count > 0 {
                Some(&sub)
            } else {
                (topup.count > 0).then_some(&topup)
            };
            if let Some(agg) = primary {
                let resets = agg.reset_ms.or(sub_exp_ms).and_then(millis_to_iso);
                out.tiers.push(make_tier(TIER_CREDITS, agg.pct(), resets));
            } else {
                out.success = false;
                out.error = Some(
                    reason.unwrap_or_else(|| "Step Plan token credit buckets unavailable".into()),
                );
            }
            out.extra_usage = (topup.count > 0).then(|| ExtraUsage {
                is_enabled: true,
                monthly_limit: Some(topup.total),
                used_credits: Some((topup.total - topup.rem).max(0.0)),
                utilization: (topup.total > 0.0).then(|| topup.pct()),
                currency: Some("credits".into()),
            });
        }
        "none" => {
            out.credential_message = None;
            out.success = false;
            out.error = Some(reason.unwrap_or_else(|| "No active Step Plan subscription".into()));
        }
        other => {
            return Err(AppError::Message(format!(
                "Unsupported Step Plan family: {other}"
            )))
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(family: &str, name: Option<&str>, quota: Value) -> Value {
        let sub = name.map(|_| json!({ "id": "100", "expires_at_ms": 1738368000000_i64 }));
        json!({
            "schema_version": 1, "observed_at_ms": 1735689600000_i64,
            "plan": { "state": "known", "family": family, "name": name, "subscription": sub },
            "quota": quota
        })
    }

    #[test]
    fn resolves_cn_and_oversea_usage_urls() {
        for (input, expected) in [
            ("step_plan", CN_USAGE_URL),
            ("https://api.stepfun.com/step_plan/v1", CN_USAGE_URL),
            ("step_plan_oversea", OVERSEA_USAGE_URL),
            ("https://api.stepfun.ai/step_plan/v1", OVERSEA_USAGE_URL),
        ] {
            assert_eq!(usage_url(input), expected);
        }
    }

    #[test]
    fn parses_coding_family_usage() {
        let quota = json!({ "windows": [
            { "id": "weekly", "limited": true, "used_percent": 65.5, "resets_at_ms": 1736294400000_i64 },
            { "id": "five_hour", "limited": true, "used_percent": 12.0, "resets_at_ms": 1735707600000_i64 }
        ]});
        let q = parse_step_plan_usage(&fixture("coding", Some("Step Plan Pro"), quota)).unwrap();
        assert!(q.success && q.credential_message.is_some() && q.tiers.len() == 2);
        assert_eq!(q.plan_name.as_deref(), Some("Step Plan Pro"));
        assert!(q.tiers[0].name == TIER_FIVE_HOUR && q.tiers[0].resets_at.is_some());
        assert!((q.tiers[0].utilization - 12.0).abs() < 1e-9);
        assert!(
            q.tiers[1].name == TIER_WEEKLY_LIMIT && (q.tiers[1].utilization - 65.5).abs() < 1e-9
        );
    }

    #[test]
    fn parses_token_family_usage_with_subscription_and_topup() {
        let quota = json!({ "credit_buckets": [
            { "type": "subscription", "total": "1000000", "remaining": "400000", "used_percent": null, "resets_at_ms": 1738368000000_i64 },
            { "type": "topup", "total": "500000", "remaining": "350000", "used_percent": 30.0, "expires_at_ms": 1740000000000_i64 }
        ]});
        let q = parse_step_plan_usage(&fixture("token", Some("Token Plus"), quota)).unwrap();
        assert!(q.success && q.tiers.len() == 1 && q.tiers[0].name == TIER_CREDITS);
        assert_eq!(q.plan_name.as_deref(), Some("Token Plus"));
        assert!((q.tiers[0].utilization - 60.0).abs() < 1e-9);
        let e = q.extra_usage.expect("topup extra_usage");
        assert!(e.is_enabled && e.monthly_limit == Some(500000.0));
        assert!(e.used_credits == Some(150000.0) && e.utilization == Some(30.0));
    }

    #[test]
    fn parses_none_family_as_no_active_subscription() {
        let body = fixture("none", None, json!({ "reason": "Subscription expired" }));
        let q = parse_step_plan_usage(&body).unwrap();
        assert!(!q.success && q.tiers.is_empty());
        assert_eq!(q.error.as_deref(), Some("Subscription expired"));
    }
}
