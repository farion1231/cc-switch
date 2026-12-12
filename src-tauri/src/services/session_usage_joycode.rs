//! JoyCode 用量同步入口。
//!
//! rollout 解析与 Codex 共用；应用身份、游标和模型规则由 [`RolloutApp`] 区分，
//! 因此这里只保留 JoyCode 的接线，不向 Codex 的实现里加分支。

use crate::database::Database;
use crate::error::AppError;
use crate::rollout_app::RolloutApp;
use crate::services::session_usage::{SessionSyncResult, SyncCursors};
use crate::services::session_usage_codex::sync_rollout_usage;

pub(crate) fn sync_joycode_usage(
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    sync_rollout_usage(db, cursors, RolloutApp::JoyCode)
}

#[cfg(test)]
mod tests;
