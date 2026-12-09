//! Pre-exhaustion protection for native ChatGPT requests in the Codex proxy.
//!
//! Every official response already carries the account's usage in its
//! `x-codex-*` rate-limit headers, so the normal path costs no extra request:
//! the proxy records those headers per account and checks the next request
//! against them. `wham/usage` is queried only when no recent reading exists
//! (first request, after an idle period, or once a window has reset).
//!
//! Protection is best effort: when usage is unknown (no reading yet, expired
//! login, no 5-hour or weekly window) the request goes upstream unchanged. A
//! failed lookup does not erase what is already known, though: usage only grows
//! within a window, so the last reading stands until that window resets. It
//! cannot reserve quota for requests already admitted.

use crate::sync_utils::MutexExt;
use std::{
    collections::HashMap,
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use http::HeaderMap;
use sha2::{Digest, Sha256};

use super::ProxyError;
use crate::{
    services::subscription::{
        query_codex_usage, CredentialStatus, SubscriptionQuota, TIER_FIVE_HOUR, TIER_SEVEN_DAY,
        TIER_WEEKLY_LIMIT,
    },
    settings::CodexQuotaProtection,
};

/// A reading older than this is confirmed again before it can block or admit.
const SNAPSHOT_TTL_SECS: i64 = 300;
/// Bounds the extra latency of a cold-cache lookup; a slow lookup admits.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ACCOUNTS: usize = 256;
/// Reset times of one window may differ by rounding; a later one than this is a
/// new window.
const RESET_JITTER_SECS: i64 = 60;
const FIVE_HOUR_MINUTES: i64 = 300;
const WEEKLY_MINUTES: i64 = 10_080;

const RECOVERY: &str = "已暂停新的官方请求，第三方模型仍可使用。使用率回落到阈值以下或窗口重置后自动恢复（约 5 分钟内重新确认）；可在 CC Switch 设置 → 应用配置 → Codex 调整或关闭官方额度保护。如果额度已经用完、Codex 锁住了发送键，在 CC Switch 的 Codex 页面打开路由或聚合页签右侧的设置，打开「暂停使用官方登录」并重启 Codex。 (Official requests paused; third-party models remain available. Requests resume once usage is below the thresholds or the window resets, rechecked within about 5 minutes. Adjust or disable protection in CC Switch settings. If the quota is already used up and Codex has locked the send button, open the Routing or Aggregation settings on the Codex page in CC Switch, turn on \"Pause the official login\" and restart Codex.)";

#[derive(Debug, Clone, PartialEq)]
struct Window {
    used_percent: f64,
    /// Unix seconds; `None` when upstream did not report a reset time.
    resets_at: Option<i64>,
}

impl Window {
    /// Whether this reading still stands against one that arrived later. Response
    /// headers of concurrent requests arrive out of order, so within one window
    /// the higher usage is the more recent one.
    fn outranks(&self, incoming: &Window) -> bool {
        let same_window = match (self.resets_at, incoming.resets_at) {
            (Some(current), Some(next)) => next <= current + RESET_JITTER_SECS,
            _ => true,
        };
        same_window && self.used_percent > incoming.used_percent
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    five_hour: Option<Window>,
    weekly: Option<Window>,
    observed_at: i64,
    /// Read from a limit of its own that only the requested model draws on.
    model_scoped: bool,
}

impl Snapshot {
    fn empty(now: i64) -> Self {
        Self {
            five_hour: None,
            weekly: None,
            observed_at: now,
            model_scoped: false,
        }
    }

    fn windows(&self) -> impl Iterator<Item = &Window> {
        [&self.five_hour, &self.weekly].into_iter().flatten()
    }

    fn is_fresh(&self, now: i64) -> bool {
        now - self.observed_at < SNAPSHOT_TTL_SECS
            && self
                .windows()
                .all(|window| window.resets_at.is_none_or(|reset| reset > now))
    }

    /// Folds the cached reading into one just taken from response headers. A
    /// missing window says nothing about its usage, so the last value stays; a
    /// reported one is replaced unless the cached value is fresh and higher.
    fn merge_previous(&mut self, previous: &Snapshot) {
        let fresh = previous.is_fresh(self.observed_at);
        let unreset = previous.unreset(self.observed_at);
        let previous = if fresh {
            previous
        } else {
            &Self {
                observed_at: previous.observed_at,
                ..unreset
            }
        };
        let mut kept = false;
        for (window, earlier) in [
            (&mut self.five_hour, &previous.five_hour),
            (&mut self.weekly, &previous.weekly),
        ] {
            let Some(earlier) = earlier else { continue };
            if window
                .as_ref()
                .is_none_or(|next| fresh && earlier.outranks(next))
            {
                *window = Some(earlier.clone());
                kept = true;
            }
        }
        if kept {
            // A kept value must not outlive its own recheck, which can lift a block.
            self.observed_at = self.observed_at.min(previous.observed_at);
        }
    }

    /// What is still known when the recheck fails: windows that have not reset.
    fn unreset(&self, now: i64) -> Self {
        let keep = |window: &Option<Window>| {
            window
                .clone()
                .filter(|window| window.resets_at.is_some_and(|reset| reset > now))
        };
        Self {
            five_hour: keep(&self.five_hour),
            weekly: keep(&self.weekly),
            ..Self::empty(now)
        }
    }

    fn check(&self, config: &CodexQuotaProtection) -> Result<(), ProxyError> {
        let mut reasons = Vec::new();
        for (label, window, threshold) in [
            ("五小时 (5h)", &self.five_hour, config.five_hour_threshold),
            ("每周 (weekly)", &self.weekly, config.weekly_threshold),
        ] {
            let Some(window) = window else { continue };
            if window.used_percent >= f64::from(threshold) {
                let reset = window
                    .resets_at
                    .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
                    .map(|time| time.to_rfc3339())
                    .unwrap_or_else(|| "未知 / unknown".to_string());
                reasons.push(format!(
                    "{label}: {:.2}% ≥ {threshold}%（重置 / reset: {reset}）",
                    window.used_percent
                ));
            }
        }
        if reasons.is_empty() {
            return Ok(());
        }
        Err(ProxyError::CodexQuotaProtection(format!(
            "{}。{RECOVERY}",
            reasons.join("; ")
        )))
    }

    fn from_quota(quota: &SubscriptionQuota, now: i64) -> Self {
        let mut snapshot = Self::empty(now);
        for tier in &quota.tiers {
            let slot = match tier.name.as_str() {
                TIER_FIVE_HOUR => &mut snapshot.five_hour,
                TIER_SEVEN_DAY | TIER_WEEKLY_LIMIT => &mut snapshot.weekly,
                _ => continue,
            };
            if !tier.utilization.is_finite() || tier.utilization < 0.0 {
                continue;
            }
            *slot = Some(Window {
                used_percent: tier.utilization,
                resets_at: tier
                    .resets_at
                    .as_deref()
                    .and_then(|iso| chrono::DateTime::parse_from_rfc3339(iso).ok())
                    .map(|time| time.timestamp()),
            });
        }
        snapshot
    }

    /// Reads `x-<limit>-{primary,secondary}-*` usage headers. `None` when the
    /// response carries no usage headers at all, so the cached reading stays.
    fn from_headers(headers: &HeaderMap, now: i64) -> Option<Self> {
        let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        let active = header("x-codex-active-limit")
            .map(str::trim)
            .filter(|limit| !limit.is_empty() && *limit != "codex");
        for prefix in active.into_iter().chain(["codex"]) {
            let mut reported = false;
            let mut snapshot = Self::empty(now);
            for slot in ["primary", "secondary"] {
                let field = |suffix: &str| header(&format!("x-{prefix}-{slot}-{suffix}"));
                let Some(used) = field("used-percent").and_then(|v| v.trim().parse::<f64>().ok())
                else {
                    continue;
                };
                reported = true;
                if !used.is_finite() || used < 0.0 {
                    continue;
                }
                let target = match field("window-minutes").and_then(|v| v.trim().parse().ok()) {
                    Some(FIVE_HOUR_MINUTES) => &mut snapshot.five_hour,
                    Some(WEEKLY_MINUTES) => &mut snapshot.weekly,
                    _ => continue,
                };
                let resets_at = field("reset-at")
                    .and_then(|v| v.trim().parse::<i64>().ok())
                    .or_else(|| {
                        field("reset-after-seconds")
                            .and_then(|v| v.trim().parse::<i64>().ok())
                            .map(|after| now + after)
                    });
                *target = Some(Window {
                    used_percent: used,
                    resets_at,
                });
            }
            if reported {
                snapshot.model_scoped = prefix != "codex";
                return Some(snapshot);
            }
        }
        None
    }
}

/// Outcome of a `wham/usage` lookup.
enum Lookup {
    Usage(Snapshot),
    LoginExpired,
    Failed,
}

struct CachedSnapshot {
    snapshot: Snapshot,
    revision: u64,
}

struct QuotaCache {
    accounts: Mutex<HashMap<String, CachedSnapshot>>,
    revision: AtomicU64,
    lookup_timeout: Duration,
}

impl Default for QuotaCache {
    fn default() -> Self {
        Self {
            accounts: Mutex::default(),
            revision: AtomicU64::default(),
            lookup_timeout: LOOKUP_TIMEOUT,
        }
    }
}

impl QuotaCache {
    fn next_revision(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::Relaxed)
    }

    fn fresh(&self, key: &str, now: i64) -> Option<Snapshot> {
        let accounts = self.accounts.lock_recover();
        accounts
            .get(key)
            .map(|cached| &cached.snapshot)
            .filter(|snapshot| snapshot.is_fresh(now))
            .cloned()
    }

    /// Records the usage headers of one response. A model with its own limit gets
    /// its own entry, so its reading never replaces the shared one.
    fn store_response(&self, key: &str, model: Option<&str>, snapshot: Snapshot) {
        if !snapshot.model_scoped {
            self.store(key.to_string(), snapshot);
        } else if let Some(model) = model.filter(|_| snapshot.windows().next().is_some()) {
            self.store(model_key(key, model), snapshot);
        }
    }

    fn store(&self, key: String, mut snapshot: Snapshot) {
        let mut accounts = self.accounts.lock_recover();
        if let Some(previous) = accounts.get(&key) {
            snapshot.merge_previous(&previous.snapshot);
        }
        self.insert(&mut accounts, key, snapshot);
    }

    /// Stores a lookup result unless a fresh reading arrived while it was in
    /// flight (response headers or a concurrent lookup); the newer one wins.
    fn store_lookup(
        &self,
        key: String,
        lookup: Lookup,
        config: &CodexQuotaProtection,
        now: i64,
    ) -> Snapshot {
        let mut accounts = self.accounts.lock_recover();
        let previous = accounts.get(&key).map(|cached| &cached.snapshot);
        if let Some(newer) = previous.filter(|snapshot| snapshot.is_fresh(now)) {
            return newer.clone();
        }
        let known = previous.map_or_else(|| Snapshot::empty(now), |last| last.unreset(now));
        let snapshot = match lookup {
            Lookup::Usage(snapshot) => snapshot,
            // Codex refreshes its login only after upstream answers 401, so this
            // request must pass. Keep the old reading: the refreshed login is then
            // looked up instead of being let through as unknown.
            Lookup::LoginExpired if known.check(config).is_err() => return Snapshot::empty(now),
            // Remember the failure too, so an outage costs one lookup per TTL
            // rather than one per request.
            Lookup::LoginExpired => Snapshot::empty(now),
            Lookup::Failed => known,
        };
        self.insert(&mut accounts, key, snapshot.clone());
        snapshot
    }

    /// Updates the shared quota without replacing newer readings.
    fn store_quota_observation(&self, key: String, mut snapshot: Snapshot, start_revision: u64) {
        if snapshot.five_hour.is_none() && snapshot.weekly.is_none() {
            return;
        }
        let mut accounts = self.accounts.lock_recover();
        if let Some(cached) = accounts.get(&key) {
            if cached.revision > start_revision {
                return;
            }
            let previous = &cached.snapshot;
            if previous.is_fresh(snapshot.observed_at)
                && ((snapshot.five_hour.is_none() && previous.five_hour.is_some())
                    || (snapshot.weekly.is_none() && previous.weekly.is_some()))
            {
                snapshot.five_hour = snapshot.five_hour.or_else(|| previous.five_hour.clone());
                snapshot.weekly = snapshot.weekly.or_else(|| previous.weekly.clone());
                // A partial refresh must not extend the lifetime of an older window.
                snapshot.observed_at = previous.observed_at.min(snapshot.observed_at);
            }
        }
        self.insert(&mut accounts, key, snapshot);
    }

    fn insert(
        &self,
        accounts: &mut HashMap<String, CachedSnapshot>,
        key: String,
        snapshot: Snapshot,
    ) {
        if accounts.len() >= MAX_ACCOUNTS && !accounts.contains_key(&key) {
            let oldest = accounts
                .iter()
                .min_by_key(|(_, cached)| cached.snapshot.observed_at)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                accounts.remove(&oldest);
            }
        }
        let revision = self.next_revision();
        accounts.insert(key, CachedSnapshot { snapshot, revision });
    }

    async fn admit_with<F, Q>(
        &self,
        key: String,
        model: Option<&str>,
        config: &CodexQuotaProtection,
        now: i64,
        query: Q,
    ) -> Result<(), ProxyError>
    where
        F: Future<Output = Result<SubscriptionQuota, String>>,
        Q: FnOnce() -> F,
    {
        if !config.enabled || config.validate().is_err() {
            return Ok(());
        }
        // A model with its own limit is judged by that limit while it is known.
        let known = model
            .and_then(|model| self.fresh(&model_key(&key, model), now))
            .or_else(|| self.fresh(&key, now));
        let snapshot = match known {
            Some(snapshot) => snapshot,
            None => {
                let lookup = match tokio::time::timeout(self.lookup_timeout, query()).await {
                    Ok(Ok(quota)) if quota.success => {
                        Lookup::Usage(Snapshot::from_quota(&quota, now))
                    }
                    Ok(Ok(quota))
                        if matches!(quota.credential_status, CredentialStatus::Expired) =>
                    {
                        Lookup::LoginExpired
                    }
                    _ => Lookup::Failed,
                };
                // The error text may carry an upstream body, so only its kind is logged.
                match &lookup {
                    Lookup::Usage(_) => {}
                    Lookup::LoginExpired => {
                        log::warn!("[CodexQuota] 额度查询被拒绝（HTTP 401/403），本次请求放行")
                    }
                    Lookup::Failed => {
                        log::warn!("[CodexQuota] 额度查询失败或超时，沿用上次读数（没有或窗口已重置则放行）")
                    }
                }
                self.store_lookup(key, lookup, config, now)
            }
        };
        let result = snapshot.check(config);
        if result.is_err() {
            let used = |window: &Option<Window>| {
                window
                    .as_ref()
                    .map_or_else(|| "-".to_string(), |w| format!("{:.2}%", w.used_percent))
            };
            log::warn!(
                "[CodexQuota] 已达阈值，暂停官方请求: model={}, 5h={} (阈值 {}%), weekly={} (阈值 {}%)",
                model.unwrap_or("-"),
                used(&snapshot.five_hour),
                config.five_hour_threshold,
                used(&snapshot.weekly),
                config.weekly_threshold
            );
        }
        result
    }
}

