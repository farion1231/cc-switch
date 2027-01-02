//! Desktop application detection and graceful restart service.
//!
//! Installation targets live for the app session (with a 30s TTL on negative lookups).
//! Status checks query live running processes without holding the discovery lock.

use std::sync::{Arc, Mutex};

use crate::app_config::AppType;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod cache;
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

/// 多个版本都有本地配置时，让写入目标与「重启 Claude Desktop」一致。
#[cfg(windows)]
pub(crate) fn claude_launch_data_root(local: &std::path::Path) -> Option<std::path::PathBuf> {
    let target = platform::find_target(
        &AppType::ClaudeDesktop,
        &crate::config::get_home_dir(),
        &platform::Discovery::default(),
    )?;
    match target.app_id {
        Some(id) => Some(local.join("Packages").join(id.split_once('!')?.0)),
        None => Some(local.to_path_buf()),
    }
}

#[derive(Debug, Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAppStatus {
    pub supported: bool,
    pub installed: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

fn desktop_app(id: &str) -> Option<AppType> {
    let app = id.parse::<AppType>().ok()?;
    // Grok Build Desktop only needs a restart after its own files changed, which the
    // `grokbuild-desktop-sync` event reports. The spec flag would offer one on every switch.
    (app.spec().desktop_app || app == AppType::GrokBuild).then_some(app)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn desktop_label(app: &AppType) -> &'static str {
    match app {
        AppType::GrokBuild => "Grok Build Desktop",
        _ => app.display_name(),
    }
}

/// The installed Codex desktop app's executable, looked up afresh on every call.
#[cfg(windows)]
pub(crate) fn codex_executable(home: &std::path::Path) -> Option<std::path::PathBuf> {
    platform::find_target(&AppType::Codex, home, &platform::Discovery::default())
        .map(|target| target.executable)
}

#[derive(Clone, Default)]
pub struct DesktopApps {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    installations: Arc<Mutex<cache::Installations>>,
}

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
                Some(target) => platform::is_running(target, &app)?,
                None => false,
            },
            display_name: Some(desktop_label(&app).to_string()),
        })
    }

    pub fn restart(&self, id: &str) -> Result<(), String> {
        let app = desktop_app(id).ok_or("Desktop app controls are not supported")?;
        let label = desktop_label(&app);
        let mut target = self.target(&app, false)?;
        // An update can move an MSIX package or remove an executable. Re-resolve
        // before stopping anything; never retry an action that had side effects.
        if target
            .as_deref()
            .is_some_and(|t| !platform::is_current(t, &app))
        {
            target = self.target(&app, true)?;
        }
        let target = target.ok_or_else(|| format!("{label} desktop app is not installed"))?;
        self.perform(&app, &target, || {
            platform::stop(&target, &app, label)?;
            platform::launch(&target, label)
        })
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
impl DesktopApps {
    pub fn status(&self, _id: &str, _force_refresh: bool) -> Result<DesktopAppStatus, String> {
        Ok(DesktopAppStatus::default())
    }

    pub fn restart(&self, _id: &str) -> Result<(), String> {
        Err("Desktop app controls are not supported on this platform".into())
    }
}
