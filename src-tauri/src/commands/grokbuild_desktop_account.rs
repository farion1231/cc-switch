//! Grok Build Desktop 官方账号的 Tauri 命令（通用列表/切号/删号走 `auth_*` 命令，
//! provider id `grokbuild_desktop_account`）。

use std::sync::Arc;

use crate::commands::auth::{map_grokbuild_desktop_account, ManagedAuthAccount};
use crate::error::AppError;
use crate::services::grokbuild_desktop_account::{
    GrokBuildDesktopAccountManager, GrokBuildDesktopLiveState,
};

pub struct GrokBuildDesktopAccountState(pub Arc<GrokBuildDesktopAccountManager>);

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrokBuildDesktopImportResult {
    pub account: ManagedAuthAccount,
    pub created: bool,
}

pub(crate) async fn run_grokbuild_desktop<T: Send + 'static>(
    manager: &Arc<GrokBuildDesktopAccountManager>,
    job: impl FnOnce(&GrokBuildDesktopAccountManager) -> Result<T, AppError> + Send + 'static,
) -> Result<T, String> {
    let manager = Arc::clone(manager);
    tokio::task::spawn_blocking(move || job(&manager))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn grokbuild_desktop_account_live_state(
    state: tauri::State<'_, GrokBuildDesktopAccountState>,
) -> Result<GrokBuildDesktopLiveState, String> {
    run_grokbuild_desktop(&state.0, |manager| Ok(manager.live_state())).await
}

#[tauri::command]
pub async fn grokbuild_desktop_account_import_current(
    state: tauri::State<'_, GrokBuildDesktopAccountState>,
) -> Result<GrokBuildDesktopImportResult, String> {
    run_grokbuild_desktop(&state.0, |manager| {
        let outcome = manager.import_current()?;
        let current = manager.status()?.current_account_id;
        Ok(GrokBuildDesktopImportResult {
            account: map_grokbuild_desktop_account(outcome.account, current.as_deref()),
            created: outcome.created,
        })
    })
    .await
}

#[tauri::command]
pub async fn grokbuild_desktop_account_prepare_new_login(
    state: tauri::State<'_, GrokBuildDesktopAccountState>,
) -> Result<Option<ManagedAuthAccount>, String> {
    run_grokbuild_desktop(&state.0, |manager| {
        let captured = manager.prepare_new_login()?;
        Ok(captured.map(|account| map_grokbuild_desktop_account(account, None)))
    })
    .await
}

#[tauri::command]
pub async fn grokbuild_desktop_account_open_app() -> Result<(), String> {
    tokio::task::spawn_blocking(open_grokbuild_desktop)
        .await
        .map_err(|error| error.to_string())?
}

fn open_grokbuild_desktop() -> Result<(), String> {
    let Some(target) = crate::grok_desktop::desktop_launch_target() else {
        return Err(AppError::localized(
            "grokbuild.desktop.open_failed",
            "未检测到 Grok Build 桌面端安装路径，请手动打开。",
            "Could not find Grok Build Desktop install path. Open it manually.",
        )
        .to_string());
    };

    #[cfg(target_os = "macos")]
    {
        if std::process::Command::new("open")
            .arg("-a")
            .arg(&target)
            .stdin(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Ok(());
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if std::process::Command::new(&target)
            .stdin(std::process::Stdio::null())
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
    }

    Err(AppError::localized(
        "grokbuild.desktop.open_failed",
        "没能打开 Grok Build 桌面端，请手动打开。",
        "Couldn't open Grok Build Desktop. Open it manually.",
    )
    .to_string())
}

#[tauri::command]
pub async fn grokbuild_desktop_get_byok(
) -> Result<crate::grok_desktop_byok::GrokDesktopByokLiveState, String> {
    tokio::task::spawn_blocking(crate::grok_desktop_byok::read_live_byok)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn grokbuild_desktop_save_byok(
    config: crate::grok_desktop_byok::GrokDesktopByokConfig,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || crate::grok_desktop_byok::write_live_byok(&config))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}
