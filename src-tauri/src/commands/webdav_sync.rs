use serde_json::Value;
use tauri::State;

use crate::commands::sync_support::{self, SyncBackend};
use crate::database::Database;
use crate::error::AppError;
use crate::services::{webdav_auto_sync, webdav_sync_v3 as webdav_sync_service};
use crate::settings::{self, WebDavSyncSettings, WebDavSyncStatus};
use crate::store::AppState;

pub(crate) struct WebDavBackend;

#[tauri::command]
pub async fn webdav_sync_preview_conflict(
    token: String,
    conflict_id: String,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::services::webdav_merge::preview::read(&token, &conflict_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

impl SyncBackend for WebDavBackend {
    type Settings = WebDavSyncSettings;
    const NAME: &'static str = "WebDAV";
    const NOT_CONFIGURED: [&'static str; 3] = [
        "webdav.sync.not_configured",
        "未配置 WebDAV 同步",
        "WebDAV sync is not configured.",
    ];
    const DISABLED: [&'static str; 3] = [
        "webdav.sync.disabled",
        "WebDAV 同步未启用",
        "WebDAV sync is disabled.",
    ];

    fn load() -> Option<WebDavSyncSettings> {
        settings::get_webdav_sync_settings()
    }
    fn store(settings: Option<WebDavSyncSettings>) -> Result<(), AppError> {
        settings::set_webdav_sync_settings(settings)
    }
    fn store_status(status: WebDavSyncStatus) -> Result<(), AppError> {
        settings::update_webdav_sync_status(status)
    }
    fn is_enabled(settings: &WebDavSyncSettings) -> bool {
        settings.enabled
    }
    fn status_mut(settings: &mut WebDavSyncSettings) -> &mut WebDavSyncStatus {
        &mut settings.status
    }
    fn secret_mut(settings: &mut WebDavSyncSettings) -> &mut String {
        &mut settings.password
    }
    fn normalize_and_validate(settings: &mut WebDavSyncSettings) -> Result<(), AppError> {
        settings.normalize();
        settings.validate()
    }
    fn suppress_auto_sync() -> impl Send {
        webdav_auto_sync::AutoSyncSuppressionGuard::new()
    }
    fn application_generation() -> u64 {
        crate::services::webdav_merge::application_generation()
    }
    async fn check_connection(settings: &WebDavSyncSettings) -> Result<(), AppError> {
        webdav_sync_service::check_connection(settings).await
    }
    async fn upload(
        db: &Database,
        settings: &mut WebDavSyncSettings,
        allow_plaintext_overwrite: bool,
    ) -> Result<Value, AppError> {
        webdav_sync_service::overwrite_upload(db, settings, allow_plaintext_overwrite).await
    }
    async fn download(db: &Database, settings: &mut WebDavSyncSettings) -> Result<Value, AppError> {
        webdav_sync_service::overwrite_download(db, settings).await
    }
    async fn fetch_remote_info(settings: &WebDavSyncSettings) -> Result<Option<Value>, AppError> {
        webdav_sync_service::fetch_remote_info(settings).await
    }
}

#[tauri::command]
pub async fn webdav_synchronize(
    state: State<'_, AppState>,
    resolution: Option<Value>,
) -> Result<Value, String> {
    let app_state = state.inner().clone();
    let resolution = resolution
        .map(serde_json::from_value::<webdav_sync_service::ResolutionRequest>)
        .transpose()
        .map_err(|error| format!("Invalid conflict resolution: {error}"))?;
    crate::services::sync_protocol::run_with_sync_lock(async {
        let mut settings = settings::get_webdav_sync_settings()
            .filter(|settings| settings.enabled)
            .ok_or_else(|| AppError::Message("WebDAV sync is not enabled".to_string()))?;
        let before = crate::services::webdav_merge::application_generation();
        let result =
            webdav_sync_service::synchronize(&app_state.db, &mut settings, resolution).await;
        let applied = crate::services::webdav_merge::application_generation() != before;
        let result =
            crate::services::sync_projection::project_sync_result(result, app_state, applied).await;
        if let Err(error) = result.as_ref() {
            settings.status.last_error = Some(error.to_string());
            settings.status.last_error_source = Some("manual".to_string());
            let _ = settings::update_webdav_sync_status(settings.status);
        }
        result
    })
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn webdav_test_connection(
    settings: WebDavSyncSettings,
    #[allow(non_snake_case)] preserveEmptyPassword: Option<bool>,
) -> Result<Value, String> {
    sync_support::test_connection::<WebDavBackend>(settings, preserveEmptyPassword).await
}

#[tauri::command]
pub async fn webdav_sync_upload(
    state: State<'_, AppState>,
    #[allow(non_snake_case)] allowPlaintextOverwrite: Option<bool>,
) -> Result<Value, String> {
    sync_support::sync_upload::<WebDavBackend>(&state, allowPlaintextOverwrite.unwrap_or(false))
        .await
}

#[tauri::command]
pub async fn webdav_sync_download(state: State<'_, AppState>) -> Result<Value, String> {
    sync_support::sync_download::<WebDavBackend>(&state).await
}

#[tauri::command]
pub async fn webdav_sync_save_settings(
    settings: WebDavSyncSettings,
    #[allow(non_snake_case)] passwordTouched: Option<bool>,
) -> Result<Value, String> {
    let _sync_guard = crate::services::sync_protocol::sync_mutex().lock().await;
    sync_support::sync_save_settings::<WebDavBackend>(settings, passwordTouched).await
}

#[tauri::command]
pub async fn webdav_sync_clear_settings(state: State<'_, AppState>) -> Result<Value, String> {
    crate::services::sync_protocol::run_with_sync_lock(async {
        crate::services::webdav_merge::preview::clear();
        if let Some(settings) = settings::get_webdav_sync_settings() {
            let scope = webdav_sync_service::scope_key(&settings)?;
            crate::services::webdav_merge::clear_state(&state.db, &scope)?;
        }
        settings::set_webdav_sync_settings(None)?;
        Ok(serde_json::json!({ "success": true }))
    })
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn webdav_sync_fetch_remote_info() -> Result<Value, String> {
    sync_support::sync_fetch_remote_info::<WebDavBackend>().await
}
