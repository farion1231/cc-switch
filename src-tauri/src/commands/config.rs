use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::app_config::AppType;
use crate::codex_config;
use crate::config::{self, ConfigStatus};
use crate::store::AppState;

use std::str::FromStr;

#[tauri::command]
pub async fn get_config_status(
    state: State<'_, AppState>,
    app: String,
    workbuddy_edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
) -> Result<ConfigStatus, String> {
    match AppType::from_str(&app)? {
        AppType::Claude => Ok(config::get_claude_config_status()),
        AppType::ClaudeDesktop => {
            let status = crate::claude_desktop_config::get_status(
                state.db.as_ref(),
                state.proxy_service.is_running().await,
            )?;
            Ok(ConfigStatus {
                exists: status.configured,
                path: status.config_library_path.unwrap_or_default(),
            })
        }
        AppType::Codex => {
            let auth_path = codex_config::get_codex_auth_path();
            let config_text = codex_config::read_codex_config_text().unwrap_or_default();
            let exists = auth_path.exists() || !config_text.trim().is_empty();
            let path = codex_config::get_codex_config_dir()
                .to_string_lossy()
                .to_string();

            Ok(ConfigStatus { exists, path })
        }
        AppType::Gemini => {
            let env_path = crate::gemini_config::get_gemini_env_path();
            let exists = env_path.exists();
            let path = crate::gemini_config::get_gemini_dir()
                .to_string_lossy()
                .to_string();

            Ok(ConfigStatus { exists, path })
        }
        AppType::GrokBuild => Ok(crate::grok_config::config_status()),
        AppType::OpenCode => {
            let config_path = crate::opencode_config::get_opencode_config_path()?;
            let exists = config_path.try_exists().map_err(|e| e.to_string())?;
            let path = crate::opencode_config::get_opencode_dir()
                .to_string_lossy()
                .to_string();

            Ok(ConfigStatus { exists, path })
        }
        AppType::OpenClaw => {
            let config_path = crate::openclaw_config::get_openclaw_config_path();
            let exists = config_path.exists();
            let path = crate::openclaw_config::get_openclaw_dir()
                .to_string_lossy()
                .to_string();

            Ok(ConfigStatus { exists, path })
        }
        AppType::Hermes => {
            let config_path = crate::hermes_config::get_hermes_config_path();
            let exists = config_path.exists();
            let path = crate::hermes_config::get_hermes_dir()
                .to_string_lossy()
                .to_string();

            Ok(ConfigStatus { exists, path })
        }
        AppType::Dsh => {
            let file = crate::dsh_config::config_path();
            Ok(ConfigStatus {
                exists: file.exists(),
                path: file.to_string_lossy().to_string(),
            })
        }
        AppType::Kimi => {
            let file = crate::kimi_config::config_path();
            Ok(ConfigStatus {
                exists: file.exists(),
                path: file.to_string_lossy().to_string(),
            })
        }
        AppType::Mcode => {
            let file = crate::mcode_config::config_path();
            Ok(ConfigStatus {
                exists: file.exists(),
                path: file.parent().unwrap().to_string_lossy().into_owned(),
            })
        }
        AppType::Pi => {
            let config_path = crate::pi_config::get_pi_models_path()?;
            let path = crate::pi_config::get_pi_agent_dir()?
                .to_string_lossy()
                .to_string();
            Ok(ConfigStatus {
                exists: config_path.exists(),
                path,
            })
        }
        AppType::Agy => Ok(crate::agy_config::config_status()),
        AppType::Omp => {
            let config_path = crate::omp_config::get_omp_models_path()?;
            let path = crate::omp_config::get_omp_agent_dir()?
                .to_string_lossy()
                .to_string();
            Ok(ConfigStatus {
                exists: config_path.exists(),
                path,
            })
        }
        AppType::Copilot => {
            let dir = crate::copilot_config::copilot_dir();
            Ok(ConfigStatus {
                exists: dir.exists(),
                path: dir.to_string_lossy().into_owned(),
            })
        }
        AppType::WorkBuddy => {
            let directory = workbuddy_edition
                .map(crate::workbuddy_config::data_dir_for)
                .unwrap_or_else(crate::workbuddy_config::data_dir);
            Ok(ConfigStatus {
                exists: directory.join("models.json").exists()
                    || crate::workbuddy_config::dir_has_workbuddy_data(&directory),
                path: directory.to_string_lossy().into_owned(),
            })
        }
        AppType::Codebuddy => Ok(ConfigStatus {
            exists: crate::codebuddy_config::config_path().exists()
                || crate::codebuddy_config::settings_path().exists(),
            path: crate::codebuddy_config::data_dir()
                .to_string_lossy()
                .into_owned(),
        }),
        AppType::Qoder => {
            let directory = crate::qoder_config::data_dir(crate::qoder_config::current_edition());
            Ok(ConfigStatus {
                exists: directory.join("settings.json").exists(),
                path: directory.to_string_lossy().into_owned(),
            })
        }
        AppType::ZCode => {
            let provider_config = crate::zcode_config::get_zcode_provider_config_path();
            Ok(ConfigStatus {
                exists: provider_config.exists(),
                path: crate::zcode_config::get_zcode_dir()
                    .to_string_lossy()
                    .into_owned(),
            })
        }
        AppType::StepCode => {
            let config_path = crate::stepcode_config::get_stepcode_models_path()?;
            let path = crate::stepcode_config::get_stepcode_config_root()?
                .to_string_lossy()
                .to_string();
            Ok(ConfigStatus {
                exists: config_path.exists(),
                path,
            })
        }
    }
}

