//! Desktop application detection and graceful restart service.
//!
//! Installation targets live for the app session (with a 30s TTL on negative lookups).
//! Status checks query live running processes without holding the discovery lock.

use std::sync::{Arc, Mutex};

use crate::app_config::AppType;
use crate::workbuddy_config::WorkBuddyEdition;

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

pub(crate) const DESKTOP_CAPABLE_APPS: &[AppType] = &[
    AppType::ClaudeDesktop,
    AppType::Codex,
    AppType::OpenCode,
    AppType::Agy,
    AppType::Dsh,
    AppType::WorkBuddy,
    AppType::ZCode,
];

#[derive(Debug, Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAppStatus {
    pub supported: bool,
    pub installed: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct CacheKey {
    pub app: AppType,
    pub workbuddy_edition: Option<WorkBuddyEdition>,
}

impl CacheKey {
    pub(super) fn for_app(app: &AppType) -> Self {
        let workbuddy_edition =
            (*app == AppType::WorkBuddy).then(crate::workbuddy_config::current_edition);
        Self {
            app: app.clone(),
            workbuddy_edition,
        }
    }

    pub(super) fn display_name(&self) -> &'static str {
        if let Some(edition) = self.workbuddy_edition {
            edition.display_name()
        } else {
            self.app.display_name()
        }
    }
}

fn desktop_app(id: &str) -> Option<AppType> {
    let app = id.parse::<AppType>().ok()?;
    DESKTOP_CAPABLE_APPS.contains(&app).then_some(app)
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
        let key = CacheKey::for_app(&app);
        let target = self.target(&key, force_refresh)?;
        Ok(DesktopAppStatus {
            supported: true,
            installed: target.is_some(),
            running: match target.as_deref() {
                Some(target) => platform::is_running(target, &key)?,
                None => false,
            },
            display_name: Some(key.display_name().to_string()),
        })
    }

    pub fn restart(&self, id: &str) -> Result<(), String> {
        let app = desktop_app(id).ok_or("Desktop app controls are not supported")?;
        let key = CacheKey::for_app(&app);
        let label = key.display_name();
        let mut target = self.target(&key, false)?;
        // An update can move an MSIX package or remove an executable. Re-resolve
        // before stopping anything; never retry an action that had side effects.
        if target
            .as_deref()
            .is_some_and(|t| !platform::is_current(t, &key))
        {
            target = self.target(&key, true)?;
        }
        let target = target.ok_or_else(|| format!("{label} desktop app is not installed"))?;
        self.perform(&key, &target, || {
            platform::stop(&target, &key, label)?;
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
