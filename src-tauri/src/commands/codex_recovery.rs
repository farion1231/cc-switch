//! #8390 的恢复入口（Tauri 命令）。
//!
//! 前端组件 `src/components/providers/CodexRestoreLogin.tsx`（本 PR 新增）通过这四个命令
//! 工作：
//!
//! - `codex_takeover_status`：横幅用，只读检测；
//! - `preview_codex_login_restore`：列出可还原的登录（脱敏）+ 文件快照；
//! - `restore_codex_login`：从登录暂存还原；
//! - `restore_codex_managed_login`：从托管账号备份还原（可能联网刷新 token）。

use tauri::State;

use crate::services::provider::codex_recovery::{
    self, ManagedCandidate, RestorePreview, StashCandidate, TakeoverStatus,
};
use crate::store::AppState;

use super::codex_oauth::CodexOAuthState;

/// 检测 Codex 登录态是否被占位 Key 覆盖（只读）。
///
/// 需要 `AppState`：只有知道当前卡里声明了哪份 Key，才能把「用户自己配置的 Key」和
/// 「接管期占位」分开，避免横幅误报。
#[tauri::command]
pub async fn codex_takeover_status(
    app_state: State<'_, AppState>,
    state: State<'_, CodexOAuthState>,
) -> Result<TakeoverStatus, String> {
    Ok(codex_recovery::status(app_state.db.as_ref(), &state.0).await)
}

/// 列出可还原的登录（脱敏）和五个文件快照。
#[tauri::command]
pub async fn preview_codex_login_restore(
    state: State<'_, CodexOAuthState>,
) -> Result<RestorePreview, String> {
    codex_recovery::preview(&state.0)
        .await
        .map_err(|error| error.to_string())
}

/// 从登录暂存还原选中的那份登录。快照对不上就拒绝，什么都不写。
#[tauri::command(rename_all = "camelCase")]
pub async fn restore_codex_login(
    app_state: State<'_, AppState>,
    selected_id: String,
    auth_snapshot: Option<String>,
    stash_snapshot: Option<String>,
    takeover_snapshot: Option<String>,
) -> Result<(), String> {
    codex_recovery::restore_stash(
        app_state.db.as_ref(),
        &selected_id,
        auth_snapshot.as_deref(),
        stash_snapshot.as_deref(),
        takeover_snapshot.as_deref(),
    )
    .map_err(|error| error.to_string())
}

/// 从托管账号备份还原选中的账号。可能联网刷新、也可能轮换 refresh token。
#[tauri::command(rename_all = "camelCase")]
#[allow(clippy::too_many_arguments)]
pub async fn restore_codex_managed_login(
    app_state: State<'_, AppState>,
    state: State<'_, CodexOAuthState>,
    account_id: String,
    identity_snapshot: Option<String>,
    context_snapshot: Option<String>,
    managed_snapshot: Option<String>,
    auth_snapshot: Option<String>,
    stash_snapshot: Option<String>,
    takeover_snapshot: Option<String>,
) -> Result<(), String> {
    codex_recovery::restore_managed(
        app_state.db.as_ref(),
        &state.0,
        &account_id,
        identity_snapshot.as_deref(),
        context_snapshot.as_deref(),
        managed_snapshot.as_deref(),
        auth_snapshot.as_deref(),
        stash_snapshot.as_deref(),
        takeover_snapshot.as_deref(),
    )
    .await
    .map_err(|error| error.to_string())
}

// 让「候选类型」在这个模块里可见：前端 TS 接口就是按这两个结构写的。
#[allow(dead_code)]
type _Candidates = (StashCandidate, ManagedCandidate);
