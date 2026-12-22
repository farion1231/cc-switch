//! 托盘展示用的用量缓存（进程内、写穿式）。
//!
//! 各 usage 查询命令成功时写入；系统托盘构建菜单时读取。不持久化，
//! 进程重启即空，由下一次自动查询或托盘悬停触发的刷新重新填充。

use std::collections::HashMap;
use std::sync::RwLock;

use crate::app_config::AppType;
use crate::provider::UsageResult;
use crate::services::subscription::SubscriptionQuota;

#[derive(Default)]
pub struct UsageCache {
    subscription: RwLock<HashMap<AppType, SubscriptionQuota>>,
    codex_oauth: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 绑了账号的 Claude 官方卡，按授权中心的账号 id 存（和 Codex 托管账号一样不进应用级缓存）
    claude_account: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 授权中心的 xAI 账号（绑了账号的 Grok 官方卡），按账号 id 存
    xai_account: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 授权中心的 Antigravity 账号，按账号 id 存（托盘逐个账号显示额度）
    agy_account: RwLock<HashMap<String, SubscriptionQuota>>,
    /// 脚本型用量结果与写入时间戳（Unix 毫秒），供托盘面板固定时间进度基点
    script: RwLock<HashMap<(AppType, String), (UsageResult, i64)>>,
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

    /// 用磁盘上的成功历史快照回填托盘缓存：仅在缓存为空，或磁盘快照严格更新于已有记录时写入，
    /// 不覆盖更新的实时结果或较新的实时失败，也避免重复读盘反复触发托盘重建。
    pub fn put_agy_account_snapshot(&self, account_id: String, quota: SubscriptionQuota) -> bool {
        if !quota.success {
            return false;
        }
        let Ok(mut w) = self.agy_account.write() else {
            return false;
        };
        let should_write = match w.get(&account_id) {
            None => true,
            Some(existing) => match (quota.queried_at, existing.queried_at) {
                (Some(new_ts), Some(old_ts)) => new_ts > old_ts,
                (Some(_), None) => existing.success,
                _ => false,
            },
        };
        if !should_write {
            return false;
        }
        w.insert(account_id, quota);
        true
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

    pub fn put_script(&self, app_type: AppType, provider_id: String, result: UsageResult) {
        if let Ok(mut w) = self.script.write() {
            w.insert(
                (app_type, provider_id),
                (result, chrono::Utc::now().timestamp_millis()),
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
                .map(|(result, ts)| f(result, *ts))
        })
    }

    pub fn invalidate_script(&self, app_type: &AppType, provider_id: &str) {
        // 热路径会对每个禁用脚本的 provider 在托盘重建时调用一次：先走读锁
        // `contains_key` 快速放行"本来就不在缓存里"的常见情况，避免无谓的写锁升级。
        let key = (app_type.clone(), provider_id.to_string());
        if !self.script.read().is_ok_and(|r| r.contains_key(&key)) {
            return;
        }
        if let Ok(mut w) = self.script.write() {
            w.remove(&key);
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
        if let Ok(mut subscriptions) = self.subscription.write() {
            subscriptions.clear();
        }
        if let Ok(mut scripts) = self.script.write() {
            scripts.clear();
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
    }

    #[test]
    fn agy_account_snapshot_seeds_empty_cache_and_respects_newer_entries() {
        let cache = UsageCache::new();
        let mut old_snap = fake_quota();
        old_snap.tool = "agy".to_string();
        old_snap.queried_at = Some(1_000);

        // 1. 失败快照不写缓存
        let failed =
            SubscriptionQuota::error("agy", CredentialStatus::Expired, "expired".to_string());
        assert!(!cache.put_agy_account_snapshot("bob".to_string(), failed));
        assert!(cache.with_agy_account("bob", |q| q.success).is_none());

        // 2. 空缓存（如重启后）写入成功快照并返回 true
        assert!(cache.put_agy_account_snapshot("bob".to_string(), old_snap.clone()));
        assert_eq!(
            cache.with_agy_account("bob", |q| q.queried_at),
            Some(Some(1_000))
        );

        // 3. 相同或更旧的快照不重复写入（返回 false）
        assert!(!cache.put_agy_account_snapshot("bob".to_string(), old_snap.clone()));
        let mut older_snap = old_snap.clone();
        older_snap.queried_at = Some(500);
        assert!(!cache.put_agy_account_snapshot("bob".to_string(), older_snap));
        assert_eq!(
            cache.with_agy_account("bob", |q| q.queried_at),
            Some(Some(1_000))
        );

        // 4. 严格更新的磁盘快照允许更新并返回 true
        let mut newer_snap = old_snap.clone();
        newer_snap.queried_at = Some(2_000);
        assert!(cache.put_agy_account_snapshot("bob".to_string(), newer_snap));
        assert_eq!(
            cache.with_agy_account("bob", |q| q.queried_at),
            Some(Some(2_000))
        );

        // 5. 已有较新的实时失败（如登录过期）或实时 not_found 时，旧快照不得覆盖
        let mut live_expired =
            SubscriptionQuota::error("agy", CredentialStatus::Expired, "expired".to_string());
        live_expired.queried_at = Some(3_000);
        cache.put_agy_account("alice".to_string(), live_expired);
        assert!(!cache.put_agy_account_snapshot("alice".to_string(), old_snap.clone()));
        assert_eq!(cache.with_agy_account("alice", |q| q.success), Some(false));

        // 若之后磁盘落盘了严格更新的成功快照，仍允许刷新缓存
        let mut after_relogin = old_snap.clone();
        after_relogin.queried_at = Some(4_000);
        assert!(cache.put_agy_account_snapshot("alice".to_string(), after_relogin));
        assert_eq!(cache.with_agy_account("alice", |q| q.success), Some(true));

        // 实时 not_found（queried_at = None）同样不被磁盘快照覆盖
        cache.put_agy_account("charlie".to_string(), SubscriptionQuota::not_found("agy"));
        assert!(!cache.put_agy_account_snapshot("charlie".to_string(), old_snap));
        assert_eq!(
            cache.with_agy_account("charlie", |q| q.success),
            Some(false)
        );
    }
}
