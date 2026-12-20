//! Tool installation discovery, diagnostic reports and per-CLI preference state.

use super::*;

/// 一次"探测工具安装分布"的结果：枚举到的所有安装 + 各项衍生判定。同时服务两条
/// 路径——诊断展示（`is_conflict`）与升级确认（`needs_confirmation`/`command`/`anchored`）。
/// 字段保持 snake_case（与 `ToolInstallation` 一致），前端按同名读取。
#[derive(Debug, serde::Serialize)]
pub struct ToolInstallationReport {
    pub(super) tool: String,
    /// 该工具枚举到的所有安装。
    pub(super) installs: Vec<ToolInstallation>,
    /// 严阈值：≥2 且(版本分歧或运行态混合)。诊断按钮/自动补诊据此展示冲突。
    pub(super) is_conflict: bool,
    /// 宽阈值：≥2 处。升级确认据此弹窗（升级只动一处，任何多处都该让用户知情）。
    pub(super) needs_confirmation: bool,
    pub(super) confirmation_token: Option<String>,
    /// 锚定后将执行的升级命令。执行时重新生成并核对已确认的安装。
    pub(super) command: String,
    /// 是否成功锚定到某处具体安装。false = 退到裸 fallback 命令（无法确定命令行实际
    /// 命中哪处，或该处无同级 npm）；前端据此给出"默认入口无法确定"的诚实文案。
    pub(super) anchored: bool,
    /// 默认那处是认不出安装渠道的原生可执行文件（见 `UpdateCommand::Unmanaged`）：
    /// 不会执行升级，此时 `command` 为空；前端跳过该工具并提示用原安装方式升级。
    pub(super) unmanaged: bool,
    // The manifest version for the same default installation shown in Apps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) package_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) update_plan: Option<ToolUpdatePlan>,
}

/// 探测各工具的安装分布：枚举所有安装、标记冲突、生成锚定升级命令。只读、无副作用。
/// 诊断按钮、升级前确认、升级后补诊共用此命令，各取所需字段——避免对同一份枚举结果
/// 散落多套下游判定。
#[tauri::command]
pub async fn probe_tool_installations(
    tools: Vec<String>,
    native_only: Option<bool>,
    install_method: Option<InstallMethod>,
    include_latest: Option<bool>,
) -> Result<Vec<ToolInstallationReport>, String> {
    tool_installation_reports(
        tools,
        false,
        native_only.unwrap_or(false),
        install_method,
        include_latest.unwrap_or(false),
    )
    .await
}