/// Uses the JWT owner plus workspace when available so token refresh and
/// duplicate cards share one reading. The key only identifies the cache entry.
fn account_key(token: &str, account_id: Option<&str>) -> String {
    let claims = token
        .split('.')
        .nth(1)
        .and_then(|part| URL_SAFE_NO_PAD.decode(part).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let owner = claims
        .as_ref()
        .and_then(|claims| claims.get("sub"))
        .and_then(|v| v.as_str());
    let mut hash = Sha256::new();
    hash.update(owner.unwrap_or(token).as_bytes());
    hash.update([0]);
    hash.update(account_id.unwrap_or("").as_bytes());
    format!("{:x}", hash.finalize())
}

/// Cache entry of a model that reports a limit of its own.
fn model_key(account_key: &str, model: &str) -> String {
    format!("{account_key}/{}", model.to_ascii_lowercase())
}

fn request_account_key(token: &str, request_headers: &HeaderMap) -> String {
    let account_id = request_headers
        .get("chatgpt-account-id")
        .and_then(|value| value.to_str().ok());
    account_key(token, account_id)
}

fn cache() -> &'static QuotaCache {
    static CACHE: OnceLock<QuotaCache> = OnceLock::new();
    CACHE.get_or_init(QuotaCache::default)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

/// Codex's approval reviewer. OpenAI made auto-review free for ChatGPT
/// sign-ins on 2026-10-06 and it no longer draws on the plan's usage, so pausing
/// official requests must not pause it: otherwise every sandbox escalation fails
/// with 403 while the visible conversation is still below the cap.
pub(crate) const AUTO_REVIEW_MODEL: &str = "codex-auto-review";

/// Whether the request is Codex's free approval reviewer.
pub(crate) fn is_auto_review_model(request_model: Option<&str>) -> bool {
    request_model.is_some_and(|model| model.eq_ignore_ascii_case(AUTO_REVIEW_MODEL))
}

/// Rejects the request when the account's latest usage reaches a threshold.
pub(crate) async fn admit(
    token: &str,
    request_headers: &HeaderMap,
    request_model: Option<&str>,
) -> Result<(), ProxyError> {
    // Free for ChatGPT sign-ins, so it is exempt even while official requests are paused.
    if is_auto_review_model(request_model) {
        return Ok(());
    }
    let config = crate::settings::get_settings().codex_quota_protection;
    let account_id = request_headers
        .get("chatgpt-account-id")
        .and_then(|value| value.to_str().ok());
    cache()
        .admit_with(
            account_key(token, account_id),
            request_model,
            &config,
            now_unix(),
            || async {
                query_codex_usage(token, account_id, "codex", "ChatGPT login needs refreshing")
                    .await
                    .map_err(String::from)
            },
        )
        .await
}

/// Records the usage headers of an official response (success or error).
pub(crate) fn observe_response(
    token: &str,
    request_headers: &HeaderMap,
    request_model: Option<&str>,
    response: &HeaderMap,
) {
    if !crate::settings::get_settings()
        .codex_quota_protection
        .enabled
    {
        return;
    }
    if let Some(snapshot) = Snapshot::from_headers(response, now_unix()) {
        cache().store_response(
            &request_account_key(token, request_headers),
            request_model,
            snapshot,
        );
    }
}

/// Orders refreshes and cache writes even when they occur in the same second.
pub(crate) fn begin_quota_refresh() -> u64 {
    cache().next_revision()
}

/// Syncs a successful shared `wham/usage` reading from a UI or tray refresh.
pub(crate) fn observe_quota(
    token: &str,
    account_id: Option<&str>,
    quota: &SubscriptionQuota,
    start_revision: u64,
) {
    if !quota.success
        || !crate::settings::get_settings()
            .codex_quota_protection
            .enabled
    {
        return;
    }
    let snapshot = Snapshot::from_quota(quota, now_unix());
    cache().store_quota_observation(account_key(token, account_id), snapshot, start_revision);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::subscription::QuotaTier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const NOW: i64 = 1_793_617_110;

    fn enabled() -> CodexQuotaProtection {
        CodexQuotaProtection {
            enabled: true,
            ..Default::default()
        }
    }

    fn quota(five_hour: Option<f64>, weekly: Option<f64>) -> SubscriptionQuota {
        let mut quota = SubscriptionQuota::not_found("codex");
        quota.success = true;
        quota.credential_status = CredentialStatus::Valid;
        quota.tiers = [(TIER_FIVE_HOUR, five_hour), (TIER_SEVEN_DAY, weekly)]
            .into_iter()
            .filter_map(|(name, used)| {
                used.map(|utilization| QuotaTier {
                    name: name.to_string(),
                    utilization,
                    resets_at: Some("2026-11-05T09:28:09Z".to_string()),
                    used_value_usd: None,
                    max_value_usd: None,
                })
            })
            .collect();
        quota
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        headers
    }

    fn window(used_percent: f64, resets_at: Option<i64>) -> Option<Window> {
        Some(Window {
            used_percent,
            resets_at,
        })
    }

    #[test]
    fn auto_review_is_exempt_from_quota_protection() {
        assert!(is_auto_review_model(Some("codex-auto-review")));
        assert!(is_auto_review_model(Some("Codex-Auto-Review")));
        assert!(!is_auto_review_model(Some("gpt-6.2-sol")));
        assert!(!is_auto_review_model(None));
    }

    #[test]
    fn defaults_are_on_and_saved_thresholds_validate() {
        let defaults: CodexQuotaProtection = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults, CodexQuotaProtection::default());
        assert!(defaults.enabled);
        assert_eq!(
            (defaults.five_hour_threshold, defaults.weekly_threshold),
            (95, 98)
        );
        for value in [0, 100, 255] {
            assert!(CodexQuotaProtection {
                five_hour_threshold: value,
                ..defaults.clone()
            }
            .validate()
            .is_err());
            assert!(CodexQuotaProtection {
                weekly_threshold: value,
                ..defaults.clone()
            }
            .validate()
            .is_err());
        }
        assert!(
            serde_json::from_str::<CodexQuotaProtection>(r#"{"fiveHourThreshold":95.5}"#).is_err()
        );
    }

    #[test]
    fn reads_usage_headers_captured_from_a_pro_account() {
        // Captured 2026-11-02 from chatgpt.com/backend-api/codex/responses.
        let captured = headers(&[
            ("x-codex-active-limit", "premium"),
            ("x-codex-plan-type", "pro"),
            ("x-codex-primary-used-percent", "22"),
            ("x-codex-secondary-used-percent", "0"),
            ("x-codex-primary-window-minutes", "10080"),
            ("x-codex-secondary-window-minutes", "0"),
            ("x-codex-primary-reset-after-seconds", "160180"),
            ("x-codex-secondary-reset-after-seconds", "0"),
            ("x-codex-primary-reset-at", "1793777289"),
            ("x-codex-secondary-reset-at", ""),
        ]);
        assert_eq!(
            Snapshot::from_headers(&captured, NOW),
            Some(Snapshot {
                five_hour: None,
                weekly: window(22.0, Some(1_793_777_289)),
                ..Snapshot::empty(NOW)
            })
        );
    }

    #[test]
    fn maps_both_windows_and_prefers_the_active_limit_prefix() {
        let both = headers(&[
            ("x-codex-primary-used-percent", "96.5"),
            ("x-codex-primary-window-minutes", "300"),
            ("x-codex-primary-reset-after-seconds", "600"),
            ("x-codex-secondary-used-percent", "40"),
            ("x-codex-secondary-window-minutes", "10080"),
        ]);
        let snapshot = Snapshot::from_headers(&both, NOW).unwrap();
        assert_eq!(snapshot.five_hour, window(96.5, Some(NOW + 600)));
        assert_eq!(snapshot.weekly, window(40.0, None));

        let named = headers(&[
            ("x-codex-active-limit", "premium"),
            ("x-premium-primary-used-percent", "97"),
            ("x-premium-primary-window-minutes", "300"),
            ("x-codex-primary-used-percent", "10"),
            ("x-codex-primary-window-minutes", "300"),
        ]);
        assert_eq!(
            Snapshot::from_headers(&named, NOW).unwrap().five_hour,
            window(97.0, None)
        );
    }

    #[test]
    fn responses_without_usage_headers_keep_the_cached_reading() {
        assert_eq!(Snapshot::from_headers(&HeaderMap::new(), NOW), None);
        // A monthly-only account still reports usage, just no protected window.
        let monthly = headers(&[
            ("x-codex-primary-used-percent", "3"),
            ("x-codex-primary-window-minutes", "43200"),
        ]);
        assert_eq!(
            Snapshot::from_headers(&monthly, NOW),
            Some(Snapshot::empty(NOW))
        );
        let garbage = headers(&[
            ("x-codex-primary-used-percent", "NaN"),
            ("x-codex-primary-window-minutes", "300"),
        ]);
        assert_eq!(
            Snapshot::from_headers(&garbage, NOW),
            Some(Snapshot::empty(NOW))
        );
    }

    #[test]
    fn either_window_blocks_at_the_exact_threshold() {
        let config = enabled();
        let snapshot = |five_hour, weekly| Snapshot {
            five_hour: window(five_hour, None),
            weekly: window(weekly, None),
            ..Snapshot::empty(NOW)
        };
        assert!(snapshot(94.99, 97.99).check(&config).is_ok());
        assert!(snapshot(95.0, 10.0).check(&config).is_err());
        assert!(snapshot(0.0, 98.0).check(&config).is_err());
        let custom = CodexQuotaProtection {
            five_hour_threshold: 90,
            ..enabled()
        };
        assert!(snapshot(91.0, 0.0).check(&custom).is_err());
        assert!(Snapshot::empty(NOW).check(&config).is_ok());
    }

    #[test]
    fn snapshots_expire_after_ttl_or_a_window_reset() {
        let snapshot = Snapshot {
            five_hour: window(99.0, Some(NOW + 60)),
            ..Snapshot::empty(NOW)
        };
        assert!(snapshot.is_fresh(NOW + 59));
        assert!(!snapshot.is_fresh(NOW + 60));
        assert!(!Snapshot::empty(NOW).is_fresh(NOW + SNAPSHOT_TTL_SECS));
    }

    #[tokio::test]
    async fn disabled_never_queries() {
        let cache = QuotaCache::default();
        let disabled = CodexQuotaProtection {
            enabled: false,
            ..CodexQuotaProtection::default()
        };
        assert!(cache
            .admit_with("a".into(), None, &disabled, NOW, || async {
                panic!("must not query")
            })
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn fresh_header_readings_decide_without_querying() {
        let cache = QuotaCache::default();
        let config = enabled();
        let no_query = || async { panic!("must not query") };
        cache.store(
            "a".into(),
            Snapshot {
                five_hour: window(50.0, None),
                ..Snapshot::empty(NOW)
            },
        );
        assert!(cache
            .admit_with("a".into(), None, &config, NOW + 10, no_query)
            .await
            .is_ok());
        cache.store(
            "a".into(),
            Snapshot {
                five_hour: window(95.0, None),
                ..Snapshot::empty(NOW)
            },
        );
        assert!(matches!(
            cache
                .admit_with("a".into(), None, &config, NOW + 10, no_query)
                .await,
            Err(ProxyError::CodexQuotaProtection(_))
        ));
        // Raising the threshold applies to the next request immediately.
        let raised = CodexQuotaProtection {
            five_hour_threshold: 99,
            ..enabled()
        };
        assert!(cache
            .admit_with("a".into(), None, &raised, NOW + 10, no_query)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn stale_readings_are_confirmed_once_then_cached() {
        let cache = QuotaCache::default();
        let config = enabled();
        let queries = AtomicUsize::new(0);
        cache.store(
            "a".into(),
            Snapshot {
                five_hour: window(99.0, None),
                ..Snapshot::empty(NOW - SNAPSHOT_TTL_SECS)
            },
        );
        for _ in 0..3 {
            assert!(cache
                .admit_with("a".into(), None, &config, NOW, || async {
                    queries.fetch_add(1, Ordering::SeqCst);
                    Ok(quota(Some(10.0), Some(10.0)))
                })
                .await
                .is_ok());
        }
        assert_eq!(queries.load(Ordering::SeqCst), 1);
        assert!(cache
            .admit_with("b".into(), None, &config, NOW, || async {
                Ok(quota(None, Some(98.0)))
            })
            .await
            .is_err());
    }

    #[tokio::test]
    async fn unknown_usage_admits_and_backs_off() {
        let cache = QuotaCache::default();
        let config = enabled();
        let queries = AtomicUsize::new(0);
        let expired = SubscriptionQuota::error(
            "codex",
            CredentialStatus::Expired,
            "secret-token-in-upstream-message".to_string(),
        );
        let mut monthly = quota(None, None);
        monthly.tiers.push(QuotaTier {
            name: "30_day".to_string(),
            utilization: 99.0,
            resets_at: None,
            used_value_usd: None,
            max_value_usd: None,
        });
        let outcomes: Vec<Result<SubscriptionQuota, String>> = vec![
            Err("secret-token-in-network-error".to_string()),
            Ok(expired),
            Ok(monthly),
            Ok(quota(None, None)),
        ];
        for (index, outcome) in outcomes.into_iter().enumerate() {
            let key = format!("account-{index}");
            for _ in 0..2 {
                let outcome = outcome.clone();
                assert!(cache
                    .admit_with(key.clone(), None, &config, NOW, || async {
                        queries.fetch_add(1, Ordering::SeqCst);
                        outcome
                    })
                    .await
                    .is_ok());
            }
        }
        assert_eq!(queries.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn a_lookup_never_overwrites_a_reading_recorded_while_it_was_in_flight() {
        let cache = QuotaCache::default();
        let config = enabled();
        let blocked = Snapshot {
            five_hour: window(95.0, None),
            ..Snapshot::empty(NOW + 1)
        };
        // Another request's response headers land before this lookup fails.
        let result = cache
            .admit_with("a".into(), None, &config, NOW, || async {
                cache.store("a".into(), blocked.clone());
                Err("timeout".to_string())
            })
            .await;
        assert!(matches!(result, Err(ProxyError::CodexQuotaProtection(_))));
        assert!(cache
            .admit_with("a".into(), None, &config, NOW + 2, || async {
                panic!("must not query")
            })
            .await
            .is_err());
    }

    #[tokio::test]
    async fn slow_lookups_admit_after_the_timeout() {
        let cache = QuotaCache {
            lookup_timeout: Duration::from_millis(10),
            ..Default::default()
        };
        assert!(cache
            .admit_with("a".into(), None, &enabled(), NOW, || async {
                std::future::pending::<Result<SubscriptionQuota, String>>().await
            })
            .await
            .is_ok());
    }

    #[test]
    fn renewed_bearers_share_owner_entry_but_workspace_and_owner_are_isolated() {
        let token = |owner, generation| {
            format!(
                "header.{}.{}",
                URL_SAFE_NO_PAD.encode(format!(r#"{{"sub":"{owner}"}}"#)),
                generation
            )
        };
        assert_eq!(
            account_key(&token("a", 1), Some("workspace")),
            account_key(&token("a", 2), Some("workspace"))
        );
        assert_ne!(
            account_key(&token("a", 1), Some("workspace")),
            account_key(&token("b", 1), Some("workspace"))
        );
        assert_ne!(
            account_key(&token("a", 1), Some("workspace")),
            account_key(&token("a", 1), Some("other"))
        );
        assert_ne!(account_key("opaque-a", None), account_key("opaque-b", None));
    }

    #[test]
    fn cache_evicts_the_oldest_account_when_full() {
        let cache = QuotaCache::default();
        for index in 0..MAX_ACCOUNTS {
            cache.store(format!("{index}"), Snapshot::empty(NOW + index as i64));
        }
        cache.store("new".into(), Snapshot::empty(NOW + 1_000));
        let accounts = cache.accounts.lock().unwrap();
        assert_eq!(accounts.len(), MAX_ACCOUNTS);
        assert!(!accounts.contains_key("0"));
        assert!(accounts.contains_key("new"));
    }

    #[tokio::test]
    async fn quota_refresh_clears_cached_block_without_waiting_for_ttl() {
        let cache = QuotaCache::default();
        let config = enabled();
        let no_query = || async { panic!("must not query") };

        // Account hits the 5h threshold and is blocked.
        cache.store(
            "a".into(),
            Snapshot {
                five_hour: window(95.0, Some(NOW + 3_600)),
                weekly: window(20.0, None),
                ..Snapshot::empty(NOW)
            },
        );
        assert!(matches!(
            cache
                .admit_with("a".into(), None, &config, NOW + 5, no_query)
                .await,
            Err(ProxyError::CodexQuotaProtection(_))
        ));

        // User applies a web reset card and refreshes quota before the 5m TTL expires.
        let start_revision = cache.next_revision();
        let refreshed = Snapshot::from_quota(&quota(Some(0.0), Some(20.0)), NOW + 11);
        cache.store_quota_observation("a".into(), refreshed, start_revision);

        assert!(cache
            .admit_with("a".into(), None, &config, NOW + 12, no_query)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn quota_refresh_preserves_newer_response_reading_and_applies_higher_usage() {
        let cache = QuotaCache::default();
        let config = enabled();
        let no_query = || async { panic!("must not query") };

        // A response header arrives in the same second the slower refresh started.
        let start_revision = cache.next_revision();
        cache.store(
            "a".into(),
            Snapshot {
                five_hour: window(96.0, None),
                ..Snapshot::empty(NOW)
            },
        );
        let stale_refresh = Snapshot::from_quota(&quota(Some(80.0), None), NOW + 2);
        cache.store_quota_observation("a".into(), stale_refresh, start_revision);
        assert!(matches!(
            cache
                .admit_with("a".into(), None, &config, NOW + 3, no_query)
                .await,
            Err(ProxyError::CodexQuotaProtection(_))
        ));

        // A refresh started after the last reading that observes threshold usage blocks immediately.
        cache.store(
            "b".into(),
            Snapshot {
                five_hour: window(50.0, None),
                ..Snapshot::empty(NOW)
            },
        );
        let start_revision = cache.next_revision();
        let over_limit = Snapshot::from_quota(&quota(Some(96.0), None), NOW + 6);
        cache.store_quota_observation("b".into(), over_limit, start_revision);
        assert!(matches!(
            cache
                .admit_with("b".into(), None, &config, NOW + 7, no_query)
                .await,
            Err(ProxyError::CodexQuotaProtection(_))
        ));
    }

    #[test]
    fn partial_quota_refresh_keeps_the_other_window_and_its_expiry() {
        let cache = QuotaCache::default();
        cache.store(
            "a".into(),
            Snapshot {
                five_hour: window(95.0, None),
                weekly: window(98.0, Some(NOW + 3_600)),
                ..Snapshot::empty(NOW)
            },
        );
        let start_revision = cache.next_revision();
        let refreshed = Snapshot::from_quota(&quota(Some(0.0), None), NOW + 10);
        cache.store_quota_observation("a".into(), refreshed, start_revision);

        let cached = cache.fresh("a", NOW + 10).unwrap();
        assert_eq!(cached.five_hour.as_ref().unwrap().used_percent, 0.0);
        assert_eq!(cached.weekly, window(98.0, Some(NOW + 3_600)));
        assert!(cached.check(&enabled()).is_err());
        assert!(cache.fresh("a", NOW + SNAPSHOT_TTL_SECS).is_none());
    }

    async fn admitted(cache: &QuotaCache, model: &str, now: i64) -> bool {
        cache
            .admit_with("a".into(), Some(model), &enabled(), now, || async {
                panic!("must not query")
            })
            .await
            .is_ok()
    }

    fn reading(five_hour: Option<Window>, weekly: Option<Window>, now: i64) -> Snapshot {
        Snapshot {
            five_hour,
            weekly,
            ..Snapshot::empty(now)
        }
    }

    /// Reading of a model that reports a limit of its own.
    fn model_reading(used: &str, window_minutes: &str, now: i64) -> Snapshot {
        Snapshot::from_headers(
            &headers(&[
                ("x-codex-active-limit", "codex-bengalfox"),
                ("x-codex-bengalfox-primary-used-percent", used),
                ("x-codex-bengalfox-primary-window-minutes", window_minutes),
            ]),
            now,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn late_lower_response_readings_neither_lift_nor_prolong_a_block() {
        let cache = QuotaCache::default();
        let reset = Some(NOW + 3_600);
        cache.store_response("a", None, reading(window(98.0, reset), None, NOW));
        // Requests sent before the threshold was reached answer late; one omits the window.
        for (at, five_hour) in [
            (NOW + 10, window(97.0, Some(NOW + 3_601))),
            (NOW + 200, window(96.0, reset)),
            (NOW + 210, None),
        ] {
            cache.store_response("a", None, reading(five_hour, None, at));
            assert!(!admitted(&cache, "gpt-6.2-sol", at).await);
        }
        // The recheck stays due five minutes after the reading that was kept, and
        // a lower lookup result (a reset card, say) is accepted.
        assert!(cache.fresh("a", NOW + SNAPSHOT_TTL_SECS).is_none());
        assert!(cache
            .admit_with(
                "a".into(),
                None,
                &enabled(),
                NOW + SNAPSHOT_TTL_SECS,
                || async { Ok(quota(Some(3.0), None)) }
            )
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn a_response_from_a_new_window_replaces_the_old_reading() {
        let cache = QuotaCache::default();
        cache.store_response("a", None, reading(window(98.0, Some(NOW + 60)), None, NOW));
        let next = window(1.0, Some(NOW + 18_000));
        cache.store_response("a", None, reading(next.clone(), None, NOW + 5));
        assert_eq!(cache.fresh("a", NOW + 5).unwrap().five_hour, next);
        assert!(admitted(&cache, "gpt-6.2-sol", NOW + 5).await);
    }

    #[tokio::test]
    async fn a_response_without_windows_does_not_replace_an_expired_block() {
        let cache = QuotaCache::default();
        let blocked = window(98.0, Some(NOW + 3_600));
        cache.store_response("a", None, reading(blocked, None, NOW));
        let later = NOW + SNAPSHOT_TTL_SECS + 10;
        cache.store_response("a", None, Snapshot::empty(later));
        // Still unconfirmed, so the next request looks usage up.
        assert!(cache.fresh("a", later).is_none());
        assert!(cache
            .admit_with("a".into(), None, &enabled(), later, || async {
                Ok(quota(Some(98.0), None))
            })
            .await
            .is_err());
    }

    #[tokio::test]
    async fn failed_rechecks_keep_a_block_until_the_window_resets() {
        let cache = QuotaCache {
            lookup_timeout: Duration::from_millis(10),
            ..Default::default()
        };
        let config = enabled();
        let reset = NOW + 3 * SNAPSHOT_TTL_SECS;
        cache.store_response("a", None, reading(window(98.0, Some(reset)), None, NOW));

        let first = NOW + SNAPSHOT_TTL_SECS;
        assert!(cache
            .admit_with("a".into(), None, &config, first, || async {
                Err("network".to_string())
            })
            .await
            .is_err());
        // The failure is remembered for one TTL.
        assert!(!admitted(&cache, "gpt-6.2-sol", first + 10).await);
        let second = first + SNAPSHOT_TTL_SECS;
        assert!(cache
            .admit_with("a".into(), None, &config, second, || async {
                std::future::pending::<Result<SubscriptionQuota, String>>().await
            })
            .await
            .is_err());
        assert!(cache
            .admit_with("a".into(), None, &config, reset, || async {
                Err("network".to_string())
            })
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn an_expired_login_passes_but_the_refreshed_one_is_checked_again() {
        let cache = QuotaCache::default();
        let config = enabled();
        let blocked = window(98.0, Some(NOW + 3_600));
        cache.store_response("a", None, reading(blocked, None, NOW));
        let later = NOW + SNAPSHOT_TTL_SECS;
        assert!(cache
            .admit_with("a".into(), None, &config, later, || async {
                Ok(SubscriptionQuota::error(
                    "codex",
                    CredentialStatus::Expired,
                    "expired".to_string(),
                ))
            })
            .await
            .is_ok());
        assert!(cache
            .admit_with("a".into(), None, &config, later + 1, || async {
                Ok(quota(Some(98.0), None))
            })
            .await
            .is_err());
    }

    #[tokio::test]
    async fn a_model_specific_limit_only_decides_for_that_model() {
        let cache = QuotaCache::default();
        let shared = reading(window(98.0, Some(NOW + 3_600)), None, NOW);
        cache.store_response("a", Some("gpt-6.2-sol"), shared.clone());
        cache.store_response("a", Some("GPT-Spark"), model_reading("10", "300", NOW + 1));
        assert_eq!(cache.fresh("a", NOW + 1), Some(shared));
        assert!(!admitted(&cache, "gpt-6.2-sol", NOW + 1).await);
        assert!(admitted(&cache, "gpt-spark", NOW + 1).await);

        // Without a protected window the model's own limit decides nothing.
        cache.store_response("a", Some("other"), model_reading("10", "43200", NOW + 1));
        assert!(!admitted(&cache, "other", NOW + 1).await);

        // A shared refresh leaves the model's own limit in force.
        cache.store_response("a", Some("gpt-spark"), model_reading("95", "300", NOW + 2));
        let start_revision = cache.next_revision();
        let refreshed = Snapshot::from_quota(&quota(Some(0.0), Some(1.0)), NOW + 10);
        cache.store_quota_observation("a".into(), refreshed, start_revision);
        assert!(admitted(&cache, "gpt-6.2-sol", NOW + 10).await);
        assert!(!admitted(&cache, "gpt-spark", NOW + 10).await);
    }
}
