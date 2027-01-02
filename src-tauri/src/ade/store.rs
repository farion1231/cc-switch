use super::types::{
    is_legacy_empty_process_note, now_millis, AdeMessage, AdeMessageStatus, AdePersona, AdeThread,
    AdeThreadSummary,
};
use crate::config::{atomic_write_private, get_app_config_dir};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use uuid::Uuid;

/// File-backed JSON store for ADE Teamwork threads under `<app_config_dir>/ade/threads/`.
/// Keeps ADE data decoupled from `cc-switch.db` so no schema migration is required.
#[derive(Default)]
pub struct AdeStore {
    lock: Mutex<()>,
}

impl AdeStore {
    pub fn new() -> Self {
        Self {
            lock: Mutex::new(()),
        }
    }

    fn threads_dir() -> PathBuf {
        get_app_config_dir().join("ade").join("threads")
    }

    fn personas_path() -> PathBuf {
        get_app_config_dir().join("ade").join("personas.json")
    }

    fn read_personas_unlocked() -> Result<Vec<AdePersona>, String> {
        let path = Self::personas_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&path).map_err(|e| format!("读取人格预设失败: {e}"))?;
        let mut items: Vec<AdePersona> =
            serde_json::from_str(&raw).map_err(|e| format!("解析人格预设失败: {e}"))?;
        items.sort_by_key(|b| std::cmp::Reverse(b.updated_at));
        Ok(items)
    }

    fn write_personas_unlocked(items: &[AdePersona]) -> Result<(), String> {
        let path = Self::personas_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建人格预设目录失败: {e}"))?;
        }
        let json =
            serde_json::to_string_pretty(items).map_err(|e| format!("序列化人格预设失败: {e}"))?;
        atomic_write_private(&path, json.as_bytes()).map_err(|e| format!("保存人格预设失败: {e}"))
    }

    fn validate_thread_id(id: &str) -> Result<(), String> {
        let valid = !id.is_empty()
            && id.len() <= 96
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
        if valid {
            Ok(())
        } else {
            Err("无效的会话 ID".to_string())
        }
    }

    fn thread_path(id: &str) -> Result<PathBuf, String> {
        Self::validate_thread_id(id)?;
        Ok(Self::threads_dir().join(format!("{id}.json")))
    }

    fn read_unlocked(id: &str) -> Result<AdeThread, String> {
        let path = Self::thread_path(id)?;
        let raw = fs::read_to_string(&path).map_err(|e| format!("读取协作会话失败: {e}"))?;
        serde_json::from_str(&raw).map_err(|e| format!("解析协作会话失败: {e}"))
    }

    fn write_unlocked(thread: &AdeThread) -> Result<(), String> {
        let path = Self::thread_path(&thread.id)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建会话目录失败: {e}"))?;
        }
        let json =
            serde_json::to_string_pretty(thread).map_err(|e| format!("序列化协作会话失败: {e}"))?;
        atomic_write_private(&path, json.as_bytes()).map_err(|e| format!("保存协作会话失败: {e}"))
    }

    pub fn list_summaries(&self) -> Result<Vec<AdeThreadSummary>, String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let dir = Self::threads_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut summaries = Vec::new();
        let entries = fs::read_dir(&dir).map_err(|e| format!("读取协作会话目录失败: {e}"))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(thread) = serde_json::from_str::<AdeThread>(&raw) else {
                continue;
            };
            summaries.push(thread.to_summary());
        }
        summaries.sort_by_key(|b| std::cmp::Reverse(b.updated_at));
        Ok(summaries)
    }

    pub fn get_thread(&self, id: &str) -> Result<AdeThread, String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut thread = Self::read_unlocked(id)?;
        thread.messages.retain(|m| !is_legacy_empty_process_note(m));
        Ok(thread)
    }

    /// Loads a thread for user-facing open/reload. Strips any legacy empty-process
    /// system notes, and clears leftover team members if the thread has no work records.
    pub fn get_thread_for_open(&self, id: &str) -> Result<AdeThread, String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut thread = Self::read_unlocked(id)?;
        let before_len = thread.messages.len();
        thread.messages.retain(|m| !is_legacy_empty_process_note(m));
        let mut dirty = thread.messages.len() != before_len;
        if !thread.has_work_records() && !thread.members.is_empty() {
            thread.members.clear();
            dirty = true;
        }
        if dirty {
            Self::write_unlocked(&thread)?;
        }
        Ok(thread)
    }

    pub fn list_personas(&self) -> Result<Vec<AdePersona>, String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        Self::read_personas_unlocked()
    }

    pub fn save_persona(
        &self,
        id: Option<String>,
        name: String,
        content: String,
    ) -> Result<AdePersona, String> {
        let trimmed_name = name.trim().to_string();
        let trimmed_content = content.trim().to_string();
        if trimmed_name.is_empty() {
            return Err("人格预设名称不能为空".to_string());
        }
        if trimmed_content.is_empty() {
            return Err("agent.md 内容不能为空".to_string());
        }
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut items = Self::read_personas_unlocked()?;
        let now = now_millis();
        let saved = if let Some(target_id) = id.filter(|s| !s.trim().is_empty()) {
            if let Some(existing) = items.iter_mut().find(|p| p.id == target_id) {
                existing.name = trimmed_name;
                existing.content = trimmed_content;
                existing.updated_at = now;
                existing.clone()
            } else {
                let persona = AdePersona {
                    id: target_id,
                    name: trimmed_name,
                    content: trimmed_content,
                    updated_at: now,
                };
                items.push(persona.clone());
                persona
            }
        } else {
            let persona = AdePersona {
                id: Uuid::new_v4().to_string(),
                name: trimmed_name,
                content: trimmed_content,
                updated_at: now,
            };
            items.push(persona.clone());
            persona
        };
        items.sort_by_key(|b| std::cmp::Reverse(b.updated_at));
        Self::write_personas_unlocked(&items)?;
        Ok(saved)
    }

    pub fn delete_persona(&self, id: &str) -> Result<bool, String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut items = Self::read_personas_unlocked()?;
        let before = items.len();
        items.retain(|p| p.id != id);
        if items.len() != before {
            Self::write_personas_unlocked(&items)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn save_thread(&self, thread: &AdeThread) -> Result<(), String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        Self::write_unlocked(thread)
    }

    pub fn update_thread<F>(&self, id: &str, mutator: F) -> Result<AdeThread, String>
    where
        F: FnOnce(&mut AdeThread),
    {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut thread = Self::read_unlocked(id)?;
        mutator(&mut thread);
        thread.updated_at = now_millis();
        Self::write_unlocked(&thread)?;
        Ok(thread)
    }

    pub fn append_message(&self, thread_id: &str, message: AdeMessage) -> Result<(), String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut thread = Self::read_unlocked(thread_id)?;
        thread.messages.push(message);
        thread.updated_at = now_millis();
        Self::write_unlocked(&thread)
    }

    pub fn update_message<F>(
        &self,
        thread_id: &str,
        message_id: &str,
        mutator: F,
    ) -> Result<(), String>
    where
        F: FnOnce(&mut AdeMessage),
    {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut thread = Self::read_unlocked(thread_id)?;
        if let Some(msg) = thread.messages.iter_mut().find(|m| m.id == message_id) {
            mutator(msg);
            thread.updated_at = now_millis();
            Self::write_unlocked(&thread)?;
        }
        Ok(())
    }

    pub fn delete_thread(&self, id: &str) -> Result<(), String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let path = Self::thread_path(id)?;
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("删除协作会话失败: {e}"))?;
        }
        Ok(())
    }

    /// Marks any persisted `Streaming` message in `thread_id` whose backing process is no longer
    /// live in memory as `Cancelled`, returning the updated thread and recovered
    /// `(round_id, message_id, process_id)` tuples.
    #[allow(clippy::type_complexity)]
    pub fn cancel_orphaned_streaming_messages(
        &self,
        thread_id: &str,
        live_process_ids: &HashSet<String>,
        round_is_live: bool,
    ) -> Result<(AdeThread, Vec<(String, String, Option<String>)>), String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut thread = Self::read_unlocked(thread_id)?;
        let mut recovered = Vec::new();
        for msg in &mut thread.messages {
            if msg.status != AdeMessageStatus::Streaming {
                continue;
            }
            let is_live = match msg.process_id.as_ref() {
                Some(pid) => live_process_ids.contains(pid),
                None => round_is_live,
            };
            if !is_live {
                msg.status = AdeMessageStatus::Cancelled;
                msg.activity = None;
                recovered.push((msg.round_id.clone(), msg.id.clone(), msg.process_id.clone()));
            }
        }
        if !recovered.is_empty() {
            thread.updated_at = now_millis();
            Self::write_unlocked(&thread)?;
        }
        Ok((thread, recovered))
    }

    /// Recovers persisted `Streaming` messages matching an orphaned `process_id` that is no
    /// longer tracked in memory, returning `(thread_id, round_id, message_id)` tuples.
    pub fn cancel_orphaned_process_across_threads(
        &self,
        process_id: &str,
    ) -> Result<Vec<(String, String, String)>, String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let dir = Self::threads_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut recovered = Vec::new();
        let entries = fs::read_dir(&dir).map_err(|e| format!("读取协作会话目录失败: {e}"))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(mut thread) = serde_json::from_str::<AdeThread>(&raw) else {
                continue;
            };
            let mut dirty = false;
            for msg in &mut thread.messages {
                if msg.status == AdeMessageStatus::Streaming
                    && msg.process_id.as_deref() == Some(process_id)
                {
                    msg.status = AdeMessageStatus::Cancelled;
                    msg.activity = None;
                    recovered.push((thread.id.clone(), msg.round_id.clone(), msg.id.clone()));
                    dirty = true;
                }
            }
            if dirty {
                thread.updated_at = now_millis();
                Self::write_unlocked(&thread)?;
            }
        }
        Ok(recovered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ade::types::{AdeMessageRole, AdeMessageStatus, AdeTeamMember};

    #[test]
    #[serial_test::serial]
    fn store_crud_and_message_updates_round_trip() {
        let _home = crate::test_support::TestHome::new();
        let store = AdeStore::new();
        assert!(store.list_summaries().unwrap().is_empty());

        let thread = AdeThread {
            id: "thread-001".into(),
            title: "Test Teamwork".into(),
            workspace_dir: Some("/tmp/repo".into()),
            git_branch: None,
            worktree_isolation: false,
            skip_permissions: false,
            members: vec![AdeTeamMember {
                id: "m1".into(),
                name: "Codex".into(),
                app_id: "codex".into(),
                provider_id: "__active__".into(),
                provider_name: "Active".into(),
                provider_icon: None,
                is_lead: true,
                is_temp: false,
                agent_md: None,
                persona_id: None,
                workspace_dir: None,
            }],
            messages: vec![],
            created_at: 100,
            updated_at: 100,
        };
        store.save_thread(&thread).unwrap();

        let summaries = store.list_summaries().unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, "thread-001");
        assert_eq!(summaries[0].message_count, 0);
        // Empty thread must not expose retained team members in summary.
        assert!(summaries[0].members.is_empty());

        store
            .append_message(
                "thread-001",
                AdeMessage {
                    id: "msg-1".into(),
                    round_id: "r1".into(),
                    role: AdeMessageRole::Agent,
                    content: "Hello".into(),
                    thinking: None,
                    created_at: 101,
                    member_id: Some("m1".into()),
                    member_name: Some("Codex".into()),
                    app_id: Some("codex".into()),
                    provider_id: Some("__active__".into()),
                    provider_name: Some("Active".into()),
                    provider_icon: None,
                    is_lead: false,
                    phase: None,
                    assigned_task: None,
                    status: AdeMessageStatus::Streaming,
                    activity: Some("Reading".into()),
                    logs: vec![],
                    worktree: None,
                    workspace_dir: None,
                    is_temp: false,
                    process_id: None,
                    pid: None,
                    error: None,
                },
            )
            .unwrap();

        store
            .update_message("thread-001", "msg-1", |msg| {
                msg.content.push_str(" world");
                msg.status = AdeMessageStatus::Completed;
                msg.activity = None;
            })
            .unwrap();

        let loaded = store.get_thread("thread-001").unwrap();
        assert_eq!(loaded.messages.len(), 1);
        assert_eq!(loaded.messages[0].content, "Hello world");
        assert_eq!(loaded.messages[0].status, AdeMessageStatus::Completed);
        assert!(loaded.messages[0].activity.is_none());

        assert!(store.get_thread("../escape").is_err());

        store.delete_thread("thread-001").unwrap();
        assert!(store.list_summaries().unwrap().is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn get_thread_for_open_clears_members_without_work_records_and_keeps_with_records() {
        let _home = crate::test_support::TestHome::new();
        let store = AdeStore::new();

        let empty_thread = AdeThread {
            id: "empty-1".into(),
            title: "Empty".into(),
            workspace_dir: None,
            git_branch: None,
            worktree_isolation: false,
            skip_permissions: true,
            members: vec![AdeTeamMember {
                id: "m1".into(),
                name: "Codex".into(),
                app_id: "codex".into(),
                provider_id: "p1".into(),
                provider_name: "OpenAI".into(),
                provider_icon: Some("openai".into()),
                is_lead: true,
                is_temp: false,
                agent_md: Some("Be concise".into()),
                persona_id: None,
                workspace_dir: None,
            }],
            messages: vec![AdeMessage {
                id: "sys-1".into(),
                round_id: "r0".into(),
                role: AdeMessageRole::System,
                content: "Help note".into(),
                thinking: None,
                created_at: 100,
                member_id: None,
                member_name: None,
                app_id: None,
                provider_id: None,
                provider_name: None,
                provider_icon: None,
                is_lead: false,
                phase: None,
                assigned_task: None,
                status: AdeMessageStatus::Completed,
                activity: None,
                logs: vec![],
                worktree: None,
                workspace_dir: None,
                is_temp: false,
                process_id: None,
                pid: None,
                error: None,
            }],
            created_at: 100,
            updated_at: 100,
        };
        store.save_thread(&empty_thread).unwrap();

        let summaries = store.list_summaries().unwrap();
        assert!(summaries[0].members.is_empty());

        let reopened = store.get_thread_for_open("empty-1").unwrap();
        assert!(reopened.members.is_empty());
        assert!(store.get_thread("empty-1").unwrap().members.is_empty());

        let worked_thread = AdeThread {
            id: "worked-1".into(),
            title: "Worked".into(),
            workspace_dir: None,
            git_branch: None,
            worktree_isolation: false,
            skip_permissions: true,
            members: empty_thread.members.clone(),
            messages: vec![AdeMessage {
                id: "u-1".into(),
                round_id: "r1".into(),
                role: AdeMessageRole::User,
                content: "Build feature".into(),
                thinking: None,
                created_at: 101,
                member_id: None,
                member_name: None,
                app_id: None,
                provider_id: None,
                provider_name: None,
                provider_icon: None,
                is_lead: false,
                phase: None,
                assigned_task: None,
                status: AdeMessageStatus::Completed,
                activity: None,
                logs: vec![],
                worktree: None,
                workspace_dir: None,
                is_temp: false,
                process_id: None,
                pid: None,
                error: None,
            }],
            created_at: 100,
            updated_at: 101,
        };
        store.save_thread(&worked_thread).unwrap();

        let reopened_worked = store.get_thread_for_open("worked-1").unwrap();
        assert_eq!(reopened_worked.members.len(), 1);
        assert_eq!(
            reopened_worked.members[0].agent_md.as_deref(),
            Some("Be concise")
        );
        let summaries = store.list_summaries().unwrap();
        let worked_summary = summaries.iter().find(|s| s.id == "worked-1").unwrap();
        assert_eq!(worked_summary.members.len(), 1);
    }

    #[test]
    #[serial_test::serial]
    fn persona_crud_round_trip() {
        let _home = crate::test_support::TestHome::new();
        let store = AdeStore::new();
        assert!(store.list_personas().unwrap().is_empty());

        let created = store
            .save_persona(
                None,
                "Strict Reviewer".into(),
                "# Role\nReview diffs strictly.".into(),
            )
            .unwrap();
        assert!(!created.id.is_empty());
        assert_eq!(created.name, "Strict Reviewer");

        let list = store.list_personas().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].content, "# Role\nReview diffs strictly.");

        let updated = store
            .save_persona(
                Some(created.id.clone()),
                "Strict Reviewer v2".into(),
                "# Role\nFocus on security.".into(),
            )
            .unwrap();
        assert_eq!(updated.id, created.id);
        assert_eq!(updated.name, "Strict Reviewer v2");

        let list = store.list_personas().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].content, "# Role\nFocus on security.");

        assert!(store.delete_persona(&created.id).unwrap());
        assert!(!store.delete_persona(&created.id).unwrap());
        assert!(store.list_personas().unwrap().is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn get_thread_for_open_strips_legacy_empty_process_notes_and_persists() {
        let _home = crate::test_support::TestHome::new();
        let store = AdeStore::new();

        let make_msg = |id: &str, role: AdeMessageRole, content: &str| AdeMessage {
            id: id.into(),
            round_id: "r1".into(),
            role,
            content: content.into(),
            thinking: None,
            created_at: 100,
            member_id: None,
            member_name: None,
            app_id: None,
            provider_id: None,
            provider_name: None,
            provider_icon: None,
            is_lead: false,
            phase: None,
            assigned_task: None,
            status: AdeMessageStatus::Completed,
            activity: None,
            logs: vec![],
            worktree: None,
            workspace_dir: None,
            is_temp: false,
            process_id: None,
            pid: None,
            error: None,
        };

        let thread = AdeThread {
            id: "legacy-ps-1".into(),
            title: "Legacy PS".into(),
            workspace_dir: None,
            git_branch: None,
            worktree_isolation: false,
            skip_permissions: true,
            members: vec![],
            messages: vec![
                make_msg(
                    "sys-zh",
                    AdeMessageRole::System,
                    "当前没有正在运行的 CLI 进程。",
                ),
                make_msg(
                    "sys-en",
                    AdeMessageRole::System,
                    "No running CLI processes.",
                ),
                make_msg("sys-help", AdeMessageRole::System, "**Slash commands**"),
                make_msg("u-1", AdeMessageRole::User, "Hello"),
            ],
            created_at: 100,
            updated_at: 100,
        };
        store.save_thread(&thread).unwrap();

        let summaries = store.list_summaries().unwrap();
        assert_eq!(summaries[0].message_count, 2);

        let cleaned = store.get_thread_for_open("legacy-ps-1").unwrap();
        let ids: Vec<&str> = cleaned.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["sys-help", "u-1"]);

        // Persisted on disk so re-reading raw JSON also only contains the 2 kept messages.
        let raw_on_disk = AdeStore::read_unlocked("legacy-ps-1").unwrap();
        let disk_ids: Vec<&str> = raw_on_disk.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(disk_ids, vec!["sys-help", "u-1"]);
    }
}
