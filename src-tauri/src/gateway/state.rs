//! 网关运行时状态：会话亲和、轮询/权重游标和账号并发租约。
//!
//! 目录和策略落 SQLite；这里只保存进程内的、重启后可重算的状态。请求规划读取
//! [`GatewayPlannerState`]，成功后由执行器把亲和与游标写回。

use std::collections::HashMap;
use std::sync::Mutex;

use super::types::{GatewayPlannerState, RouteStage};

#[derive(Debug, Clone, PartialEq, Eq)]
struct AffinityEntry {
    target_id: String,
    expires_at: i64,
}

#[derive(Debug, Default)]
struct RuntimeInner {
    model_affinity: HashMap<String, AffinityEntry>,
    account_affinity: HashMap<String, AffinityEntry>,
    model_cursors: HashMap<String, u64>,
    account_cursors: HashMap<String, u64>,
    active_accounts: HashMap<String, u32>,
}

#[derive(Debug, Default)]
pub struct GatewayRuntime {
    inner: Mutex<RuntimeInner>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl GatewayRuntime {
    pub fn snapshot(&self, group_id: &str, session_id: &str, now: i64) -> GatewayPlannerState {
        let mut inner = lock(&self.inner);
        inner
            .model_affinity
            .retain(|_, entry| entry.expires_at > now);
        inner
            .account_affinity
            .retain(|_, entry| entry.expires_at > now);
        let model_key = format!("{group_id}:{session_id}");
        let account_prefix = format!("{group_id}:");
        GatewayPlannerState {
            model_affinity: inner
                .model_affinity
                .get(&model_key)
                .map(|entry| entry.target_id.clone()),
            account_affinity: inner
                .account_affinity
                .iter()
                .filter(|(key, _)| key.starts_with(&account_prefix))
                .map(|(key, entry)| (key.clone(), entry.target_id.clone()))
                .collect(),
            model_cursor: *inner.model_cursors.get(group_id).unwrap_or(&0),
            account_cursor: *inner.account_cursors.get(group_id).unwrap_or(&0),
            active_accounts: inner.active_accounts.clone(),
        }
    }

    pub fn apply_affinity_updates(&self, updates: &[super::types::GatewayAffinityUpdate]) {
        let mut inner = lock(&self.inner);
        for update in updates {
            let entry = AffinityEntry {
                target_id: update.target_id.clone(),
                expires_at: update.expires_at,
            };
            match update.stage {
                RouteStage::Model => {
                    inner.model_affinity.insert(update.key.clone(), entry);
                }
                RouteStage::Account => {
                    inner.account_affinity.insert(update.key.clone(), entry);
                }
            }
        }
    }

    pub fn advance_cursor(&self, group_id: &str, stage: RouteStage) {
        let mut inner = lock(&self.inner);
        let map = match stage {
            RouteStage::Model => &mut inner.model_cursors,
            RouteStage::Account => &mut inner.account_cursors,
        };
        let cursor = map.entry(group_id.to_string()).or_insert(0);
        *cursor = cursor.wrapping_add(1);
    }

    /// 账号并发租约：满额时返回 `false`，由规划器把该账号排除。
    pub fn try_acquire_account(&self, account_id: &str, limit: u32) -> bool {
        let mut inner = lock(&self.inner);
        let active = inner
            .active_accounts
            .entry(account_id.to_string())
            .or_insert(0);
        if limit > 0 && *active >= limit {
            return false;
        }
        *active += 1;
        true
    }

    pub fn release_account(&self, account_id: &str) {
        let mut inner = lock(&self.inner);
        if let Some(active) = inner.active_accounts.get_mut(account_id) {
            *active = active.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::types::GatewayAffinityUpdate;

    #[test]
    fn affinity_expires_and_is_scoped_to_group_and_session() {
        let runtime = GatewayRuntime::default();
        runtime.apply_affinity_updates(&[GatewayAffinityUpdate {
            stage: RouteStage::Model,
            key: "g:s1".into(),
            target_id: "member-a".into(),
            expires_at: 200,
        }]);
        assert_eq!(
            runtime.snapshot("g", "s1", 100).model_affinity.as_deref(),
            Some("member-a")
        );
        assert_eq!(runtime.snapshot("g", "s2", 100).model_affinity, None);
        assert_eq!(runtime.snapshot("g", "s1", 250).model_affinity, None);
    }

    #[test]
    fn cursor_advances_per_group_and_stage() {
        let runtime = GatewayRuntime::default();
        assert_eq!(runtime.snapshot("g", "s", 1).model_cursor, 0);
        runtime.advance_cursor("g", RouteStage::Model);
        runtime.advance_cursor("g", RouteStage::Model);
        runtime.advance_cursor("g", RouteStage::Account);
        let snapshot = runtime.snapshot("g", "s", 1);
        assert_eq!(snapshot.model_cursor, 2);
        assert_eq!(snapshot.account_cursor, 1);
        assert_eq!(runtime.snapshot("other", "s", 1).model_cursor, 0);
    }

    #[test]
    fn concurrency_lease_is_bounded_and_released() {
        let runtime = GatewayRuntime::default();
        assert!(runtime.try_acquire_account("a", 1));
        assert!(!runtime.try_acquire_account("a", 1));
        runtime.release_account("a");
        assert!(runtime.try_acquire_account("a", 1));
    }
}