pub(super) async fn tool_installation_reports(
    tools: Vec<String>,
    apps_listing: bool,
    native_only: bool,
    install_method: Option<InstallMethod>,
    pin_updates: bool,
) -> Result<Vec<ToolInstallationReport>, String> {
    let requested = normalize_requested_tools(&tools);
    if requested.is_empty() {
        return Err("No supported tools selected".to_string());
    }
    let mut reports: Vec<ToolInstallationReport> = tokio::task::spawn_blocking(move || {
        if install_method.is_some() || apps_listing {
            refresh_manager_bins(
                if matches!(
                    install_method,
                    Some(InstallMethod::Curl | InstallMethod::Powershell)
                ) && requested.contains(&"openclaw")
                {
                    Some(InstallMethod::Npm)
                } else {
                    install_method
                },
            );
        }
        let tools = requested.into_iter();
        // The Apps row already has a signed desktop installation.
        // Independent CLI probes remain available via explicit diagnostics.
        #[cfg(target_os = "macos")]
        let tools = tools.filter(|&tool| {
            !(apps_listing
                && tool == "codex"
                && crate::codex_config::codex_macos_official_installation().is_some())
        });
        #[cfg(not(target_os = "macos"))]
        let _ = apps_listing;
        #[cfg(not(target_os = "windows"))]
        let _ = native_only;

        tools
            .map(|tool| {
                // WSL lifecycle actions resolve inside the configured distro. Windows
                // paths cannot describe that installation or confirm its update plan.
                #[cfg(target_os = "windows")]
                let uses_wsl = !native_only && wsl_distro_for_tool(tool).is_some();
                #[cfg(not(target_os = "windows"))]
                let uses_wsl = false;
                let installs = if uses_wsl {
                    Vec::new()
                } else {
                    enumerate_tool_installations(tool)
                };
                let package_version = default_install(&installs)
                    .filter(|install| !install.runnable)
                    .and_then(|install| {
                        global_node_package_version(tool, Path::new(&install.path), &install.real)
                    });
                let update_plan = default_install(&installs)
                    .and_then(|install| plan_selected_tool_update(tool, install));
                let (update, needs_confirmation) = if uses_wsl {
                    (UpdateCommand::Static(String::new()), false)
                } else {
                    plan_command_for(tool, &installs)
                };
                let (command, anchored, unmanaged) = if let Some(plan) = update_plan.as_ref() {
                    (plan.command.clone(), true, false)
                } else {
                    match update {
                        UpdateCommand::Anchored(command) => (command, true, false),
                        UpdateCommand::Static(command) => (command, false, false),
                        UpdateCommand::Unmanaged => (String::new(), false, true),
                    }
                };
                let is_conflict = is_conflicting(&installs);
                ToolInstallationReport {
                    tool: tool.to_string(),
                    confirmation_token: (!unmanaged
                        && (needs_confirmation
                            || (!apps_listing
                                && !uses_wsl
                                && default_install(&installs).is_some())))
                    .then(|| update_confirmation_token(tool, &command, &installs)),
                    installs,
                    is_conflict,
                    needs_confirmation,
                    command,
                    anchored,
                    unmanaged,
                    package_version,
                    update_plan,
                }
            })
            .collect()
    })
    .await
    .map_err(|e| format!("probe task join error: {e}"))?;
    if pin_updates {
        let client = crate::proxy::http_client::get();
        for report in &mut reports {
            let Some(plan) = report
                .update_plan
                .as_ref()
                .filter(|p| is_node_package_manager_source(&p.source))
            else {
                continue;
            };
            let Some(install) = report
                .installs
                .iter()
                .find(|i| i.path == plan.path && i.runnable)
            else {
                continue;
            };
            let latest = latest_version_for_installation(
                &client,
                &report.tool,
                Path::new(&install.path),
                &install.real,
                install.version.as_deref(),
            )
            .await;
            report.update_plan = latest
                .as_deref()
                .filter(|v| !tool_version::version_is_prerelease(v))
                .and_then(|target| {
                    plan_selected_tool_update_for_version(&report.tool, install, Some(target))
                });
            if let Some(plan) = &report.update_plan {
                report.command = plan.command.clone();
                report.confirmation_token = Some(update_confirmation_token(
                    &report.tool,
                    &report.command,
                    &report.installs,
                ));
            } else {
                report.command.clear();
                report.unmanaged = true;
                report.confirmation_token = None;
            }
        }
    }
    Ok(reports)
}

/// 「应用」页的安装概览：每个工具装在哪几处、来源和命令行默认那处。只定位、不跑命令，
/// 用来在版本探测回来之前先把工具分进「已安装 / 未安装」。
#[derive(Debug, serde::Serialize)]
pub struct ToolInstallationOverview {
    pub(super) tool: &'static str,
    pub(super) installs: Vec<ToolInstallLocation>,
    #[cfg(target_os = "macos")]
    pub(super) desktop_installed: bool,
    /// 这个工具跑在 WSL 里：本机清单说明不了 WSL 里装没装，前端等版本探测再分组。
    pub(super) is_wsl: bool,
}

/// 「应用」页展示路径、来源和多处安装。和升级前的预检是同一份定位，但不对每处安装跑
/// `--version`（那一步留给诊断和升级预检），打开页面不必等每个命令行工具启动一遍。
/// 各工具的定位各要开一个登录 shell / `where`，互不依赖，并发进行。
#[tauri::command]
pub async fn list_tool_installations(
    tools: Vec<String>,
) -> Result<Vec<ToolInstallationOverview>, String> {
    let requested = normalize_requested_tools(&tools);
    let tasks = requested.into_iter().map(|tool| {
        tokio::task::spawn_blocking(move || ToolInstallationOverview {
            tool,
            installs: list_tool_install_locations(tool),
            #[cfg(target_os = "macos")]
            desktop_installed: tool == "codex"
                && crate::codex_config::codex_macos_official_installation().is_some(),
            is_wsl: tool_runs_in_wsl(tool),
        })
    });
    futures::future::join_all(tasks)
        .await
        .into_iter()
        .map(|result| result.map_err(|e| format!("installation listing task join error: {e}")))
        .collect()
}

