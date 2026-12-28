use crate::services::session_sync::{
    self, Backend, LocalSession, RemoteSession, SessionList, SyncOptions,
};
#[tauri::command]
pub async fn get_session_cloud_options() -> Result<SyncOptions, String> {
    Ok(crate::settings::get_session_cloud_sync())
}
#[tauri::command]
pub async fn set_session_cloud_options(options: SyncOptions) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || crate::settings::set_session_cloud_sync(options))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn list_cloud_sessions(backend: Backend) -> Result<SessionList, String> {
    session_sync::list(backend).await
}
#[tauri::command]
pub async fn upload_cloud_session(
    backend: Backend,
    session: LocalSession,
) -> Result<RemoteSession, String> {
    session_sync::upload(backend, session).await
}
#[tauri::command]
pub async fn restore_cloud_session(
    backend: Backend,
    session: RemoteSession,
    project_dir: String,
) -> Result<String, String> {
    session_sync::restore(backend, session, project_dir).await
}
#[tauri::command]
pub async fn preview_cloud_session(
    backend: Backend,
    session: RemoteSession,
) -> Result<Vec<session_sync::RemoteMessage>, String> {
    session_sync::preview(backend, session).await
}
