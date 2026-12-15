//! Native desktop restart operations, separate from each client's configuration and CLI.

use crate::app_config::AppType;
use serde::Serialize;

#[cfg(windows)]
#[path = "codex_desktop/windows.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "codex_desktop/macos.rs"]
mod platform;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DesktopEdition {
    #[cfg(any(windows, target_os = "macos"))]
    Stable,
    #[cfg(windows)]
    Beta,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopClient {
    pub id: String,
    pub edition: DesktopEdition,
}

pub(crate) struct DesktopProcess {
    pub client: DesktopClient,
    pub started_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RestartOutcome {
    #[cfg(any(windows, target_os = "macos"))]
    Restarted,
    NotRunning,
}

#[cfg(any(windows, target_os = "macos"))]
#[derive(Clone, Copy)]
enum ProviderDesktop {
    Claude,
    Antigravity,
}

#[cfg(any(windows, target_os = "macos"))]
static RESTART_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn codex_processes() -> Vec<DesktopProcess> {
    #[cfg(any(windows, target_os = "macos"))]
    return platform::processes();
    #[cfg(not(any(windows, target_os = "macos")))]
    Vec::new()
}

pub(crate) fn restart_codex(client_id: &str) -> Result<RestartOutcome, String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        use crate::sync_utils::MutexExt;
        let _guard = RESTART_LOCK.lock_recover();
        platform::restart(client_id)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = client_id;
        Ok(RestartOutcome::NotRunning)
    }
}

pub(crate) fn restart_provider(app: AppType) -> Result<RestartOutcome, String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        use crate::sync_utils::MutexExt;
        let desktop = match app {
            AppType::ClaudeDesktop => ProviderDesktop::Claude,
            AppType::Agy => ProviderDesktop::Antigravity,
            _ => return Err("Unsupported desktop app".into()),
        };
        let _guard = RESTART_LOCK.lock_recover();
        platform::restart_provider(desktop)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = app;
        Err("Desktop restart is unavailable on this platform".into())
    }
}
