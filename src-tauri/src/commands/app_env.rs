//! 运行环境（Windows + WSL）的命令，见 [`crate::app_env`]。

use serde::Serialize;
use tauri::AppHandle;

use crate::app_config::AppType;
use crate::app_env::{self, AppEnvView, EnvKind, WslDistro};
use crate::live::engine::DeviceStore;
use crate::settings::{self, ParkedEnv};
use crate::store::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEnvsPayload {
    pub apps: Vec<AppEnvView>,
    /// 「应用」页同时检测的发行版（见 [`app_env::detect_distro`]）。
    pub detect_distro: Option<String>,
}

fn env_app(app_type: &str) -> Result<AppType, String> {
    let app: AppType = app_type
        .parse()
        .map_err(|e: crate::error::AppError| e.to_string())?;
    if app_env::supports_env(&app) {
        Ok(app)
    } else {
        Err(format!("{app_type} 不支持切换运行环境"))
    }
}

#[tauri::command]
pub async fn get_app_envs() -> Result<AppEnvsPayload, String> {
    Ok(AppEnvsPayload {
        apps: app_env::app_env_views(),
        detect_distro: app_env::detect_distro(),
    })
}

#[tauri::command]
pub async fn list_wsl_distros() -> Result<Vec<WslDistro>, String> {
    tokio::task::spawn_blocking(app_env::list_wsl_distros)
        .await
        .map_err(|e| format!("list distros task join error: {e}"))?
}

/// 「应用」页同时检测的发行版；`None` 是不检测。
#[tauri::command]
pub async fn set_wsl_detect_distro(distro: Option<String>) -> Result<(), String> {
    if let Some(name) = distro.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        if !app_env::is_valid_distro_name(name) {
            return Err(format!("发行版名称无效: {name}"));
        }
    }
    settings::set_wsl_detect_distro(distro.as_deref()).map_err(|e| e.to_string())
}

/// 切换应用接着的运行环境。
#[tauri::command]
pub async fn switch_app_env(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<AppEnvView, String> {
    let env_app = env_app(&app_type)?;
    let result = crate::mode::controller::switch_env(state.inner(), &env_app).await;
    crate::tray::refresh_tray_menu(&app);
    result.map(|()| app_env::app_env_view(&env_app))
}

/// 把发行版里这个应用的配置目录接进来，停放着，切过去才用。只记目录，不写文件。
#[tauri::command]
pub async fn connect_app_wsl(
    state: tauri::State<'_, AppState>,
    app_type: String,
    distro: String,
) -> Result<AppEnvView, String> {
    let app = env_app(&app_type)?;
    if !app_env::is_valid_distro_name(&distro) {
        return Err(format!("发行版名称无效: {distro}"));
    }
    let check_active = || -> Result<Option<AppEnvView>, String> {
        let view = app_env::app_env_view(&app);
        if view.active.kind != EnvKind::Wsl {
            return Ok(None);
        }
        if view.active.distro.as_deref() == Some(distro.as_str()) {
            return Ok(Some(view));
        }
        Err(format!(
            "{app_type} 现在接着另一个 WSL 发行版，先切回 Windows 再接入 {distro}"
        ))
    };
    if let Some(view) = check_active()? {
        return Ok(view);
    }

    let name = distro.clone();
    let home = tokio::task::spawn_blocking(move || app_env::wsl_home(&name))
        .await
        .map_err(|e| format!("wsl home task join error: {e}"))??;
    let dir = app_env::wsl_app_dir(&distro, &home, &app)
        .ok_or_else(|| format!("{app_type} 不支持切换运行环境"))?;

    let _guard = crate::mode::controller::lock_settled(state.inner(), &app)
        .await
        .map_err(|e| e.to_string())?;
    // 等发行版主目录期间可能切换过环境：拿到锁之后再核对一次接着的是 Windows。
    if let Some(view) = check_active()? {
        return Ok(view);
    }
    let previous = settings::get_parked_env(&app);
    let same_dir = previous
        .as_ref()
        .is_some_and(|parked| parked.dir.as_deref() == Some(dir.as_str()));
    if previous.is_some() && !same_dir {
        // 换了一个发行版：上一个停放环境的状态和设备文件不属于新目录。
        crate::mode::state::drop_parked(&DeviceStore::for_device(), app.as_str())
            .map_err(|e| e.to_string())?;
        app_env::set_aside_parked_files(&DeviceStore::for_device(), &app)
            .map_err(|e| e.to_string())?;
    }
    settings::set_parked_env(
        &app,
        Some(ParkedEnv {
            dir: Some(dir),
            current_provider: previous
                .filter(|_| same_dir)
                .and_then(|parked| parked.current_provider),
        }),
    )
    .map_err(|e| e.to_string())?;
    if app_env::detect_distro().is_none() {
        settings::set_wsl_detect_distro(Some(&distro)).map_err(|e| e.to_string())?;
    }
    Ok(app_env::app_env_view(&app))
}

/// 不再管停放的那个环境。接着的环境要先切走才能断开。
#[tauri::command]
pub async fn disconnect_app_env(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<AppEnvView, String> {
    let app = env_app(&app_type)?;
    let _guard = crate::mode::controller::lock_settled(state.inner(), &app)
        .await
        .map_err(|e| e.to_string())?;
    if settings::get_parked_env(&app).is_none() {
        return Err(format!(
            "{app_type} 没有停放的运行环境；要断开正在用的 WSL，先切回 Windows"
        ));
    }
    settings::set_parked_env(&app, None).map_err(|e| e.to_string())?;
    crate::mode::state::drop_parked(&DeviceStore::for_device(), app.as_str())
        .map_err(|e| e.to_string())?;
    app_env::set_aside_parked_files(&DeviceStore::for_device(), &app).map_err(|e| e.to_string())?;
    Ok(app_env::app_env_view(&app))
}