/// 本机有没有装这个桌面应用（只查应用本体，不看配置文件）。
#[tauri::command]
pub async fn is_desktop_app_installed(
    app: String,
    workbuddy_edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
) -> Result<bool, String> {
    match AppType::from_str(&app)? {
        AppType::WorkBuddy => {
            let edition =
                workbuddy_edition.unwrap_or_else(crate::workbuddy_config::current_edition);
            tokio::task::spawn_blocking(move || crate::workbuddy_config::is_app_installed(edition))
                .await
                .map_err(|e| format!("检测 {} 失败: {e}", edition.display_name()))
        }
        AppType::ZCode => tokio::task::spawn_blocking(|| {
            if crate::desktop_app::is_installed("ZCode") {
                return true;
            }
            #[cfg(windows)]
            {
                crate::desktop_app::find_windows_scoop_app(&["ZCode.exe"], |exe| {
                    exe.parent()
                        .is_some_and(|dir| !crate::desktop_app::is_vscode_ide(dir))
                })
                .is_some()
            }
            #[cfg(not(windows))]
            {
                false
            }
        })
        .await
        .map_err(|e| format!("检测 ZCode 失败: {e}")),
        other => Err(format!("{} 不支持桌面应用检测", other.as_str())),
    }
}

#[tauri::command]
pub async fn get_agy_desktop_status() -> Result<crate::desktop_app::DesktopAppStatus, String> {
    tokio::task::spawn_blocking(crate::agy_config::desktop_status)
        .await
        .map_err(|e| format!("检测 Antigravity 桌面应用失败: {e}"))
}

#[tauri::command]
pub async fn get_grokbuild_desktop_status(
) -> Result<crate::grok_desktop::GrokBuildDesktopStatus, String> {
    tokio::task::spawn_blocking(crate::grok_desktop::desktop_status)
        .await
        .map_err(|e| format!("检测 Grok Build 桌面应用失败: {e}"))
}

#[tauri::command]
pub async fn get_dsh_desktop_status() -> Result<crate::desktop_app::DesktopAppStatus, String> {
    tokio::task::spawn_blocking(crate::dsh_config::desktop_status)
        .await
        .map_err(|e| format!("检测 DeepSeek Harness 桌面应用失败: {e}"))
}

#[tauri::command]
pub async fn get_opencode_desktop_status() -> Result<crate::desktop_app::DesktopAppStatus, String> {
    tokio::task::spawn_blocking(crate::opencode_config::desktop_status)
        .await
        .map_err(|e| format!("检测 OpenCode 桌面应用失败: {e}"))
}

