//! JoyCode 的会话历史与 Codex 同构：`sessions` / `archived_sessions` 下的
//! rollout JSONL、同名 `session_index.jsonl` 和线程状态库。发现、身份与
//! 恢复命令在这里处理，元数据和正文解析复用 [`super::codex`] 的 rollout reader。

use super::{
    codex,
    utils::{FileParseCache, ScanStatus},
};
use crate::rollout_app::RolloutApp;
use crate::session_manager::{SessionMessage, SessionMeta};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

const PROVIDER_ID: &str = "joycode";
const SESSION_INDEX_FILENAME: &str = "session_index.jsonl";

/// 与 Codex 分开缓存：两个应用可能出现相同线程 ID，缓存项里的 provider 身份不能串。
static PARSE_CACHE: LazyLock<FileParseCache> = LazyLock::new(FileParseCache::new);

pub fn session_roots() -> Vec<PathBuf> {
    RolloutApp::JoyCode.session_roots()
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let home = RolloutApp::JoyCode.config_dir();
    let db = home.join(crate::codex_state_db::CODEX_STATE_DB_FILENAME);
    let db_paths = if crate::codex_state_db::codex_state_db_is_lockable(&db) {
        vec![db]
    } else {
        Vec::new()
    };
    let titles =
        codex::load_thread_titles_from_paths(&home.join(SESSION_INDEX_FILENAME), &db_paths);
    let mut sessions =
        codex::scan_rollout_sessions(&session_roots(), &titles, &PARSE_CACHE, status);
    for session in &mut sessions {
        session.provider_id = PROVIDER_ID.to_string();
        // JoyCode 桌面端没有 CLI，不提供恢复命令。
        session.resume_command = None;
    }
    sessions
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    codex::load_messages(path)
}