#[tauri::command]
pub async fn get_tool_installation_reports(
    tools: Vec<String>,
) -> Result<Vec<ToolInstallationReport>, String> {
    tool_installation_reports(tools, true, false, None, false).await
}

pub(crate) fn tool_uses_cli_preference(tool: &str) -> bool {
    matches!(
        tool,
        "claude"
            | "codex"
            | "grok"
            | "opencode"
            | "openclaw"
            | "pi"
            | "mcode"
            | "agy"
            | "qoder"
            | "qodercn"
    )
}

pub(crate) fn supports_cli_preference(tool: &str) -> bool {
    let supported = tool_uses_cli_preference(tool);
    #[cfg(target_os = "windows")]
    return supported && wsl_distro_for_tool(tool).is_none();
    #[cfg(not(target_os = "windows"))]
    supported
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CliSelection {
    Automatic,
    Explicit,
    Bundled,
    Unavailable,
    Disabled,
    Ambiguous,
    Unknown,
}

#[derive(Debug, serde::Serialize)]
pub struct PreferredToolInstallation {
    pub(super) supported: bool,
    pub(super) bundled_available: bool,
    pub(super) path: Option<String>,
    pub(super) disabled_paths: Vec<String>,
    pub(super) disabled_real_paths: Vec<PathBuf>,
    pub(super) selected_path: Option<String>,
    pub(super) selected_real_path: Option<String>,
    pub(super) selection: CliSelection,
}

pub(crate) fn preferred_tool_installation(tool: &str) -> PreferredToolInstallation {
    let (path, disabled_paths) = crate::settings::cli_installation_policy(tool);
    let supported = supports_cli_preference(tool);
    let bundled = supported.then(|| verified_bundled_cli(tool)).flatten();
    let bundled_available = bundled.is_some();
    // Explicit bundle preference is macOS-only; runtime fallback also exists on Windows and Linux.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let runtime_bundle = supported.then(|| runtime_bundled_cli(tool)).flatten();
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let runtime_bundle = bundled.clone();
    let bundled_real = runtime_bundle
        .as_ref()
        .and_then(|path| path.canonicalize().ok());
    let (selected_path, mut selection) = if supported {
        let deadline = CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT));
        match resolve_cli_installation(
            tool,
            deadline,
            path.as_deref(),
            &disabled_paths,
            || runtime_bundle,
            |path| cli_installation_is_runnable(path, deadline),
        ) {
            Ok((selected, selection)) => (Some(selected), selection),
            Err(CliLookupError::Missing | CliLookupError::Unrunnable) => {
                (None, CliSelection::Unavailable)
            }
            Err(CliLookupError::Disabled) => (None, CliSelection::Disabled),
            Err(CliLookupError::Ambiguous) => (None, CliSelection::Ambiguous),
            Err(CliLookupError::Probe(_)) => (None, CliSelection::Unknown),
        }
    } else {
        (None, CliSelection::Unknown)
    };
    let selected_real = selected_path
        .as_ref()
        .and_then(|path| path.canonicalize().ok());
    if matches!(selection, CliSelection::Automatic)
        && bundled_real.is_some()
        && bundled_real == selected_real
    {
        selection = CliSelection::Bundled;
    }
    let selected_real_path = selected_real.map(|path| path.to_string_lossy().into_owned());
    let disabled_real_paths = disabled_paths
        .iter()
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .filter_map(|path| path.canonicalize().ok())
        .collect();
    let selected_path = selected_path.map(|path| path.to_string_lossy().into_owned());
    PreferredToolInstallation {
        supported,
        bundled_available,
        path,
        disabled_paths,
        disabled_real_paths,
        selected_path,
        selected_real_path,
        selection,
    }
}