/// 开着网关、会压过 CC Switch 设置的 Antigravity 系统级配置的路径；没有则为 `None`。
/// 只返回路径，文件里的地址和 Key 不出后端。
#[tauri::command]
pub async fn get_agy_admin_gateway_path() -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(|| {
        crate::agy_config::admin_gateway_path().map(|path| path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| format!("检测 Antigravity 系统级配置失败: {e}"))
}

#[tauri::command]
pub async fn get_config_dir(
    app: String,
    qoder_edition: Option<crate::qoder_config::QoderEdition>,
    workbuddy_edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
) -> Result<String, String> {
    if app == "qoder" {
        if let Some(edition) = qoder_edition {
            return Ok(crate::qoder_config::data_dir(edition)
                .to_string_lossy()
                .into_owned());
        }
    }
    if app == "workbuddy" {
        if let Some(edition) = workbuddy_edition {
            return Ok(crate::workbuddy_config::data_dir_for(edition)
                .to_string_lossy()
                .into_owned());
        }
    }
    Ok(app_config_dir(&app)?.to_string_lossy().to_string())
}

/// 每个应用的配置目录（设置页显示的默认/生效路径）。
fn app_config_dir(app: &str) -> Result<std::path::PathBuf, String> {
    let dir = match AppType::from_str(app)? {
        AppType::Claude => config::get_claude_config_dir(),
        AppType::ClaudeDesktop => crate::claude_desktop_config::get_config_library_path()?,
        AppType::Codex => codex_config::get_codex_config_dir(),
        AppType::Gemini => crate::gemini_config::get_gemini_dir(),
        AppType::GrokBuild => crate::grok_config::get_grok_config_dir(),
        AppType::OpenCode => crate::opencode_config::get_opencode_dir(),
        AppType::OpenClaw => crate::openclaw_config::get_openclaw_dir(),
        AppType::Hermes => crate::hermes_config::get_hermes_dir(),
        AppType::Pi => crate::pi_config::get_pi_agent_dir()?,
        AppType::Dsh => crate::dsh_config::data_dir(),
        AppType::Kimi => crate::kimi_config::data_dir(),
        AppType::Omp => crate::omp_config::get_omp_agent_dir()?,
        AppType::Mcode => crate::mcode_config::config_path()
            .parent()
            .unwrap()
            .to_path_buf(),
        AppType::Agy => crate::agy_config::effective_config_dir(),
        AppType::Copilot => crate::copilot_config::copilot_dir(),
        AppType::WorkBuddy => crate::workbuddy_config::data_dir(),
        AppType::Codebuddy => crate::codebuddy_config::data_dir(),
        AppType::ZCode => crate::zcode_config::get_zcode_dir(),
        AppType::Qoder => crate::qoder_config::data_dir(crate::qoder_config::current_edition()),
        AppType::StepCode => crate::stepcode_config::get_stepcode_config_root()?,
    };

    Ok(dir)
}

#[tauri::command]
pub async fn pick_directory(
    app: AppHandle,
    #[allow(non_snake_case)] defaultPath: Option<String>,
) -> Result<Option<String>, String> {
    let initial = defaultPath
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());

    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut builder = app.dialog().file();
        if let Some(path) = initial {
            builder = builder.set_directory(path);
        }
        builder.blocking_pick_folder()
    })
    .await
    .map_err(|e| format!("弹出目录选择器失败: {e}"))?;

    match result {
        Some(file_path) => {
            let resolved = file_path
                .simplified()
                .into_path()
                .map_err(|e| format!("解析选择的目录失败: {e}"))?;
            Ok(Some(resolved.to_string_lossy().to_string()))
        }
        None => Ok(None),
    }
}

#[tauri::command]
pub async fn open_app_config_folder(handle: AppHandle) -> Result<bool, String> {
    let config_dir = config::get_app_config_dir();

    if !config_dir.exists() {
        std::fs::create_dir_all(&config_dir).map_err(|e| format!("创建目录失败: {e}"))?;
    }

    crate::host_open::open_path(&handle, &config_dir)
        .map_err(|e| format!("打开文件夹失败: {e}"))?;

    Ok(true)
}

