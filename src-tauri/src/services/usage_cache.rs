//! 托盘展示用的用量缓存（进程内、写穿式）。
//!
//! 各 usage 查询命令成功时写入；系统托盘构建菜单时读取。不持久化，
//! 进程重启即空，由下一次自动查询或托盘悬停触发的刷新重新填充。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

use super::qwen_token_plan::{lock_for_publish, usage_binding, Binding, Revision};
use crate::app_config::AppType;
use crate::provider::{Provider, UsageResult};
use crate::services::subscription::SubscriptionQuota;

struct ScriptSnapshot {
    result: UsageResult,
    queried_at: i64,
    binding: Option<Binding>,
}

#[derive(Default)]
pub struct UsageCache {
    pub(crate) qwen: super::qwen_token_plan::Sessions,
    script_sequence: AtomicU64,
    subscription: RwLock<HashMap<AppType, SubscriptionQuota>>,
    codex_oauth: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 绑了账号的 Claude 官方卡，按授权中心的账号 id 存（和 Codex 托管账号一样不进应用级缓存）
    claude_account: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 授权中心的 xAI 账号（绑了账号的 Grok 官方卡），按账号 id 存
    xai_account: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 授权中心的 Antigravity 账号，按账号 id 存（托盘逐个账号显示额度）
    agy_account: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 授权中心的 Kimi 账号（每张 Kimi 官方卡就是一个账号），按账号 id（= 供应商 id）存
    kimi_account: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 脚本型用量结果与写入时间戳（Unix 毫秒），供托盘面板固定时间进度基点
    script: RwLock<HashMap<(AppType, String), ScriptSnapshot>>,
}

