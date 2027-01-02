pub mod drivers;
pub mod orchestrator;
pub mod store;
pub mod types;
pub mod worktree;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::{watch, Mutex};

pub use types::*;

struct ManagedProcess {
    info: AdeProcessInfo,
    cancel_tx: watch::Sender<bool>,
}

/// Global runtime state for ADE Teamwork conversations.
/// Thread persistence lives on disk under `<app_config_dir>/ade/threads/`.
/// Round cancellation tokens and per-process OS handles live in memory.
#[derive(Clone, Default)]
pub struct AdeState {
    pub store: Arc<store::AdeStore>,
    rounds: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    processes: Arc<Mutex<HashMap<String, ManagedProcess>>>,
}

impl AdeState {
    pub fn new() -> Self {
        Self {
            store: Arc::new(store::AdeStore::new()),
            rounds: Arc::new(Mutex::new(HashMap::new())),
            processes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn begin_run(&self, thread_id: &str) -> Result<watch::Receiver<bool>, String> {
        let mut guard = self.rounds.lock().await;
        if let Some(existing) = guard.get(thread_id) {
            if !*existing.borrow() {
                return Err("当前协作会话正在运行，请先停止或等待完成".to_string());
            }
        }
        let (tx, rx) = watch::channel(false);
        guard.insert(thread_id.to_string(), tx);
        Ok(rx)
    }

    /// Registers an individual agent process so it can be tracked and cancelled
    /// independently of sibling processes (including same-client multi-provider runs).
    pub async fn register_process(
        &self,
        info: AdeProcessInfo,
        mut round_cancel_rx: watch::Receiver<bool>,
    ) -> watch::Receiver<bool> {
        let (proc_tx, proc_rx) = watch::channel(*round_cancel_rx.borrow());
        let process_id = info.process_id.clone();
        self.processes.lock().await.insert(
            process_id,
            ManagedProcess {
                info,
                cancel_tx: proc_tx.clone(),
            },
        );
        // Forward round-level cancellation to this process without affecting siblings on per-process cancel.
        tokio::spawn(async move {
            loop {
                if *round_cancel_rx.borrow() {
                    let _ = proc_tx.send(true);
                    break;
                }
                tokio::select! {
                    changed = round_cancel_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                    _ = proc_tx.closed() => {
                        break;
                    }
                }
            }
        });
        proc_rx
    }

    pub async fn set_process_pid(&self, process_id: &str, pid: u32) {
        if let Some(entry) = self.processes.lock().await.get_mut(process_id) {
            entry.info.pid = Some(pid);
        }
    }

    pub async fn unregister_process(&self, process_id: &str) {
        self.processes.lock().await.remove(process_id);
    }

    pub async fn cancel_process(&self, process_id: &str) -> bool {
        let guard = self.processes.lock().await;
        if let Some(entry) = guard.get(process_id) {
            let _ = entry.cancel_tx.send(true);
            true
        } else {
            false
        }
    }

    pub async fn list_processes(&self, thread_id: Option<&str>) -> Vec<AdeProcessInfo> {
        let guard = self.processes.lock().await;
        let mut items: Vec<AdeProcessInfo> = guard
            .values()
            .filter(|entry| thread_id.is_none_or(|tid| entry.info.thread_id == tid))
            .map(|entry| entry.info.clone())
            .collect();
        items.sort_by_key(|item| item.started_at);
        items
    }

    pub async fn live_process_ids(&self, thread_id: Option<&str>) -> HashSet<String> {
        self.processes
            .lock()
            .await
            .values()
            .filter(|entry| thread_id.is_none_or(|tid| entry.info.thread_id == tid))
            .map(|entry| entry.info.process_id.clone())
            .collect()
    }

    /// Reconciles persisted `Streaming` messages in a thread against live in-memory processes.
    /// Any message left in `Streaming` after an abnormal restart/crash is marked `Cancelled`.
    pub async fn reconcile_thread(&self, thread: AdeThread) -> Result<AdeThread, String> {
        if !thread
            .messages
            .iter()
            .any(|m| m.status == AdeMessageStatus::Streaming)
        {
            return Ok(thread);
        }
        let live_ids = self.live_process_ids(Some(&thread.id)).await;
        let round_live = self.is_running(&thread.id).await;
        let store = self.store.clone();
        let tid = thread.id.clone();
        let (reconciled, _) = tokio::task::spawn_blocking(move || {
            store.cancel_orphaned_streaming_messages(&tid, &live_ids, round_live)
        })
        .await
        .map_err(|e| format!("修复异常中断的会话状态失败: {e}"))??;
        Ok(reconciled)
    }

    pub async fn cancel_run(&self, thread_id: &str) -> bool {
        let mut cancelled = false;
        if let Some(tx) = self.rounds.lock().await.get(thread_id) {
            let _ = tx.send(true);
            cancelled = true;
        }
        let guard = self.processes.lock().await;
        for entry in guard.values() {
            if entry.info.thread_id == thread_id {
                let _ = entry.cancel_tx.send(true);
                cancelled = true;
            }
        }
        cancelled
    }

    pub async fn finish_run(&self, thread_id: &str) {
        self.rounds.lock().await.remove(thread_id);
    }

    #[allow(dead_code)]
    pub async fn is_running(&self, thread_id: &str) -> bool {
        let guard = self.rounds.lock().await;
        guard.get(thread_id).is_some_and(|tx| !*tx.borrow())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_proc(process_id: &str, provider_id: &str, started_at: i64) -> AdeProcessInfo {
        AdeProcessInfo {
            process_id: process_id.into(),
            pid: None,
            thread_id: "thread-1".into(),
            round_id: "round-1".into(),
            message_id: format!("msg-{process_id}"),
            member_id: format!("claude-{provider_id}"),
            member_name: format!("Claude Code ({provider_id})"),
            app_id: "claude".into(),
            provider_id: provider_id.into(),
            provider_name: provider_id.into(),
            cwd: Some("/tmp/repo".into()),
            started_at,
        }
    }

    #[tokio::test]
    async fn same_client_different_provider_processes_cancel_independently() {
        let state = AdeState::new();
        let round_rx = state.begin_run("thread-1").await.unwrap();

        let rx_a = state
            .register_process(sample_proc("proc-a", "deepseek", 10), round_rx.clone())
            .await;
        let rx_b = state
            .register_process(sample_proc("proc-b", "anthropic", 20), round_rx)
            .await;

        state.set_process_pid("proc-a", 1001).await;
        state.set_process_pid("proc-b", 1002).await;

        let active = state.list_processes(Some("thread-1")).await;
        assert_eq!(active.len(), 2);
        assert_eq!(active[0].process_id, "proc-a");
        assert_eq!(active[0].pid, Some(1001));
        assert_eq!(active[1].process_id, "proc-b");
        assert_eq!(active[1].pid, Some(1002));

        // Cancelling proc-a must NOT cancel sibling proc-b of the same client.
        assert!(state.cancel_process("proc-a").await);
        assert!(*rx_a.borrow());
        assert!(!*rx_b.borrow());

        // Round-level cancel stops remaining sibling process.
        assert!(state.cancel_run("thread-1").await);
        tokio::task::yield_now().await;
        assert!(*rx_b.borrow());

        state.unregister_process("proc-a").await;
        state.unregister_process("proc-b").await;
        state.finish_run("thread-1").await;
        assert!(state.list_processes(Some("thread-1")).await.is_empty());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn reconcile_thread_recovers_orphaned_streaming_messages_while_keeping_live_ones() {
        let _home = crate::test_support::TestHome::new();
        let state = AdeState::new();
        let round_rx = state.begin_run("thread-1").await.unwrap();
        let _rx_live = state
            .register_process(sample_proc("proc-live", "anthropic", 10), round_rx)
            .await;

        let make_msg = |id: &str, proc_id: &str| AdeMessage {
            id: id.into(),
            round_id: "round-1".into(),
            role: AdeMessageRole::Agent,
            content: String::new(),
            thinking: None,
            created_at: 100,
            member_id: Some("m1".into()),
            member_name: Some("Antigravity".into()),
            app_id: Some("agy".into()),
            provider_id: Some("__active__".into()),
            provider_name: Some("Active".into()),
            provider_icon: None,
            is_lead: true,
            phase: Some("dispatch".into()),
            assigned_task: None,
            status: AdeMessageStatus::Streaming,
            activity: Some("Starting Antigravity...".into()),
            logs: vec![],
            worktree: None,
            workspace_dir: None,
            is_temp: false,
            process_id: Some(proc_id.into()),
            pid: Some(14340),
            error: None,
        };

        let thread = AdeThread {
            id: "thread-1".into(),
            title: "Recovered".into(),
            workspace_dir: None,
            git_branch: None,
            worktree_isolation: false,
            skip_permissions: true,
            members: vec![],
            messages: vec![
                make_msg("msg-orphan", "proc-orphan"),
                make_msg("msg-live", "proc-live"),
            ],
            created_at: 100,
            updated_at: 100,
        };
        state.store.save_thread(&thread).unwrap();

        let reconciled = state.reconcile_thread(thread).await.unwrap();
        let orphan = reconciled
            .messages
            .iter()
            .find(|m| m.id == "msg-orphan")
            .unwrap();
        let live = reconciled
            .messages
            .iter()
            .find(|m| m.id == "msg-live")
            .unwrap();
        assert_eq!(orphan.status, AdeMessageStatus::Cancelled);
        assert!(orphan.activity.is_none());
        assert_eq!(live.status, AdeMessageStatus::Streaming);
        assert!(live.activity.is_some());

        // Persisted on disk as well.
        let reloaded = state.store.get_thread("thread-1").unwrap();
        assert_eq!(reloaded.messages[0].status, AdeMessageStatus::Cancelled);
        assert_eq!(reloaded.messages[1].status, AdeMessageStatus::Streaming);

        state.unregister_process("proc-live").await;
        state.finish_run("thread-1").await;
    }
}