/// 在文件管理器中定位应用诊断日志 cc-switch.log；文件还没生成时打开日志目录
#[tauri::command]
pub async fn reveal_app_log_file() -> Result<bool, String> {
    let log_dir = crate::panic_hook::get_log_dir();
    let log_file = log_dir.join("cc-switch.log");

    let target = if log_file.exists() {
        log_file
    } else {
        std::fs::create_dir_all(&log_dir).map_err(|e| format!("创建目录失败: {e}"))?;
        log_dir
    };

    tauri_plugin_opener::reveal_item_in_dir(&target).map_err(|e| format!("打开文件夹失败: {e}"))?;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::get_config_dir;
    use crate::{qoder_config::QoderEdition, test_support::TestHome};

    #[tokio::test]
    #[serial_test::serial]
    async fn qoder_directory_query_can_target_an_unsaved_edition() {
        let home = TestHome::new();
        let global = home
            .path()
            .join("qoder-global")
            .to_string_lossy()
            .into_owned();
        let cn = home.path().join("qoder-cn").to_string_lossy().into_owned();
        let mut settings = crate::settings::get_settings();
        settings.qoder_edition = Some(QoderEdition::Global);
        settings.qoder_config_dir = Some(global.clone());
        settings.qoder_cn_config_dir = Some(cn.clone());
        crate::settings::update_settings(settings).unwrap();

        for (requested, expected) in [
            (Some(QoderEdition::Cn), &cn),
            (Some(QoderEdition::Global), &global),
            (None, &global),
        ] {
            assert_eq!(
                get_config_dir("qoder".into(), requested, None)
                    .await
                    .unwrap(),
                *expected
            );
        }
        assert_eq!(crate::qoder_config::current_edition(), QoderEdition::Global);

        let mut settings = crate::settings::get_settings();
        settings.qoder_edition = Some(QoderEdition::Cn);
        crate::settings::update_settings(settings).unwrap();
        assert_eq!(
            get_config_dir("qoder".into(), None, None).await.unwrap(),
            cn
        );
        assert_eq!(
            get_config_dir("qoder".into(), Some(QoderEdition::Global), None)
                .await
                .unwrap(),
            global
        );
        assert_eq!(crate::qoder_config::current_edition(), QoderEdition::Cn);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn workbuddy_directory_query_can_target_an_unsaved_edition() {
        let home = TestHome::new();
        let cn = home
            .path()
            .join("workbuddy-cn")
            .to_string_lossy()
            .into_owned();
        let global = home
            .path()
            .join("workbuddy-ai")
            .to_string_lossy()
            .into_owned();
        let mut settings = crate::settings::get_settings();
        settings.workbuddy_edition = Some(crate::workbuddy_config::WorkBuddyEdition::Cn);
        settings.workbuddy_config_dir = Some(cn.clone());
        settings.workbuddy_ai_config_dir = Some(global.clone());
        crate::settings::update_settings(settings).unwrap();

        for (requested, expected) in [
            (
                Some(crate::workbuddy_config::WorkBuddyEdition::Global),
                &global,
            ),
            (Some(crate::workbuddy_config::WorkBuddyEdition::Cn), &cn),
            (None, &cn),
        ] {
            assert_eq!(
                get_config_dir("workbuddy".into(), None, requested)
                    .await
                    .unwrap(),
                *expected
            );
        }
        assert_eq!(
            crate::workbuddy_config::current_edition(),
            crate::workbuddy_config::WorkBuddyEdition::Cn
        );

        let mut settings = crate::settings::get_settings();
        settings.workbuddy_edition = Some(crate::workbuddy_config::WorkBuddyEdition::Global);
        crate::settings::update_settings(settings).unwrap();
        assert_eq!(
            get_config_dir("workbuddy".into(), None, None)
                .await
                .unwrap(),
            global
        );
        assert_eq!(
            get_config_dir(
                "workbuddy".into(),
                None,
                Some(crate::workbuddy_config::WorkBuddyEdition::Cn),
            )
            .await
            .unwrap(),
            cn
        );
        assert_eq!(
            crate::workbuddy_config::current_edition(),
            crate::workbuddy_config::WorkBuddyEdition::Global
        );
    }
}
