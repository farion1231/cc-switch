use crate::services::desktop_app::{DesktopAppStatus, DesktopApps};

#[tauri::command]
pub async fn get_desktop_app_status(
    app: String,
    force_refresh: Option<bool>,
    state: tauri::State<'_, DesktopApps>,
) -> Result<DesktopAppStatus, String> {
    let desktop_apps = state.inner().clone();
    let force_refresh = force_refresh.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || desktop_apps.status(&app, force_refresh))
        .await
        .map_err(|error| format!("Desktop app status task failed: {error}"))?
}

#[tauri::command]
pub async fn restart_desktop_app(
    app: String,
    state: tauri::State<'_, DesktopApps>,
) -> Result<(), String> {
    let desktop_apps = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || desktop_apps.restart(&app))
        .await
        .map_err(|error| format!("Desktop app restart task failed: {error}"))?
}
