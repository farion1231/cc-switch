use serde::{Deserialize, Serialize};

/// Sentinel provider ID meaning "follow the app's currently active CC Switch config (Direct / Route / Stack)".
pub const ACTIVE_PROVIDER_SENTINEL: &str = "__active__";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdeProviderOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub is_current: bool,
    pub isolated_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdeAvailableApp {
    pub app_id: String,
    pub display_name: String,
    pub cli_tool: String,
    pub installed: bool,
    pub active_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_provider_id: Option<String>,
    pub providers: Vec<AdeProviderOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdePersona {
    pub id: String,
    pub name: String,
    pub content: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdeTeamMember {
    pub id: String,
    pub name: String,
    pub app_id: String,
    pub provider_id: String,
    pub provider_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_icon: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_lead: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_temp: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_md: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_dir: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AdeMessageRole {
    User,
    Agent,
    System,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AdeMessageStatus {
    Streaming,
    Completed,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdeWorktreeMeta {
    pub branch: String,
    pub path: String,
    pub changed_files: usize,
    pub insertions: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdeMessage {
    pub id: String,
    pub round_id: String,
    pub role: AdeMessageRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_icon: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_lead: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_task: Option<String>,
    pub status: AdeMessageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(default)]
    pub logs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<AdeWorktreeMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_dir: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_temp: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdeProcessInfo {
    pub process_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub thread_id: String,
    pub round_id: String,
    pub message_id: String,
    pub member_id: String,
    pub member_name: String,
    pub app_id: String,
    pub provider_id: String,
    pub provider_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub started_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdeThread {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    #[serde(default)]
    pub worktree_isolation: bool,
    #[serde(default)]
    pub skip_permissions: bool,
    #[serde(default)]
    pub members: Vec<AdeTeamMember>,
    #[serde(default)]
    pub messages: Vec<AdeMessage>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Returns true for legacy empty-process system notes that were previously persisted
/// when `/ps` ran with zero active CLI processes.
pub fn is_legacy_empty_process_note(msg: &AdeMessage) -> bool {
    msg.role == AdeMessageRole::System
        && matches!(
            msg.content.trim(),
            "当前没有正在运行的 CLI 进程。"
                | "No running CLI processes."
                | "目前沒有正在執行的 CLI 程序。"
                | "実行中の CLI プロセスはありません。"
                | "실행 중인 CLI 프로세스가 없습니다."
                | "Keine laufenden CLI-Prozesse."
                | "Nenhum processo CLI em execução."
                | "Нет запущенных процессов CLI."
                | "Çalışan CLI süreci yok."
                | "ade.slash.psEmpty"
        )
}

impl AdeThread {
    pub fn has_work_records(&self) -> bool {
        self.messages
            .iter()
            .any(|m| matches!(m.role, AdeMessageRole::User | AdeMessageRole::Agent))
    }

    pub fn to_summary(&self) -> AdeThreadSummary {
        AdeThreadSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            workspace_dir: self.workspace_dir.clone(),
            git_branch: self.git_branch.clone(),
            worktree_isolation: self.worktree_isolation,
            members: if self.has_work_records() {
                self.members.clone()
            } else {
                Vec::new()
            },
            updated_at: self.updated_at,
            message_count: self
                .messages
                .iter()
                .filter(|m| !is_legacy_empty_process_note(m))
                .count(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdeThreadSummary {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    pub worktree_isolation: bool,
    pub members: Vec<AdeTeamMember>,
    pub updated_at: i64,
    pub message_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdeBranchInfo {
    pub name: String,
    pub is_current: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceGitInfo {
    pub is_git_repo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_branch: Option<String>,
    #[serde(default)]
    pub has_commits: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Event payload pushed over Tauri event channel `"ade:stream"`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdeStreamEvent {
    pub thread_id: String,
    pub round_id: String,
    /// `"message_created" | "process_started" | "delta" | "thinking" | "activity" | "log" | "status" | "round_done"`
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<AdeMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<AdeMessageStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<AdeWorktreeMeta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AdeThreadPatch {
    pub title: Option<String>,
    /// Outer Option = whether to update; inner Option = Some(dir) or None to clear.
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub workspace_dir: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub git_branch: Option<Option<String>>,
    pub worktree_isolation: Option<bool>,
    pub skip_permissions: Option<bool>,
    pub members: Option<Vec<AdeTeamMember>>,
    #[serde(default)]
    pub clear_messages: Option<bool>,
    #[serde(default)]
    pub append_system_message: Option<String>,
}

fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

pub fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
