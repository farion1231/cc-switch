use std::sync::Arc;
use tauri::State;

pub use crate::services::desktop_app::DesktopAppStatus;
use crate::services::desktop_app::{Action, DesktopApps};

#[tauri::command]
pub async fn get_desktop_app_status(
    apps: State<'_, Arc<DesktopApps>>,
    app: String,
    force_refresh: Option<bool>,
) -> Result<DesktopAppStatus, String> {
    let apps = apps.inner().clone();
    tauri::async_runtime::spawn_blocking(move || apps.status(&app, force_refresh.unwrap_or(false)))
        .await
        .map_err(|error| format!("Failed to inspect desktop app status: {error}"))?
}

#[tauri::command]
pub async fn launch_desktop_app(
    apps: State<'_, Arc<DesktopApps>>,
    app: String,
) -> Result<(), String> {
    let apps = apps.inner().clone();
    tauri::async_runtime::spawn_blocking(move || apps.run(&app, Action::Launch))
        .await
        .map_err(|error| format!("Failed to launch desktop app: {error}"))?
}

#[tauri::command]
pub async fn restart_desktop_app(
    apps: State<'_, Arc<DesktopApps>>,
    app: String,
) -> Result<(), String> {
    let apps = apps.inner().clone();
    tauri::async_runtime::spawn_blocking(move || apps.run(&app, Action::Restart))
        .await
        .map_err(|error| format!("Failed to restart desktop app: {error}"))?
}