#[tauri::command]
pub async fn get_preferred_tool_installation(
    tool: String,
) -> Result<PreferredToolInstallation, String> {
    tokio::task::spawn_blocking(move || preferred_tool_installation(&tool))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn set_preferred_tool_installation(
    tool: String,
    path: Option<String>,
    enabled: Option<bool>,
) -> Result<PreferredToolInstallation, String> {
    if known_tool(&tool).is_none() {
        return Err("Unsupported tool".into());
    }
    if enabled.is_some() && path.is_none() {
        return Err("Select an installation to change its status.".into());
    }
    tokio::task::spawn_blocking(move || {
        if let Some(path) = &path {
            if !supports_cli_preference(&tool) {
                return Err("This environment does not support a CLI preference.".into());
            }
            let available = if path == BUNDLED_CLI_PREFERENCE {
                enabled.is_none() && verified_bundled_cli(&tool).is_some()
            } else {
                is_discovered_tool_launcher(&tool, Path::new(path))
                    && (enabled.is_some()
                        || enumerate_tool_installations(&tool)
                            .iter()
                            .any(|entry| entry.path == *path && entry.runnable))
            };
            if !available {
                return Err("The selected CLI is no longer available.".into());
            }
        }
        crate::settings::set_cli_installation_policy(tool.clone(), path, enabled)
            .map_err(|error| error.to_string())?;
        Ok(preferred_tool_installation(&tool))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Signed official desktop apps own their updates; installation is independent of configuration.
#[derive(serde::Serialize)]
pub struct OfficialDesktopInstallation {
    pub(super) path: PathBuf,
    pub(super) version: Option<String>,
}

pub(super) async fn official_desktop_installation(
    name: &'static str,
    identifier: &'static str,
    team: &'static str,
) -> Option<OfficialDesktopInstallation> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(move || {
            let paths = std::iter::once(PathBuf::from("/Applications").join(name))
                .chain(dirs::home_dir().map(|home| home.join("Applications").join(name)));
            let path = paths.filter(|path| path.is_dir()).find(|path| {
                crate::config::macos_has_developer_signature(path, identifier, team)
            })?;
            let version = plist::Value::from_file(path.join("Contents/Info.plist"))
                .ok()
                .and_then(|info| {
                    info.as_dictionary()?
                        .get("CFBundleShortVersionString")?
                        .as_string()
                        .map(str::to_owned)
                });
            Some(OfficialDesktopInstallation { path, version })
        })
        .await
        .ok()
        .flatten()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (name, identifier, team);
        None
    }
}

#[tauri::command]
pub async fn get_official_claude_desktop_installation() -> Option<OfficialDesktopInstallation> {
    official_desktop_installation("Claude.app", "com.anthropic.claudefordesktop", "Q6L2SF6YDW")
        .await
}

#[tauri::command]
pub async fn get_official_workbuddy_installation(
    edition: crate::workbuddy_config::WorkBuddyEdition,
) -> Option<OfficialDesktopInstallation> {
    for name in edition.mac_app_bundle_names() {
        if let Some(installation) =
            official_desktop_installation(name, edition.mac_bundle_id(), "FN2V63AD2J").await
        {
            return Some(installation);
        }
    }
    None
}

/// 这个工具的配置目录是不是指向 WSL（只有 Windows 上会是）。
pub(crate) fn tool_runs_in_wsl(tool: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        wsl_distro_for_tool(tool).is_some()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = tool;
        false
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn wsl_distro_for_tool(tool: &str) -> Option<String> {
    let override_dir = match known_tool(tool)?.id {
        "qoder" => {
            crate::settings::get_qoder_override_dir(crate::qoder_config::QoderEdition::Global)?
        }
        "qodercn" => {
            crate::settings::get_qoder_override_dir(crate::qoder_config::QoderEdition::Cn)?
        }
        id => {
            let app = id.parse::<crate::app_config::AppType>().ok()?;
            crate::settings::get_override_dir(&app)?
        }
    };

    wsl_distro_from_path(&override_dir)
}

/// 从 UNC 路径中提取 WSL 发行版名称
/// 支持 `\\wsl$\Ubuntu\...` 和 `\\wsl.localhost\Ubuntu\...` 两种格式
#[cfg(target_os = "windows")]
pub(crate) fn wsl_distro_from_path(path: &Path) -> Option<String> {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    match prefix.kind() {
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            let server_name = server.to_string_lossy();
            if server_name.eq_ignore_ascii_case("wsl$")
                || server_name.eq_ignore_ascii_case("wsl.localhost")
            {
                let distro = share.to_string_lossy().to_string();
                if !distro.is_empty() {
                    return Some(distro);
                }
            }
            None
        }
        _ => None,
    }
}

#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}