impl UsageCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put_subscription(&self, app_type: AppType, quota: SubscriptionQuota) {
        if let Ok(mut w) = self.subscription.write() {
            w.insert(app_type, quota);
        }
    }

    pub fn put_codex_oauth(&self, account_id: String, quota: SubscriptionQuota) {
        if let Ok(mut w) = self.codex_oauth.write() {
            w.insert(account_id, quota);
        }
    }

    /// Managed accounts must never share the CLI's app-wide subscription snapshot.
    pub fn with_codex_oauth<R>(
        &self,
        account_id: &str,
        f: impl FnOnce(&SubscriptionQuota) -> R,
    ) -> Option<R> {
        self.codex_oauth
            .read()
            .ok()
            .and_then(|r| r.get(account_id).map(f))
    }

    pub fn put_claude_account(&self, account_id: String, quota: SubscriptionQuota) {
        if let Ok(mut w) = self.claude_account.write() {
            w.insert(account_id, quota);
        }
    }

    pub fn with_claude_account<R>(
        &self,
        account_id: &str,
        f: impl FnOnce(&SubscriptionQuota) -> R,
    ) -> Option<R> {
        self.claude_account
            .read()
            .ok()
            .and_then(|r| r.get(account_id).map(f))
    }

    pub fn put_xai_account(&self, account_id: String, quota: SubscriptionQuota) {
        if let Ok(mut w) = self.xai_account.write() {
            w.insert(account_id, quota);
        }
    }

    pub fn with_xai_account<R>(
        &self,
        account_id: &str,
        f: impl FnOnce(&SubscriptionQuota) -> R,
    ) -> Option<R> {
        self.xai_account
            .read()
            .ok()
            .and_then(|r| r.get(account_id).map(f))
    }

    pub fn put_agy_account(&self, account_id: String, quota: SubscriptionQuota) {
        if let Ok(mut w) = self.agy_account.write() {
            w.insert(account_id, quota);
        }
    }

    pub fn with_agy_account<R>(
        &self,
        account_id: &str,
        f: impl FnOnce(&SubscriptionQuota) -> R,
    ) -> Option<R> {
        self.agy_account
            .read()
            .ok()
            .and_then(|r| r.get(account_id).map(f))
    }

    pub fn put_kimi_account(&self, account_id: String, quota: SubscriptionQuota) {
        if let Ok(mut w) = self.kimi_account.write() {
            w.insert(account_id, quota);
        }
    }

    pub fn with_kimi_account<R>(
        &self,
        account_id: &str,
        f: impl FnOnce(&SubscriptionQuota) -> R,
    ) -> Option<R> {
        self.kimi_account
            .read()
            .ok()
            .and_then(|r| r.get(account_id).map(f))
    }

    /// 登录或移除 Kimi 账号后调用：重新登录可能落回同一个账号 id、却换了人，旧额度不能再显示。
    pub fn invalidate_kimi_accounts(&self) {
        if let Ok(mut w) = self.kimi_account.write() {
            w.clear();
        }
    }

    // Order emitted results and invalidations even after the last reader
    // drops the weakly held card revision. Compared per card in the bridge.
    pub(super) fn next_script_sequence(&self) -> u64 {
        self.script_sequence.fetch_add(1, Ordering::Relaxed) + 1
    }

    // The row belongs to the read, not a second DB lookup at publication time.
    // Resolve the binding before taking the publication locks (OMP can read .env).
    pub(crate) async fn publish_script(
        &self,
        card: (AppType, String),
        provider: Option<&Provider>,
        revision: Revision<'_>,
        version: u64,
        result: Result<UsageResult, String>,
        notify: impl FnOnce(serde_json::Value),
    ) -> Result<UsageResult, String> {
        let binding = provider.and_then(|p| usage_binding(&card.0, p));
        let publication = lock_for_publish(revision, version).await?;
        let snapshot = result?;
        let mut payload = serde_json::json!({
            "kind": "script",
            "generation": publication.generation.id,
            "sequence": self.next_script_sequence(),
            "appType": card.0.as_str(),
            "providerId": &card.1,
            "data": &snapshot,
        });
        if let Some(reset) = publication.generation.resets.get(&card) {
            payload["resetSequence"] = (*reset).into();
        }
        self.store_script(card, binding, snapshot.clone());
        notify(payload);
        Ok(snapshot)
    }

    pub fn put_script(&self, app_type: AppType, provider_id: String, result: UsageResult) {
        self.put_provider_script(app_type, provider_id, None, result);
    }

    pub(crate) fn put_provider_script(
        &self,
        app_type: AppType,
        provider_id: String,
        provider: Option<&Provider>,
        result: UsageResult,
    ) {
        let binding = provider.and_then(|p| usage_binding(&app_type, p));
        self.store_script((app_type, provider_id), binding, result);
    }

    fn store_script(&self, card: (AppType, String), binding: Option<Binding>, result: UsageResult) {
        if let Ok(mut w) = self.script.write() {
            w.insert(
                card,
                ScriptSnapshot {
                    result,
                    queried_at: chrono::Utc::now().timestamp_millis(),
                    binding,
                },
            );
        }
    }

    /// 以借用形式暴露订阅快照，避免托盘每次重建时深拷贝整个 `SubscriptionQuota`。
    pub fn with_subscription<R>(
        &self,
        app_type: &AppType,
        f: impl FnOnce(&SubscriptionQuota) -> R,
    ) -> Option<R> {
        self.subscription
            .read()
            .ok()
            .and_then(|r| r.get(app_type).map(f))
    }

    /// 以借用形式暴露脚本型用量结果，同上。
    pub fn with_script<R>(
        &self,
        app_type: &AppType,
        provider_id: &str,
        f: impl FnOnce(&UsageResult, i64) -> R,
    ) -> Option<R> {
        self.script.read().ok().and_then(|r| {
            r.get(&(app_type.clone(), provider_id.to_string()))
                .map(|snapshot| f(&snapshot.result, snapshot.queried_at))
        })
    }

    pub(crate) fn with_provider_script<R>(
        &self,
        app: &AppType,
        provider_id: &str,
        provider: &Provider,
        f: impl FnOnce(&UsageResult, i64) -> R,
    ) -> Option<R> {
        let binding = usage_binding(app, provider);
        let scripts = self.script.read().ok()?;
        // Keep the tray's lookup key. The row is only an identity check.
        let snapshot = scripts.get(&(app.clone(), provider_id.to_owned()))?;
        (snapshot.binding == binding).then(|| f(&snapshot.result, snapshot.queried_at))
    }

    pub fn invalidate_script(&self, app_type: &AppType, provider_id: &str) {
        self.remove_script(app_type, provider_id, |_| true);
    }

    // A browser login can be an unsaved preview over an active AccessKey plan.
    // Only a committed provider change may discard that manual snapshot.
    pub(crate) fn invalidate_qwen_browser(&self, app_type: &AppType, provider_id: &str) {
        self.remove_script(app_type, provider_id, |snapshot| {
            matches!(snapshot.binding, Some(Binding::Browser(_)))
        });
    }

    // A disabled tray row can be stale or pending rollback. Only the
    // committed change under the card lock may evict an account-bound quota.
    pub(crate) fn invalidate_unbound_script(&self, app_type: &AppType, provider_id: &str) {
        self.remove_script(app_type, provider_id, |snapshot| snapshot.binding.is_none());
    }

    fn remove_script(
        &self,
        app_type: &AppType,
        provider_id: &str,
        should_remove: impl FnOnce(&ScriptSnapshot) -> bool,
    ) {
        // 热路径会对每个禁用脚本的 provider 在托盘重建时调用一次：先走读锁
        // `contains_key` 快速放行"本来就不在缓存里"的常见情况，避免无谓的写锁升级。
        let key = (app_type.clone(), provider_id.to_string());
        if !self.script.read().is_ok_and(|r| r.contains_key(&key)) {
            return;
        }
        if let Ok(mut w) = self.script.write() {
            if w.get(&key).is_some_and(should_remove) {
                w.remove(&key);
            }
        }
    }

    pub fn invalidate_subscription(&self, app_type: &AppType) {
        if !self
            .subscription
            .read()
            .is_ok_and(|r| r.contains_key(app_type))
        {
            return;
        }
        if let Ok(mut w) = self.subscription.write() {
            w.remove(app_type);
        }
    }

    /// Drop all process-local usage snapshots after a database/provider restore.
    pub fn invalidate_all(&self) {
        {
            let generation = self.qwen.clear();
            self.script
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            crate::usage_events::notify_scripts_invalidated(generation.id);
        }
        if let Ok(mut subscriptions) = self.subscription.write() {
            subscriptions.clear();
        }
        if let Ok(mut accounts) = self.codex_oauth.write() {
            accounts.clear();
        }
        if let Ok(mut accounts) = self.claude_account.write() {
            accounts.clear();
        }
        if let Ok(mut accounts) = self.xai_account.write() {
            accounts.clear();
        }
        if let Ok(mut accounts) = self.agy_account.write() {
            accounts.clear();
        }
        self.invalidate_kimi_accounts();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::subscription::CredentialStatus;

    fn fake_quota() -> SubscriptionQuota {
        SubscriptionQuota {
            tool: "claude".to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: None,
            success: true,
            tiers: vec![],
            extra_usage: None,
            reset_credits: None,
            credits_balance: None,
            plan_name: None,
            error: None,
            queried_at: Some(0),
        }
    }

    fn fake_result() -> UsageResult {
        UsageResult {
            success: true,
            data: None,
            error: None,
        }
    }

    #[test]
    fn subscription_round_trip() {
        let cache = UsageCache::new();
        assert!(cache
            .with_subscription(&AppType::Claude, |q| q.success)
            .is_none());
        cache.put_subscription(AppType::Claude, fake_quota());
        let got = cache
            .with_subscription(&AppType::Claude, |q| q.success)
            .unwrap();
        assert!(got);
        assert!(cache
            .with_subscription(&AppType::Codex, |q| q.success)
            .is_none());
    }

    #[test]
    fn script_round_trip_and_invalidate() {
        let cache = UsageCache::new();
        assert!(cache
            .with_script(&AppType::Codex, "pid", |r, _| r.success)
            .is_none());
        cache.put_script(AppType::Codex, "pid".to_string(), fake_result());
        assert!(cache
            .with_script(&AppType::Codex, "pid", |r, _| r.success)
            .is_some());
        assert!(cache
            .with_script(&AppType::Codex, "pid", |_, ts| ts)
            .is_some_and(|ts| ts > 0));
        cache.invalidate_script(&AppType::Codex, "pid");
        assert!(cache
            .with_script(&AppType::Codex, "pid", |r, _| r.success)
            .is_none());
    }

    #[test]
    fn script_keys_isolated_by_app_type() {
        let cache = UsageCache::new();
        cache.put_script(AppType::Claude, "same".to_string(), fake_result());
        assert!(cache
            .with_script(&AppType::Claude, "same", |r, _| r.success)
            .is_some());
        assert!(cache
            .with_script(&AppType::Codex, "same", |r, _| r.success)
            .is_none());
    }

    #[test]
    fn invalidate_all_clears_all_usage_snapshots() {
        let cache = UsageCache::new();
        cache.put_subscription(AppType::Claude, fake_quota());
        cache.put_codex_oauth("account-1".to_string(), fake_quota());
        cache.put_kimi_account("account-1".to_string(), fake_quota());
        cache.put_script(AppType::Codex, "provider".to_string(), fake_result());

        cache.invalidate_all();

        assert!(cache
            .with_subscription(&AppType::Claude, |quota| quota.success)
            .is_none());
        assert!(cache
            .with_script(&AppType::Codex, "provider", |usage, _| usage.success)
            .is_none());
        assert!(cache
            .with_codex_oauth("account-1", |quota| quota.success)
            .is_none());
        assert!(cache
            .with_kimi_account("account-1", |quota| quota.success)
            .is_none());
    }
}
