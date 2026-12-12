//! Installation targets live for the app session. A status read still checks the
//! running process; neither that check nor a restart holds the discovery lock.

use crate::AppType;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod process;

#[cfg(any(target_os = "macos", target_os = "linux", test))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(any(target_os = "macos", target_os = "linux"))]
use unix as platform;
#[cfg(windows)]
use windows as platform;

#[derive(Debug, Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAppStatus {
    pub supported: bool,
    pub installed: bool,
    pub running: bool,
}

#[derive(Clone, Copy)]
pub enum Action {
    Launch,
    Restart,
}

fn desktop_app(id: &str) -> Option<AppType> {
    id.parse().ok().filter(|app| {
        matches!(
            app,
            AppType::Codex | AppType::ClaudeDesktop | AppType::OpenCode
        )
    })
}

#[derive(Default)]
pub struct DesktopApps {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    installations: std::sync::Mutex<cache::Installations>,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod cache;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl DesktopApps {
    pub fn status(&self, id: &str, force_refresh: bool) -> Result<DesktopAppStatus, String> {
        let Some(app) = desktop_app(id) else {
            return Ok(DesktopAppStatus::default());
        };
        let target = self.target(&app, force_refresh)?;
        Ok(DesktopAppStatus {
            supported: true,
            installed: target.is_some(),
            running: match target.as_deref() {
                Some(target) => platform::is_running(target, app.as_str())?,
                None => false,
            },
        })
    }

    pub fn run(&self, id: &str, action: Action) -> Result<(), String> {
        let app = desktop_app(id).ok_or("Desktop app controls are not supported")?;
        let label = app.display_name();
        let mut target = self.target(&app, false)?;
        // An update can move an MSIX package or remove an executable. Re-resolve
        // before stopping anything, never retry an action that had side effects.
        if target.as_deref().is_some_and(|t| !platform::is_current(t)) {
            target = self.target(&app, true)?;
        }
        let target = target.ok_or_else(|| format!("{label} desktop app is not installed"))?;
        self.perform(&app, &target, || {
            match action {
                Action::Restart => platform::stop(&target, app.as_str(), label)?,
                // The GUI can have been opened outside CC Switch since the last check.
                Action::Launch if platform::is_running(&target, app.as_str())? => return Ok(()),
                Action::Launch => {}
            }
            platform::launch(&target, label)
        })
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
impl DesktopApps {
    pub fn status(&self, _id: &str, _force_refresh: bool) -> Result<DesktopAppStatus, String> {
        Ok(DesktopAppStatus::default())
    }

    pub fn run(&self, _id: &str, _action: Action) -> Result<(), String> {
        Err("Desktop app controls are not supported on this platform".into())
    }
}
