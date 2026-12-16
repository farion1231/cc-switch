//! Antigravity CLI (`agy`) 的 live 配置。
//!
//! 供应商切换写 `~/.gemini/config/config.json` 顶层的 Enterprise Gateway（`gateway`、
//! `models`、`caCertPath`），CLI 和桌面版都读它；投影在 `live/project/agy.rs`，写入在
//! `services/provider/agy_direct.rs`。这里管路径、live 导入和卡片的「打开终端」：
//!
//! - **官方登录卡**：在用户自己的 `~/.gemini` 下执行 `agy --model=<显示名>`（没设模型就是
//!   `agy`），模型只对这次会话生效。登录凭据由 agy 自己保管（不在 `~/.gemini` 里）。
//! - **第三方 Key 卡**：`agy --gemini_dir=<私有目录>`，私有目录在 `~/.cc-switch/agy/<供应商>/`。
//!   它的 `config/` 是真目录，共享的 `~/.gemini/config` 里除 `config.json` 外每一项都链回去
//!   （MCP、Skills、插件照常共享），`config/config.json` 是共享那份加上这张卡的网关，所以
//!   这个终端固定用这张卡。`AGY_LLM_GATEWAY_*` 等环境变量会逐字段压过文件，启动时一律清掉。
//!
//! 真实的 `~/.gemini/antigravity-cli/settings.json` 一律不写，模型由 agy 自己的 `/model` 管。
//! 唯一的例外是撤掉 #8268 测试版留下的 `modelProvider`：测试版还装过包装脚本、改过 shell
//! 启动文件，启动时由 [`remove_legacy_launcher`] 只删带标记的内容。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use crate::config::{
    atomic_write_private, get_app_config_dir, get_home_dir, write_text_file, ConfigStatus,
};
use crate::error::AppError;
use crate::live::patch::json::JsonPatch;
use crate::live::patch::{KeyPath, LivePatch};
use crate::sync_utils::MutexExt;

/// 设置里为 Antigravity 指定的覆盖根目录（规范化掉 `antigravity-cli` / `antigravity` /
/// `config` 子目录）；未设置时返回 `None`（使用原生默认 `~/.gemini`）。
pub(crate) fn override_root_dir() -> Option<PathBuf> {
    crate::settings::get_override_dir(&crate::app_config::AppType::Agy)
        .map(|dir| agy_root_from_override(&dir))
}

/// Antigravity 根目录：优先使用设置里的 `agy_config_dir`（指向 `antigravity-cli` /
/// `antigravity` / `config` 子目录时自动回退到其上级目录），未设置时为 `~/.gemini`。
pub(crate) fn agy_root_dir() -> PathBuf {
    override_root_dir().unwrap_or_else(|| get_home_dir().join(".gemini"))
}

fn agy_root_from_override(dir: &Path) -> PathBuf {
    let is_subdir = dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "antigravity-cli" | "antigravity" | "config"));
    if is_subdir {
        if let Some(parent) = dir.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            return parent.to_path_buf();
        }
    }
    dir.to_path_buf()
}

/// `~/.gemini/antigravity-cli`
pub fn agy_dir() -> PathBuf {
    agy_root_dir().join("antigravity-cli")
}

/// `~/.gemini/antigravity`：Antigravity 桌面应用的数据目录（会话、状态、内置插件）。
pub fn desktop_dir() -> PathBuf {
    agy_root_dir().join("antigravity")
}

/// `~/.gemini/config`：CLI、桌面版和 IDE 共用的 MCP / Skills / 提示词 / 插件配置目录。
pub fn customizations_dir() -> PathBuf {
    agy_root_dir().join("config")
}

/// `~/.gemini/config/config.json`：CLI 和桌面版都从这里读 Enterprise Gateway 的
/// `gateway` / `models`（切换式写入的唯一文件，见 `live::project::agy`）。
pub fn gateway_config_path() -> PathBuf {
    customizations_dir().join("config.json")
}

pub fn settings_path() -> PathBuf {
    agy_dir().join("settings.json")
}

/// Antigravity 配置目录状态：已初始化 CLI 时保持指向 `~/.gemini/antigravity-cli`；
/// 仅安装桌面版或已写入共享配置时指向 `~/.gemini/config`（或 `~/.gemini/antigravity`），
/// 避免仅装桌面版的用户被误判未配置或打开空的 `antigravity-cli` 目录。
pub fn config_status() -> ConfigStatus {
    resolve_config_status_in(&agy_dir(), &desktop_dir(), &customizations_dir())
}

/// 「打开配置文件夹」与 `get_config_dir("agy")` 使用的有效目录。
pub fn effective_config_dir() -> PathBuf {
    resolve_config_dir_in(&agy_dir(), &desktop_dir(), &customizations_dir())
}

fn has_shared_customizations(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    ["config.json", "mcp_config.json", "AGENTS.md"]
        .iter()
        .any(|file| dir.join(file).is_file())
        || ["skills", "plugins"]
            .iter()
            .any(|sub| dir.join(sub).is_dir())
}

fn resolve_config_dir_in(cli_dir: &Path, desktop_dir: &Path, customizations_dir: &Path) -> PathBuf {
    if cli_dir.join("settings.json").is_file() {
        return cli_dir.to_path_buf();
    }
    if desktop_dir.is_dir() {
        return if customizations_dir.is_dir() {
            customizations_dir.to_path_buf()
        } else {
            desktop_dir.to_path_buf()
        };
    }
    if has_shared_customizations(customizations_dir) {
        return customizations_dir.to_path_buf();
    }
    if cli_dir.is_dir() {
        return cli_dir.to_path_buf();
    }
    customizations_dir.to_path_buf()
}

fn resolve_config_status_in(
    cli_dir: &Path,
    desktop_dir: &Path,
    customizations_dir: &Path,
) -> ConfigStatus {
    let dir = resolve_config_dir_in(cli_dir, desktop_dir, customizations_dir);
    let exists = cli_dir.join("settings.json").is_file()
        || desktop_dir.is_dir()
        || has_shared_customizations(customizations_dir);
    ConfigStatus {
        exists,
        path: dir.to_string_lossy().into_owned(),
    }
}

/// Antigravity 桌面应用的本机安装状态（仅本机检测，不联网）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgyDesktopStatus {
    pub supported: bool,
    pub installed: bool,
    pub version: Option<String>,
    pub install_path: Option<String>,
    pub data_dir_exists: bool,
}

pub fn desktop_status() -> AgyDesktopStatus {
    let data_dir_exists = desktop_dir().is_dir();
    if !cfg!(any(target_os = "macos", windows, target_os = "linux")) {
        return AgyDesktopStatus {
            supported: false,
            installed: false,
            version: None,
            install_path: None,
            data_dir_exists,
        };
    }
    let detected = detect_current_platform_desktop();
    let (installed, install_path, version) = match detected {
        Some((path, version)) => (true, Some(path.to_string_lossy().into_owned()), version),
        None => (false, None, None),
    };
    AgyDesktopStatus {
        supported: true,
        installed,
        version,
        install_path,
        data_dir_exists,
    }
}

/// Antigravity 桌面端能直接启动的入口：检测到的路径是可执行文件（Windows/Linux）或
/// `.app` bundle（macOS）时返回它；只检测到用户数据目录（桌面端装在非标准位置）时返回
/// `None`，启动交给用户手动。桌面端登录与 CLI 共用钥匙串，用它给「添加账号」当登录入口。
pub fn desktop_launch_target() -> Option<PathBuf> {
    let (path, _) = detect_current_platform_desktop()?;
    is_launchable_desktop_path(&path).then_some(path)
}

/// 检测到的路径能不能直接启动：macOS 的 `.app` bundle（目录）、Windows/Linux 的可执行文件。
fn is_launchable_desktop_path(path: &Path) -> bool {
    if cfg!(target_os = "macos") {
        return path.is_dir()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
    }
    path.is_file()
}

fn sanitize_desktop_version(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let version = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if version.is_empty()
        || version.len() > 64
        || version.chars().any(char::is_control)
        || !version.starts_with(|c: char| c.is_ascii_digit())
    {
        return None;
    }
    Some(version.to_string())
}

/// Windows 卸载注册表里的 DisplayName 是否属于 Antigravity 桌面应用（排除 Antigravity IDE / CLI）。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn is_agy_desktop_display_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("antigravity") {
        return true;
    }
    let Some(rest) = trimmed
        .get(..12)
        .filter(|prefix| prefix.eq_ignore_ascii_case("antigravity "))
        .map(|_| trimmed[12..].trim())
    else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    if rest.eq_ignore_ascii_case("desktop") {
        return true;
    }
    let version_part = rest
        .strip_prefix('v')
        .or_else(|| rest.strip_prefix('V'))
        .unwrap_or(rest);
    version_part.starts_with(|c: char| c.is_ascii_digit())
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn strip_wrapping_quotes(raw: &str) -> &str {
    raw.trim().trim_matches('"').trim()
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn parse_display_icon_exe(raw: &str) -> Option<PathBuf> {
    let trimmed = strip_wrapping_quotes(raw);
    let path_str = match trimmed.rsplit_once(',') {
        Some((head, idx))
            if !idx.is_empty()
                && idx
                    .trim()
                    .trim_start_matches('-')
                    .chars()
                    .all(|c| c.is_ascii_digit()) =>
        {
            strip_wrapping_quotes(head)
        }
        _ => trimmed,
    };
    if path_str.is_empty() {
        return None;
    }
    let path = PathBuf::from(path_str);
    let is_agy_exe = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("antigravity.exe"));
    is_agy_exe.then_some(path)
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn parse_uninstall_dir(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_str = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split_once('"')?.0
    } else {
        trimmed.split_whitespace().next()?
    };
    Path::new(exe_str).parent().map(Path::to_path_buf)
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn windows_exe_candidates_from_registry(
    display_icon: Option<&str>,
    install_location: Option<&str>,
    uninstall_string: Option<&str>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = display_icon.and_then(parse_display_icon_exe) {
        candidates.push(path);
    }
    if let Some(dir) = install_location
        .map(strip_wrapping_quotes)
        .filter(|s| !s.is_empty())
    {
        candidates.push(PathBuf::from(dir).join("Antigravity.exe"));
    }
    if let Some(dir) = uninstall_string.and_then(parse_uninstall_dir) {
        candidates.push(dir.join("Antigravity.exe"));
    }
    candidates
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[derive(Debug, Clone)]
struct WindowsUninstallEntry {
    display_name: String,
    display_version: Option<String>,
    display_icon: Option<String>,
    install_location: Option<String>,
    uninstall_string: Option<String>,
}

/// VS Code 系 Antigravity IDE 安装目录包含 `resources/app/product.json`，
/// 用于与 Antigravity 2.0 桌面应用（Electron `app.asar`）区分，避免误识别。
#[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
fn is_vscode_ide_dir(dir: &Path) -> bool {
    dir.join("resources")
        .join("app")
        .join("product.json")
        .is_file()
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn is_valid_windows_desktop_exe(exe: &Path) -> bool {
    exe.is_file() && exe.parent().is_some_and(|dir| !is_vscode_ide_dir(dir))
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn version_from_display_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    let rest = trimmed
        .get(..12)
        .filter(|prefix| prefix.eq_ignore_ascii_case("antigravity "))
        .map(|_| trimmed[12..].trim())?;
    sanitize_desktop_version(rest)
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn detect_windows_desktop(
    registry_entries: &[WindowsUninstallEntry],
    standard_exes: &[PathBuf],
) -> Option<(PathBuf, Option<String>)> {
    let mut fallback_version: Option<String> = None;
    for entry in registry_entries {
        if !is_agy_desktop_display_name(&entry.display_name) {
            continue;
        }
        let version = entry
            .display_version
            .as_deref()
            .and_then(sanitize_desktop_version)
            .or_else(|| version_from_display_name(&entry.display_name));
        let candidates = windows_exe_candidates_from_registry(
            entry.display_icon.as_deref(),
            entry.install_location.as_deref(),
            entry.uninstall_string.as_deref(),
        );
        for candidate in &candidates {
            if is_valid_windows_desktop_exe(candidate) {
                return Some((candidate.clone(), version));
            }
        }
        // 只在注册表项未记录明确路径时，才把版本号留给默认路径兜底；
        // 明确指向旧路径但文件已不存在的残留项不能污染新安装的版本号。
        if candidates.is_empty() && fallback_version.is_none() {
            fallback_version = version;
        }
    }
    for exe in standard_exes {
        if is_valid_windows_desktop_exe(exe) {
            return Some((exe.clone(), fallback_version));
        }
    }
    None
}

/// 从 macOS `Info.plist` XML 提取 `CFBundleShortVersionString`。二进制 plist 返回 `None`。
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn parse_info_plist_version(content: &str) -> Option<String> {
    if content.starts_with("bplist") {
        return None;
    }
    let key_tag = "<key>CFBundleShortVersionString</key>";
    let after_key = content.split_once(key_tag)?.1;
    let after_open = after_key.split_once("<string>")?.1;
    let value = after_open.split_once("</string>")?.0;
    sanitize_desktop_version(value)
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn detect_macos_desktop(bundles: &[PathBuf]) -> Option<(PathBuf, Option<String>)> {
    for bundle in bundles {
        let plist_path = bundle.join("Contents").join("Info.plist");
        let is_ide_bundle = bundle
            .join("Contents")
            .join("Resources")
            .join("app")
            .join("product.json")
            .is_file();
        if bundle.is_dir() && plist_path.is_file() && !is_ide_bundle {
            let version = fs::read_to_string(&plist_path)
                .ok()
                .and_then(|xml| parse_info_plist_version(&xml));
            return Some((bundle.clone(), version));
        }
    }
    None
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn is_electron_desktop_dir(dir: &Path) -> bool {
    if is_vscode_ide_dir(dir) {
        return false;
    }
    let resources = dir.join("resources");
    resources.join("app.asar").is_file() || resources.join("app-update.yml").is_file()
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn read_package_json_version(exe: &Path) -> Option<String> {
    let pkg = exe
        .parent()?
        .join("resources")
        .join("app")
        .join("package.json");
    let raw = fs::read_to_string(&pkg).ok()?;
    let json: Value = serde_json::from_str(&raw).ok()?;
    json.get("version")
        .and_then(Value::as_str)
        .and_then(sanitize_desktop_version)
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn detect_linux_desktop(
    bin_candidates: &[PathBuf],
    user_data_dirs: &[PathBuf],
) -> Option<(PathBuf, Option<String>)> {
    for bin in bin_candidates {
        if !bin.is_file() {
            continue;
        }
        let resolved = fs::canonicalize(bin).unwrap_or_else(|_| bin.clone());
        let Some(install_dir) = resolved.parent() else {
            continue;
        };
        if !is_electron_desktop_dir(install_dir) {
            continue;
        }
        let version = read_package_json_version(&resolved);
        return Some((bin.clone(), version));
    }
    for dir in user_data_dirs {
        // 仅认 Antigravity 2.0 桌面版独有的 app_storage.json，并排除 VS Code IDE（User/settings.json）。
        let is_vscode_user_data = dir.join("User").join("settings.json").is_file();
        if dir.join("app_storage.json").is_file() && !is_vscode_user_data {
            return Some((dir.clone(), None));
        }
    }
    None
}

#[cfg(windows)]
fn read_windows_uninstall_entries() -> Vec<WindowsUninstallEntry> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let roots = [
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];
    let mut entries = Vec::new();
    for (hive, subkey) in roots {
        let Ok(parent) = RegKey::predef(hive).open_subkey(subkey) else {
            continue;
        };
        for name in parent.enum_keys().flatten() {
            let Ok(item) = parent.open_subkey(&name) else {
                continue;
            };
            let Ok(display_name) = item.get_value::<String, _>("DisplayName") else {
                continue;
            };
            if !is_agy_desktop_display_name(&display_name) {
                continue;
            }
            entries.push(WindowsUninstallEntry {
                display_name,
                display_version: item.get_value::<String, _>("DisplayVersion").ok(),
                display_icon: item.get_value::<String, _>("DisplayIcon").ok(),
                install_location: item.get_value::<String, _>("InstallLocation").ok(),
                uninstall_string: item.get_value::<String, _>("UninstallString").ok(),
            });
        }
    }
    entries
}

fn detect_current_platform_desktop() -> Option<(PathBuf, Option<String>)> {
    #[cfg(windows)]
    {
        let entries = read_windows_uninstall_entries();
        let mut standard_exes = Vec::new();
        if let Some(local_app_data) = dirs::data_local_dir() {
            standard_exes.push(
                local_app_data
                    .join("Programs")
                    .join("antigravity")
                    .join("Antigravity.exe"),
            );
        }
        if let Some(program_files) = std::env::var_os("ProgramFiles").filter(|v| !v.is_empty()) {
            standard_exes.push(
                PathBuf::from(program_files)
                    .join("antigravity")
                    .join("Antigravity.exe"),
            );
        }
        detect_windows_desktop(&entries, &standard_exes)
    }

    #[cfg(target_os = "macos")]
    {
        let bundles = [
            PathBuf::from("/Applications/Antigravity.app"),
            get_home_dir().join("Applications").join("Antigravity.app"),
        ];
        detect_macos_desktop(&bundles)
    }

    #[cfg(target_os = "linux")]
    {
        let home = get_home_dir();
        let bins = [
            PathBuf::from("/opt/Antigravity/antigravity"),
            PathBuf::from("/usr/bin/antigravity"),
            PathBuf::from("/usr/local/bin/antigravity"),
            home.join(".local/bin/antigravity"),
            home.join(".local/share/antigravity/antigravity"),
        ];
        let mut user_data_dirs = Vec::new();
        let in_flatpak = Path::new("/.flatpak-info").exists();
        if !in_flatpak {
            if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
                user_data_dirs.push(PathBuf::from(xdg).join("Antigravity"));
            }
        }
        let default_cfg = home.join(".config").join("Antigravity");
        if !user_data_dirs.contains(&default_cfg) {
            user_data_dirs.push(default_cfg);
        }
        detect_linux_desktop(&bins, &user_data_dirs)
    }

    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    {
        None
    }
}

/// Key 模式各供应商私有 `--gemini_dir` 的上级目录。
pub fn key_profiles_root() -> PathBuf {
    get_app_config_dir().join("agy")
}

/// 某个供应商的私有 `--gemini_dir`。供应商 ID 不是安全的路径段时换成带哈希的名字，
/// 名字要跨版本稳定：会话记录就存在这个目录里。
pub fn key_profile_dir(provider_id: &str) -> PathBuf {
    key_profiles_root().join(profile_dir_name(provider_id))
}

fn profile_dir_name(provider_id: &str) -> String {
    let safe = !provider_id.is_empty()
        && provider_id != "."
        && provider_id != ".."
        && provider_id.len() <= 64
        && provider_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if safe {
        return provider_id.to_string();
    }
    let prefix: String = provider_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    format!("{prefix}-{:016x}", fnv1a(provider_id.as_bytes()))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// 从 live 读回供应商行的形状。`config.json` 里开着网关（带 Key）时读成第三方卡
/// （`env` 放 Key 和地址，其余网关选项放 `gateway`，见 `live::project::agy`）；否则是
/// agy 自己的登录，只读 `settings.json` 里的模型。
pub fn read_live_settings() -> Result<Value, AppError> {
    if let Some(settings) = read_gateway_settings()? {
        return Ok(settings);
    }
    let settings_file = settings_path();
    if !settings_file.exists() {
        return Err(AppError::localized(
            "agy.config.missing",
            "Antigravity 配置文件不存在",
            "Antigravity configuration files are missing",
        ));
    }
    let raw = fs::read(&settings_file).map_err(|e| AppError::io(&settings_file, e))?;
    let settings: Value = serde_json::from_slice(&raw)
        .map_err(|e| AppError::Config(format!("Invalid agy settings.json: {e}")))?;
    let model = settings.get("model").cloned().filter(|v| !v.is_null());
    Ok(json!({
        "env": {},
        "config": {
            "model": { "name": model.unwrap_or(Value::Null) }
        }
    }))
}

/// `config.json` 里开着的网关读回成行；没有文件、没开网关或没有 Key 时为 `None`。
/// 投影时自动补的 `x-goog-api-key`（值就是 Key）不读回，下次投影会再补上。直连 Google 的 Key 只在
/// 这个头里（`apiKey` 为空），从头里取。
fn read_gateway_settings() -> Result<Option<Value>, AppError> {
    use crate::live::project::agy as project;
    let path = gateway_config_path();
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(AppError::io(&path, error)),
    };
    let doc: Value = serde_json::from_slice(&raw)
        .map_err(|e| AppError::Config(format!("Invalid agy config.json: {e}")))?;
    let Some(gateway) = doc.get("gateway").and_then(Value::as_object) else {
        return Ok(None);
    };
    let text = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    let url = text(gateway.get("url"));
    let protocol = text(gateway.get("wireProtocol"));
    let custom_headers = gateway.get("customHeaders").and_then(Value::as_object);
    let key = text(gateway.get("apiKey")).or_else(|| {
        let protocol = protocol.as_deref().unwrap_or(project::WIRE_GENAI);
        if !project::key_only_in_goog_header(protocol, url.as_deref()?) {
            return None;
        }
        custom_headers?
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(project::GOOG_API_KEY_HEADER))
            .and_then(|(_, value)| text(Some(value)))
    });
    let Some(key) = key else {
        return Ok(None);
    };
    if gateway.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let mut env = serde_json::Map::new();
    env.insert("GEMINI_API_KEY".into(), json!(key));
    if let Some(url) = url {
        env.insert("GOOGLE_GEMINI_BASE_URL".into(), json!(url));
    }
    let mut options = serde_json::Map::new();
    // 投影只在 genai 协议下自动补 x-goog-api-key，所以也只在 genai 下不读回它。
    let auto_goog_header = protocol
        .as_deref()
        .is_none_or(|protocol| protocol == project::WIRE_GENAI);
    if let Some(protocol) = protocol {
        options.insert("wireProtocol".into(), json!(protocol));
    }
    let headers: serde_json::Map<String, Value> = custom_headers
        .into_iter()
        .flatten()
        .filter(|(name, value)| {
            !(auto_goog_header
                && name.eq_ignore_ascii_case(project::GOOG_API_KEY_HEADER)
                && value.as_str() == Some(&key))
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    if !headers.is_empty() {
        options.insert("customHeaders".into(), Value::Object(headers));
    }
    let models = doc.get("models");
    let ids: Vec<Value> = models
        .and_then(|models| models.get("list"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| text(entry.get("modelId")).map(Value::String))
        .collect();
    // 条目上 agy 认的模型选项原样读回行的 `modelOptions`（投影的逆向，见 live::project::agy）。
    let mut model_options = serde_json::Map::new();
    for entry in models
        .and_then(|models| models.get("list"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = text(entry.get("modelId")) else {
            continue;
        };
        let mut own = serde_json::Map::new();
        if let Some(name) = text(entry.get("displayName")) {
            own.insert("displayName".into(), json!(name));
        }
        for key in ["maxTokens", "maxOutputTokens"] {
            if let Some(value) = entry.get(key).and_then(Value::as_u64).filter(|v| *v > 0) {
                own.insert(key.into(), json!(value));
            }
        }
        for key in ["supportsThinking", "supportsImages"] {
            if entry.get(key).and_then(Value::as_bool) == Some(true) {
                own.insert(key.into(), json!(true));
            }
        }
        if !own.is_empty() {
            model_options.insert(id, Value::Object(own));
        }
    }
    if !ids.is_empty() {
        options.insert("models".into(), Value::Array(ids));
        if !model_options.is_empty() {
            options.insert("modelOptions".into(), Value::Object(model_options));
        }
        if let Some(default) = text(models.and_then(|models| models.get("defaultModelId"))) {
            options.insert("defaultModel".into(), json!(default));
        }
    }
    if let Some(ca) = text(doc.get("caCertPath")) {
        options.insert("caCertPath".into(), json!(ca));
    }
    let mut settings = json!({ "env": env, "config": {} });
    if !options.is_empty() {
        settings["gateway"] = Value::Object(options);
    }
    Ok(Some(settings))
}

/// `config.json` 现在开着网关（启用的是第三方卡）：这时直接跑 `agy` 走的是网关，不是官方登录。
pub(crate) fn live_gateway_enabled() -> bool {
    gateway_enabled_in(&gateway_config_path())
}

/// 本机（非 WSL）`agy` 所读 `config.json` 是否开着网关：当 `agyConfigDir` 指向 WSL UNC 时，
/// Windows 授权中心显式查本机账号应检查 Windows 本地 `~/.gemini/config/config.json`，
/// 避免把 WSL 里的网关开关误算到本机账号上。
pub(crate) fn local_gateway_enabled() -> bool {
    if override_root_dir().is_some_and(|dir| crate::agy_sqlite::needs_local_snapshot(&dir)) {
        gateway_enabled_in(
            &get_home_dir()
                .join(".gemini")
                .join("config")
                .join("config.json"),
        )
    } else {
        live_gateway_enabled()
    }
}

/// 文件里开着网关；没有文件、读不了或解析不了都算没开。
fn gateway_enabled_in(path: &Path) -> bool {
    fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|doc| doc.pointer("/gateway/enabled").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// 管理员下发的系统级配置，普通用户改不了。Antigravity 逐字段合并几处设置，这个文件优先级最高：
/// <https://docs.cloud.google.com/gemini/enterprise/docs/ai-developer-tools/deploy-enterprise-gateway>
fn admin_settings_path() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/Antigravity/admin_settings.json")
    } else if cfg!(windows) {
        std::env::var_os("ProgramData")
            .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from)
            .join("Antigravity")
            .join("admin_settings.json")
    } else {
        PathBuf::from("/etc/antigravity/admin_settings.json")
    }
}

/// 系统级配置开着网关时返回它的路径：这时切换供应商、换回 Google 登录都会被它压过。只读，
/// 只给界面提示用。配置目录在 WSL 里时 agy 读的是 WSL 那边的系统级文件，本机这份不相干。
pub fn admin_gateway_path() -> Option<PathBuf> {
    if crate::config::is_wsl_path(&agy_root_dir()) {
        return None;
    }
    let path = admin_settings_path();
    gateway_enabled_in(&path).then_some(path)
}

/// 行里有 Key：第三方网关卡（从 live 导入时据此定分类）。
pub(crate) fn has_gateway_key(settings: &Value) -> bool {
    AgyProjection::of(settings).is_key_mode()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AgyProjection {
    api_key: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
}

impl AgyProjection {
    fn of(settings: &Value) -> Self {
        let env = settings.get("env");
        let api_key = non_empty(env_string(env, "GEMINI_API_KEY"));
        let base_url = non_empty(env_string(env, "GOOGLE_GEMINI_BASE_URL"));
        let model = non_empty(
            settings
                .pointer("/config/model/name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| env_string(env, "GEMINI_MODEL")),
        );
        Self {
            api_key,
            base_url,
            model,
        }
    }

    /// 带 Key 才是第三方模式；地址必须和 Key 一起出现（`agy_direct` 已校验）。
    fn is_key_mode(&self) -> bool {
        self.api_key.is_some()
    }
}

fn env_string(env: Option<&Value>, key: &str) -> Option<String> {
    env?.get(key)?.as_str().map(str::to_string)
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty())
}

/// 配置里是否带有值得导入的真实内容（Key、端点或模型）。
pub(crate) fn has_managed_content(settings: &Value) -> bool {
    let projection = AgyProjection::of(settings);
    projection.api_key.is_some() || projection.base_url.is_some() || projection.model.is_some()
}

/// 私有目录里 `settings.json` 的补丁：撤掉旧版写的 `modelProvider: gemini` 和显示名模型。
/// 网关模式下模型来自网关（`config.json` 的 `models` 或网关自己的模型列表）。
fn key_profile_patch() -> JsonPatch {
    JsonPatch {
        remove: vec![KeyPath::new(&["modelProvider"]), KeyPath::new(&["model"])],
        ..JsonPatch::default()
    }
}

/// 撤掉 #8268 测试版写进真实 `settings.json` 的 `modelProvider`，模型和其余键不动。
/// 这是 CC Switch 对真实 `settings.json` 唯一的写入。
pub(crate) fn release_model_provider(
    db: &crate::database::Database,
) -> Result<crate::mode::operation::OperationReport, AppError> {
    use crate::live::engine::LiveFile;
    use crate::mode::operation::{AppWrite, FileChange};
    use crate::mode::state::{op, PendingTarget};
    let write = AppWrite::begin(db, "agy")?;
    let path = settings_path();
    if !path.exists() {
        return write.run(op::APPLY, &[], PendingTarget::default());
    }
    let pre = fs::read(&path).map_err(|e| AppError::io(&path, e))?;
    let mut patch = JsonPatch::default();
    patch.remove.push(KeyPath::new(&["modelProvider"]));
    // 先验证：文件坏了就停。
    patch.apply(&path, Some(&pre)).map_err(AppError::from)?;
    write.run(
        op::APPLY,
        &[FileChange {
            file: LiveFile::private(path),
            patch: &patch,
        }],
        PendingTarget::default(),
    )
}

/// 在终端里启动这张卡要用的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgyLaunch {
    /// 启动时传给 `agy` 的 `--gemini_dir`：Key 卡始终用它的私有目录，官方登录卡仅在设置
    /// 覆盖了根目录时使用该覆盖根目录；未覆盖且为官方卡时为 `None`，直接跑原生 `agy`。
    pub gemini_dir: Option<PathBuf>,
    /// 官方登录卡的 `--model`（显示名，只对这次会话生效）；Key 卡的模型写在私有目录里，为 `None`。
    pub model: Option<String>,
    /// 是否为第三方 Key 卡（用于区分私有 profile 展示与官方卡网关互斥保护）。
    pub key_mode: bool,
    /// 只给这一个 agy 进程的环境变量；`None` 表示要清掉（用户 rc 里可能 export 过）。
    pub env: Vec<(&'static str, Option<String>)>,
}

/// 打开 Key 卡的终端时要清掉的变量：用户 rc 里 export 的会按字段盖过私有目录里的网关
/// （实测请求头还会逐个合并进来），旧版的 Key 变量在网关模式下也没用了。
pub(crate) const LAUNCH_CLEARED_ENV: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_GEMINI_BASE_URL",
    "AGY_LLM_GATEWAY_URL",
    "AGY_LLM_GATEWAY_API_KEY",
    "AGY_LLM_GATEWAY_WIRE_PROTOCOL",
    "AGY_LLM_GATEWAY_MODELS",
    "AGY_LLM_GATEWAY_HEADERS",
    "AGY_LLM_GATEWAY_CA_CERT",
];

/// 准备在终端里启动某张卡：Key 卡会建好（或更新）它的私有目录，网关写在私有目录自己的
/// `config/config.json` 里，不管现在启用的是哪张卡都只用这张卡的网关。
pub(crate) fn prepare_launch(provider_id: &str, settings: &Value) -> Result<AgyLaunch, AppError> {
    let projection = AgyProjection::of(settings);
    if !projection.is_key_mode() {
        return Ok(AgyLaunch {
            gemini_dir: override_root_dir(),
            model: projection.model,
            key_mode: false,
            env: Vec::new(),
        });
    }
    let dir = key_profile_dir(provider_id);
    let gateway = crate::live::project::agy::AgyProjection::of(settings, false);
    prepare_key_profile(&dir, &gateway)?;
    Ok(AgyLaunch {
        gemini_dir: Some(dir),
        model: None,
        key_mode: true,
        env: LAUNCH_CLEARED_ENV
            .iter()
            .map(|name| (*name, None))
            .collect(),
    })
}

fn prepare_key_profile(
    dir: &Path,
    gateway: &crate::live::project::agy::AgyProjection,
) -> Result<(), AppError> {
    let settings = dir.join("antigravity-cli").join("settings.json");
    write_patched(&settings, &key_profile_patch())?;
    prepare_private_config(&dir.join("config"), &customizations_dir(), gateway)
}

/// 读 `path`、打补丁，内容变了才写（0600）。
fn write_patched(path: &Path, patch: &JsonPatch) -> Result<(), AppError> {
    let pre = match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(AppError::io(path, error)),
    };
    let bytes = patch.apply(path, pre.as_deref()).map_err(AppError::from)?;
    if pre.as_deref() != Some(bytes.as_slice()) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
        }
        atomic_write_private(path, &bytes)?;
    }
    Ok(())
}

/// 私有目录的 `config`：共享 `~/.gemini/config` 里的每一项都链回去（MCP、Skills、插件、
/// 提示词照常共享），只有 `config.json` 是私有的一份：共享那份的内容，网关块换成这张卡的。
/// 旧版这里是整个目录的链接，第一次启动时换成真实目录。agy 自己在私有目录里建的东西不动。
fn prepare_private_config(
    private: &Path,
    shared: &Path,
    gateway: &crate::live::project::agy::AgyProjection,
) -> Result<(), AppError> {
    fs::create_dir_all(shared).map_err(|e| AppError::io(shared, e))?;
    if fs::symlink_metadata(private).is_ok_and(|meta| meta.file_type().is_symlink()) {
        remove_link(private)?;
    }
    fs::create_dir_all(private).map_err(|e| AppError::io(private, e))?;

    // When `shared` is a WSL UNC path, Windows cannot create symlinks/junctions into
    // the 9P share that Linux `agy` can follow; the WSL launcher syncs per-entry links
    // inside the distro before `exec agy`. Still write `private/config.json` below.
    if !crate::agy_sqlite::needs_local_snapshot(shared) {
        let mut names = std::collections::HashSet::new();
        for entry in fs::read_dir(shared).map_err(|e| AppError::io(shared, e))? {
            let entry = entry.map_err(|e| AppError::io(shared, e))?;
            let name = entry.file_name();
            if name == "config.json" {
                continue;
            }
            let target = entry.path();
            let link = private.join(&name);
            names.insert(name);
            match fs::symlink_metadata(&link) {
                Ok(meta) if meta.file_type().is_symlink() || is_junction(&link) => {
                    if fs::read_link(&link).ok().as_deref() == Some(target.as_path()) {
                        continue;
                    }
                    remove_link(&link)?;
                }
                Ok(_) => {
                    log::warn!(
                        "agy key profile has its own {}, leaving it as is",
                        link.display()
                    );
                    continue;
                }
                Err(_) => {}
            }
            if target.is_dir() {
                create_dir_link(&target, &link)?;
            } else {
                create_file_link(&target, &link)?;
            }
        }
        // 共享目录里已经没有的项，删掉指向它的旧链接。
        for entry in fs::read_dir(private)
            .map_err(|e| AppError::io(private, e))?
            .flatten()
        {
            let link = entry.path();
            let is_link = fs::symlink_metadata(&link)
                .is_ok_and(|meta| meta.file_type().is_symlink() || is_junction(&link));
            if is_link && !names.contains(&entry.file_name()) {
                remove_link(&link)?;
            }
        }
    }

    let shared_config = shared.join("config.json");
    let base = match fs::read(&shared_config) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(AppError::io(&shared_config, error)),
    };
    let own = private.join("config.json");
    let patch = crate::live::project::agy::direct_patch(None, gateway);
    let bytes = patch.apply(&own, base.as_deref()).map_err(AppError::from)?;
    if fs::read(&own).ok().as_deref() != Some(bytes.as_slice()) {
        atomic_write_private(&own, &bytes)?;
    }
    Ok(())
}

#[cfg(windows)]
fn is_junction(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_junction(_path: &Path) -> bool {
    false
}

#[cfg(unix)]
fn create_file_link(target: &Path, link: &Path) -> Result<(), AppError> {
    std::os::unix::fs::symlink(target, link).map_err(|e| AppError::io(link, e))
}

/// Windows 建文件符号链接要开发者模式，失败时退回硬链接（同一个盘，普通用户也能建）。
#[cfg(windows)]
fn create_file_link(target: &Path, link: &Path) -> Result<(), AppError> {
    if std::os::windows::fs::symlink_file(target, link).is_ok() {
        return Ok(());
    }
    fs::hard_link(target, link).map_err(|e| AppError::io(link, e))
}

#[cfg(unix)]
pub(crate) fn create_dir_link(target: &Path, link: &Path) -> Result<(), AppError> {
    std::os::unix::fs::symlink(target, link).map_err(|e| AppError::io(link, e))
}

/// Windows 建符号链接要开发者模式，失败时退回目录联接（junction），普通用户也能建。
#[cfg(windows)]
pub(crate) fn create_dir_link(target: &Path, link: &Path) -> Result<(), AppError> {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return Ok(());
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| AppError::io(link, e))?;
    if status.success() {
        Ok(())
    } else {
        Err(AppError::Message(format!(
            "无法创建目录链接: {}",
            link.display()
        )))
    }
}

pub(crate) fn remove_link(link: &Path) -> Result<(), AppError> {
    // Windows 上目录符号链接和 junction 要按目录删；Unix 上符号链接按文件删。
    fs::remove_file(link)
        .or_else(|_| fs::remove_dir(link))
        .map_err(|e| AppError::io(link, e))
}

/// 会话页的恢复命令。Key 模式的会话在私有目录里，要带上同一个 `--gemini_dir`；Key 本身
/// 不进命令（命令会被显示和复制），一键恢复时由 [`crate::services::provider::agy_direct::key_resume_target`]
/// 认出私有目录再补上。
pub fn resume_command(gemini_dir: Option<&Path>, conversation: &str) -> String {
    match gemini_dir {
        Some(dir) => format!(
            "agy {} --conversation={conversation}",
            shell_word(&format!("--gemini_dir={}", dir.to_string_lossy()))
        ),
        None => format!("agy --conversation={conversation}"),
    }
}

/// shell 里的一个词：只含安全字符时原样写，否则加单引号。
fn shell_word(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '='));
    if plain {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

/// 在后台跑 agy（查额度、列模型）。Windows 正式版是 GUI 子系统，控制台程序作子进程时
/// 不带 `CREATE_NO_WINDOW` 会另弹一个黑色控制台窗口；同时禁用自动更新，避免后台跑出更新子进程。
///
/// 设置里的全局代理只作用于进程内的 reqwest 客户端；agy（Go）只认 `HTTPS_PROXY` 这类环境变量、
/// 不读系统代理，不传的话从桌面启动时 `/usage` 会直连 Google 超时（#10071）。
pub(crate) fn background_command(bin: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(bin);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    if let Some(url) = crate::proxy::http_client::get_current_proxy_url() {
        let vars = crate::services::claude_account::login::global_proxy_env(&url, true, |key| {
            std::env::var_os(key).is_some()
        });
        for (key, value) in vars {
            command.env(key, value);
        }
    }
    command
}

/// Windows 上判断目标是否为原生 `.exe`（而不是 `.cmd` / `.bat` 包装脚本）。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_windows_native_exe(bin: &Path) -> bool {
    bin.extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

/// 隔离 Windows 后台 `.exe` 子进程的环境，防止 `agy` 经 `PATH` 或当前目录解析并拉起外部控制台程序。
/// `.cmd` / `.bat` 包装脚本可能依赖 `PATH` 查找底层二进制，仅禁止当前目录回退并保留原 `PATH`。
pub(crate) fn isolate_windows_background_exe(command: &mut tokio::process::Command, bin: &Path) {
    #[cfg(windows)]
    {
        command.env("NoDefaultCurrentDirectoryInExePath", "1");
        if is_windows_native_exe(bin) {
            command.env("PATH", "");
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (command, bin);
    }
}

/// 将后台命令的工作目录固定到中性目录，避免继承主进程工作目录时触发额外的仓库探测子进程。
pub(crate) fn apply_neutral_current_dir(command: &mut tokio::process::Command) {
    let temp_dir = std::env::temp_dir();
    if temp_dir.is_dir() {
        command.current_dir(temp_dir);
        return;
    }
    let home_dir = get_home_dir();
    if home_dir.is_dir() {
        command.current_dir(home_dir);
    }
}

/// 定位真实的 `agy`：先 PATH，再常见安装目录，最后问一次登录 shell。
/// 从 Dock / Finder 启动时 PATH 只有系统目录，所以后两步不可省。
/// 旧版测试装的包装脚本永远不会被返回。
pub(crate) fn real_agy_bin() -> Option<PathBuf> {
    real_agy_bin_with_miss_bypass(false)
}

/// 定位真实的 `agy`：命中真实可执行文件时继续复用登录 shell 缓存；
/// 若缓存里记录的是未命中（`None`），绕过 miss TTL 现场重探一次（供「添加账号」显式触发）。
pub(crate) fn real_agy_bin_reprobe_miss() -> Option<PathBuf> {
    real_agy_bin_with_miss_bypass(true)
}

fn real_agy_bin_with_miss_bypass(bypass_miss: bool) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let system_dirs: Vec<PathBuf> = if cfg!(windows) {
        windows_agy_dirs(dirs::data_local_dir(), &get_home_dir())
    } else {
        unix_agy_dirs(&get_home_dir())
    };
    resolve_real_agy_with_miss_bypass(
        &path_var,
        &get_home_dir(),
        &system_dirs,
        !cfg!(test) && cfg!(unix),
        bypass_miss,
    )
}

/// Runtime actions honor the Apps CLI policy without accepting stale installer shims.
pub(crate) fn agy_bin_for_cc_switch() -> Result<Option<PathBuf>, String> {
    agy_bin_for_cc_switch_with(real_agy_bin)
}

pub(crate) fn agy_bin_for_cc_switch_with(
    fallback: impl FnOnce() -> Option<PathBuf>,
) -> Result<Option<PathBuf>, String> {
    let (_, disabled) = crate::settings::cli_installation_policy("agy");
    let deadline =
        crate::commands::CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(10)));
    let mut eligible = |path: &Path| {
        (!cfg!(windows)
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
            && is_real_binary(path)
            && crate::commands::agy_installation_is_runnable(path, deadline)
    };
    match crate::commands::locate_cli_for_cc_switch_typed("agy", deadline, &mut eligible) {
        Ok(path) => Ok(Some(path)),
        Err(crate::commands::CliLookupError::Missing) => Ok(fallback().filter(|path| {
            let real = path.canonicalize().ok();
            !disabled.iter().any(|saved| {
                crate::settings::matches_cli_installation(saved, path, real.as_deref())
            }) && eligible(path)
        })),
        Err(error) => Err(format!(
            "{}; select an enabled CLI in Apps",
            error.into_message("agy")
        )),
    }
}

/// 清空登录 shell 回退缓存后重新定位 `agy`（用户等待期间刚装好 CLI 时用，如「重新打开终端」）。
pub(crate) fn real_agy_bin_fresh() -> Option<PathBuf> {
    *LOGIN_SHELL_CACHE.lock_recover() = None;
    real_agy_bin()
}

/// Windows 上不在 PATH 里的安装位置（GUI 进程的 PATH 常缺用户级条目）：
/// install.ps1 装到 `%LOCALAPPDATA%\agy\bin`；只装了桌面版时 `agy.exe` 在
/// `%USERPROFILE%\.gemini\bin`，安装器不把它加进 PATH（#10105）。
fn windows_agy_dirs(local_data: Option<PathBuf>, home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = local_data
        .map(|dir| dir.join("agy").join("bin"))
        .into_iter()
        .collect();
    dirs.push(home.join(".gemini").join("bin"));
    dirs
}

/// macOS / Linux 上不在 PATH 里的安装位置：Homebrew 的 bin；只装了桌面版时 `agy`
/// 在 `~/.gemini/bin`，桌面版不把它加进 PATH（#10162，与 Windows 的 #10105 同源）。
fn unix_agy_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        home.join(".gemini").join("bin"),
    ]
}

#[cfg(test)]
fn resolve_real_agy(
    path_var: &std::ffi::OsStr,
    home: &Path,
    system_dirs: &[PathBuf],
    probe_login_shell: bool,
) -> Option<PathBuf> {
    resolve_real_agy_with_miss_bypass(path_var, home, system_dirs, probe_login_shell, false)
}

fn resolve_real_agy_with_miss_bypass(
    path_var: &std::ffi::OsStr,
    home: &Path,
    system_dirs: &[PathBuf],
    probe_login_shell: bool,
    bypass_miss: bool,
) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::split_paths(path_var)
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect();
    dirs.push(home.join(".local").join("bin"));
    dirs.extend(system_dirs.iter().cloned());
    let names: &[&str] = if cfg!(windows) {
        // 只认真正的二进制：`agy.cmd`/`agy` 是启动器脚本（npm 式 shim），CLI 卸载后残留的
        // 脚本会把客户端文件重新下载回来，既不能当成 agy 还装着，更不能由 CC Switch 拉起。
        &["agy.exe"]
    } else {
        &["agy"]
    };
    for dir in dirs {
        for name in names {
            let candidate = dir.join(name);
            if is_real_binary(&candidate) {
                return Some(candidate);
            }
        }
    }
    if probe_login_shell {
        return login_shell_agy(bypass_miss);
    }
    None
}

fn is_real_binary(path: &Path) -> bool {
    if !path.is_file() || legacy::is_wrapper(path) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|meta| meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

const LOGIN_SHELL_MISS_TTL: Duration = Duration::from_secs(60);

pub(crate) struct LoginShellCacheEntry {
    shell: String,
    found: Option<PathBuf>,
    probed_at: Instant,
}

static LOGIN_SHELL_CACHE: LazyLock<Mutex<Option<LoginShellCacheEntry>>> =
    LazyLock::new(|| Mutex::new(None));

/// 缓存登录/交互 shell 的探测结果：命中真实可执行文件时长期复用（文件消失或失去可执行权限即失效），
/// 未找到时按短 TTL（60s）缓存，避免没装 agy 或只在 rc 里配 PATH 的用户每次查额度/拉模型列表都起一次交互 shell。
/// `bypass_miss = true` 时仅跳过已缓存的 `None` 现场重探一次，已缓存的真实路径仍直接复用。
/// 持锁执行探测，并发冷启动时只跑一次 shell。
pub(crate) fn cached_login_shell_agy_with<F>(
    cache: &Mutex<Option<LoginShellCacheEntry>>,
    shell: &str,
    now: Instant,
    bypass_miss: bool,
    probe: F,
) -> Option<PathBuf>
where
    F: FnOnce(&str) -> Option<PathBuf>,
{
    let mut guard = cache.lock_recover();
    if let Some(entry) = guard.as_ref() {
        if entry.shell == shell {
            match entry.found.as_ref() {
                Some(path) if is_real_binary(path) => return Some(path.clone()),
                Some(_) => {}
                None if !bypass_miss
                    && now.saturating_duration_since(entry.probed_at) < LOGIN_SHELL_MISS_TTL =>
                {
                    return None;
                }
                None => {}
            }
        }
    }
    let found = probe(shell).filter(|path| is_real_binary(path));
    *guard = Some(LoginShellCacheEntry {
        shell: shell.to_string(),
        found: found.clone(),
        probed_at: now,
    });
    found
}

/// 在登录 shell 里 `command -v agy`，限时 2 秒，避免用户的 rc 文件卡住界面。
/// 只在 `.zshrc` / `.bashrc` 里加了 PATH 时，非交互登录 shell 看不到，仅对 zsh / bash 再试一次交互登录 shell。
fn login_shell_agy(bypass_miss: bool) -> Option<PathBuf> {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty())?;
    cached_login_shell_agy_with(
        &LOGIN_SHELL_CACHE,
        &shell,
        Instant::now(),
        bypass_miss,
        login_shell_agy_in,
    )
}

fn login_shell_agy_in(shell: &str) -> Option<PathBuf> {
    if let Some(found) = probe_shell_agy(shell, &["-l", "-c", "command -v agy"]) {
        return Some(found);
    }
    let base = Path::new(shell).file_name().and_then(|n| n.to_str());
    if matches!(base, Some("zsh" | "bash")) {
        return probe_shell_agy(shell, &["-l", "-i", "-c", "command -v agy"]);
    }
    None
}

fn probe_shell_agy(shell: &str, args: &[&str]) -> Option<PathBuf> {
    use std::process::Stdio;
    let mut child = Command::new(shell)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match child.try_wait().ok()? {
            Some(status) if status.success() => break,
            Some(_) => return None,
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(25)),
        }
    }
    let output = child.wait_with_output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    text.lines()
        .rev()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .find_map(|line| {
            let path = PathBuf::from(line);
            path.is_absolute().then_some(path)
        })
}

/// 撤掉 #8268 测试版装的启动器：`bin/agy` 包装脚本、带 Key 的 `env` 文件和各 shell
/// 启动文件里的 PATH 片段。只动带标记的内容。返回是否清掉过 `env`（说明当时可能写过
/// `modelProvider`，调用方要按新规则重写一次 settings.json）。
pub(crate) fn remove_legacy_launcher() -> Result<bool, AppError> {
    legacy::remove(&agy_dir(), &get_home_dir())
}

mod legacy {
    use super::*;

    pub(super) const WRAPPER_MARK: &str = "cc-switch-agy-wrapper";
    pub(super) const PATH_MARK: &str = "cc-switch agy wrapper";

    pub(super) fn remove(agy_dir: &Path, home: &Path) -> Result<bool, AppError> {
        let bin_dir = agy_dir.join("bin");
        let wrapper = bin_dir.join("agy");
        if wrapper.is_file() && is_wrapper(&wrapper) {
            fs::remove_file(&wrapper).map_err(|e| AppError::io(&wrapper, e))?;
        }
        // 目录为空才会删除；里面有别的东西时保持原样。
        let _ = fs::remove_dir(&bin_dir);
        let env = agy_dir.join("env");
        let had_env = is_marked_env(&env);
        if had_env {
            fs::remove_file(&env).map_err(|e| AppError::io(&env, e))?;
        }
        let block = path_entry_block(&bin_dir);
        for profile in shell_profiles(home) {
            remove_path_entry(&profile, &block)?;
        }
        Ok(had_env)
    }

    pub(super) fn is_wrapper(path: &Path) -> bool {
        head_contains(path, WRAPPER_MARK)
    }

    fn is_marked_env(path: &Path) -> bool {
        path.is_file() && head_contains(path, &format!("# {PATH_MARK}"))
    }

    fn head_contains(path: &Path, mark: &str) -> bool {
        use std::io::Read;
        let mut prefix = [0; 256];
        fs::File::open(path)
            .and_then(|mut file| file.read(&mut prefix))
            .map(|len| String::from_utf8_lossy(&prefix[..len]).contains(mark))
            .unwrap_or(false)
    }

    /// 可能被写入过 PATH 片段的所有 shell 配置文件。
    fn shell_profiles(home: &Path) -> Vec<PathBuf> {
        [
            ".zshenv",
            ".zprofile",
            ".zshrc",
            ".zlogin",
            ".bashrc",
            ".bash_profile",
            ".bash_login",
            ".profile",
        ]
        .into_iter()
        .map(|name| home.join(name))
        .collect()
    }

    pub(super) fn path_entry_block(bin_dir: &Path) -> String {
        format!(
            "\n# {PATH_MARK}\nexport PATH={}:\"$PATH\"\n",
            shell_quote(&bin_dir.to_string_lossy())
        )
    }

    /// 只删我们那个目录对应的整块，其余字节不动；只剩这块的文件当初是我们建的，整个删掉。
    fn remove_path_entry(profile: &Path, block: &str) -> Result<(), AppError> {
        if !profile.is_file() {
            return Ok(());
        }
        let existing = fs::read_to_string(profile).map_err(|e| AppError::io(profile, e))?;
        if !existing.contains(block) {
            return Ok(());
        }
        let next = existing.replace(block, "");
        if next.is_empty() {
            fs::remove_file(profile).map_err(|e| AppError::io(profile, e))
        } else {
            write_text_file(profile, &next)
        }
    }

    fn shell_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_dirs_include_desktop_installer_bin_after_install_script_dir() {
        let home = Path::new("/home/me");
        assert_eq!(
            windows_agy_dirs(Some(PathBuf::from("/local")), home),
            vec![
                PathBuf::from("/local/agy/bin"),
                PathBuf::from("/home/me/.gemini/bin")
            ]
        );
        assert_eq!(
            windows_agy_dirs(None, home),
            vec![PathBuf::from("/home/me/.gemini/bin")]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_resolver_ignores_launcher_script_residue() {
        // 卸载 agy.exe 后残留的 `agy.cmd`/`agy` 启动器脚本不算 agy：跑它会尝试恢复客户端文件
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let shim_dir = tmp.path().join("shim");
        fs::create_dir_all(&shim_dir).unwrap();
        fs::write(shim_dir.join("agy.cmd"), "@echo off\r\nbootstrap\r\n").unwrap();
        fs::write(shim_dir.join("agy"), "node entry").unwrap();
        let path = std::env::join_paths([&shim_dir]).unwrap();
        assert_eq!(resolve_real_agy(&path, &home, &[], false), None);
    }

    #[test]
    fn unix_dirs_include_desktop_bin_after_system_dirs() {
        assert_eq!(
            unix_agy_dirs(Path::new("/home/me")),
            vec![
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/home/me/.gemini/bin")
            ]
        );
    }

    #[test]
    fn only_a_readable_enabled_gateway_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("admin_settings.json");
        assert!(!gateway_enabled_in(&path));
        for (content, enabled) in [
            (
                r#"{"gateway":{"enabled":true,"url":"https://a.example"}}"#,
                true,
            ),
            (r#"{"gateway":{"enabled":true}}"#, true),
            (
                r#"{"gateway":{"enabled":false,"url":"https://a.example"}}"#,
                false,
            ),
            (r#"{"gateway":{"url":"https://a.example"}}"#, false),
            (r#"{"gateway":{"enabled":"true"}}"#, false),
            (r#"{"models":{"list":[]}}"#, false),
            (r#"{"gateway":{"enabled":true}"#, false),
            ("", false),
        ] {
            fs::write(&path, content).unwrap();
            assert_eq!(gateway_enabled_in(&path), enabled, "{content}");
        }
        // 读不了（这里是目录）也不报错。
        assert!(!gateway_enabled_in(tmp.path()));
    }

    fn patched(patch: &JsonPatch, before: &str) -> Value {
        let bytes = patch
            .apply(Path::new("settings.json"), Some(before.as_bytes()))
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn key_profile_patch_drops_the_legacy_key_mode_and_display_model() {
        let doc = patched(
            &key_profile_patch(),
            r#"{"theme":"dark","modelProvider":"gemini","model":"Gemini 3.1 Pro (High)"}"#,
        );
        assert_eq!(doc, json!({"theme": "dark"}));
    }

    #[test]
    fn profile_dir_names_are_safe_and_stable() {
        assert_eq!(profile_dir_name("default"), "default");
        assert_eq!(profile_dir_name("3f2a-uuid_1.x"), "3f2a-uuid_1.x");
        for unsafe_id in ["", ".", "..", "a/b", "../x", "名字", "a b"] {
            let name = profile_dir_name(unsafe_id);
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
                "{name}"
            );
            assert_eq!(name, profile_dir_name(unsafe_id));
        }
        assert_ne!(profile_dir_name("a/b"), profile_dir_name("a_b"));
        // 名字落在会话目录上，算法变了会话就找不到了。
        assert_eq!(
            profile_dir_name("a/b"),
            format!("ab-{:016x}", fnv1a(b"a/b"))
        );
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn config_dir_and_status_fall_back_to_desktop_and_shared_customizations() {
        let tmp = tempfile::tempdir().unwrap();
        let cli = tmp.path().join("antigravity-cli");
        let desktop = tmp.path().join("antigravity");
        let shared = tmp.path().join("config");

        // Nothing exists yet.
        let empty = resolve_config_status_in(&cli, &desktop, &shared);
        assert!(!empty.exists);
        assert_eq!(PathBuf::from(&empty.path), shared);
        assert_eq!(resolve_config_dir_in(&cli, &desktop, &shared), shared);

        // Desktop-only install without ~/.gemini/config yet.
        fs::create_dir_all(&desktop).unwrap();
        let desktop_only = resolve_config_status_in(&cli, &desktop, &shared);
        assert!(desktop_only.exists);
        assert_eq!(PathBuf::from(&desktop_only.path), desktop);
        assert_eq!(resolve_config_dir_in(&cli, &desktop, &shared), desktop);

        // Desktop + shared ~/.gemini/config (normal desktop install).
        fs::create_dir_all(&shared).unwrap();
        let desktop_with_shared = resolve_config_status_in(&cli, &desktop, &shared);
        assert!(desktop_with_shared.exists);
        assert_eq!(PathBuf::from(&desktop_with_shared.path), shared);
        assert_eq!(resolve_config_dir_in(&cli, &desktop, &shared), shared);

        // Once CLI settings.json exists, CLI takes precedence.
        fs::create_dir_all(&cli).unwrap();
        fs::write(cli.join("settings.json"), "{}").unwrap();
        let cli_present = resolve_config_status_in(&cli, &desktop, &shared);
        assert!(cli_present.exists);
        assert_eq!(PathBuf::from(&cli_present.path), cli);
        assert_eq!(resolve_config_dir_in(&cli, &desktop, &shared), cli);
    }

    #[test]
    fn config_status_recognizes_shared_customizations_without_cli_or_desktop_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let cli = tmp.path().join("antigravity-cli");
        let desktop = tmp.path().join("antigravity");
        let shared = tmp.path().join("config");

        // Empty shared directory alone does not count as configured.
        fs::create_dir_all(&shared).unwrap();
        assert!(!resolve_config_status_in(&cli, &desktop, &shared).exists);

        // A managed file inside ~/.gemini/config counts as configured.
        fs::write(shared.join("mcp_config.json"), "{}").unwrap();
        let status = resolve_config_status_in(&cli, &desktop, &shared);
        assert!(status.exists);
        assert_eq!(PathBuf::from(&status.path), shared);
    }

    #[test]
    fn windows_desktop_detection_matches_registry_and_ignores_ide_or_stale_entries() {
        assert!(is_agy_desktop_display_name("Antigravity"));
        assert!(is_agy_desktop_display_name("Antigravity 2.34.0"));
        assert!(is_agy_desktop_display_name("Antigravity v2.34.0"));
        assert!(is_agy_desktop_display_name("Antigravity Desktop"));
        assert!(!is_agy_desktop_display_name("Antigravity IDE"));
        assert!(!is_agy_desktop_display_name("Antigravity IDE 1.0.0"));
        assert!(!is_agy_desktop_display_name("Antigravity CLI"));
        assert!(!is_agy_desktop_display_name("Other App"));

        let tmp = tempfile::tempdir().unwrap();
        let custom_dir = tmp.path().join("custom");
        fs::create_dir_all(&custom_dir).unwrap();
        let custom_exe = custom_dir.join("Antigravity.exe");
        fs::write(&custom_exe, b"mz").unwrap();
        let ide_dir = tmp.path().join("ide");
        fs::create_dir_all(ide_dir.join("resources/app")).unwrap();
        let ide_exe = ide_dir.join("Antigravity.exe");
        fs::write(&ide_exe, b"mz").unwrap();
        fs::write(ide_dir.join("resources/app/product.json"), "{}").unwrap();
        let stale_exe = tmp.path().join("gone").join("Antigravity.exe");

        let entries = vec![
            WindowsUninstallEntry {
                display_name: "Antigravity IDE 1.0.0".into(),
                display_version: Some("1.0.0".into()),
                display_icon: Some(format!("{},0", custom_exe.display())),
                install_location: None,
                uninstall_string: None,
            },
            WindowsUninstallEntry {
                display_name: "Antigravity".into(),
                display_version: Some("1.9.0".into()),
                display_icon: Some(format!("{},0", ide_exe.display())),
                install_location: None,
                uninstall_string: None,
            },
            WindowsUninstallEntry {
                display_name: "Antigravity 2.33.0".into(),
                display_version: Some("2.33.0".into()),
                display_icon: Some(format!("{},0", stale_exe.display())),
                install_location: None,
                uninstall_string: None,
            },
            WindowsUninstallEntry {
                display_name: "Antigravity 2.34.0".into(),
                display_version: None,
                display_icon: Some(format!("\"{}\",0", custom_exe.display())),
                install_location: None,
                uninstall_string: None,
            },
        ];

        assert_eq!(
            detect_windows_desktop(&entries, &[]),
            Some((custom_exe.clone(), Some("2.34.0".into())))
        );

        // VS Code IDE installation (with resources/app/product.json) must not match Desktop.
        assert_eq!(detect_windows_desktop(&entries[1..2], &[ide_exe]), None);

        // Stale registry entry alone (no standard exe) must not report installed,
        // and must not pollute standard_exe fallback with a stale version.
        assert_eq!(detect_windows_desktop(&entries[2..3], &[]), None);
        assert_eq!(
            detect_windows_desktop(&entries[2..3], std::slice::from_ref(&custom_exe)),
            Some((custom_exe.clone(), None))
        );

        // Standard exe fallback works without registry entry, and inherits version only from
        // pathless registry entries.
        let pathless_entry = WindowsUninstallEntry {
            display_name: "Antigravity 2.34.0".into(),
            display_version: Some("2.34.0".into()),
            display_icon: None,
            install_location: None,
            uninstall_string: None,
        };
        assert_eq!(
            detect_windows_desktop(&[], std::slice::from_ref(&custom_exe)),
            Some((custom_exe.clone(), None))
        );
        assert_eq!(
            detect_windows_desktop(&[pathless_entry], std::slice::from_ref(&custom_exe)),
            Some((custom_exe, Some("2.34.0".into())))
        );
    }

    #[test]
    fn macos_desktop_detection_reads_info_plist_and_ignores_missing_or_ide_bundles() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("Missing.app");
        let empty_bundle = tmp.path().join("Empty.app");
        fs::create_dir_all(&empty_bundle).unwrap();
        let ide_bundle = tmp.path().join("Antigravity-IDE.app");
        fs::create_dir_all(ide_bundle.join("Contents/Resources/app")).unwrap();
        fs::write(
            ide_bundle.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleShortVersionString</key><string>1.0.0</string></dict></plist>",
        )
        .unwrap();
        fs::write(ide_bundle.join("Contents/Resources/app/product.json"), "{}").unwrap();
        let bundle = tmp.path().join("Antigravity.app");
        fs::create_dir_all(bundle.join("Contents")).unwrap();
        fs::write(
            bundle.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Antigravity</string>
  <key>CFBundleShortVersionString</key>
  <string>2.34.0</string>
</dict></plist>"#,
        )
        .unwrap();

        assert_eq!(
            detect_macos_desktop(&[missing, empty_bundle, ide_bundle, bundle.clone()]),
            Some((bundle, Some("2.34.0".into())))
        );
        assert_eq!(parse_info_plist_version("bplist00..."), None);
    }

    #[test]
    fn linux_desktop_detection_prefers_electron_binary_and_ignores_ide_or_cli() {
        let tmp = tempfile::tempdir().unwrap();
        let cli_dir = tmp.path().join("usr-bin");
        let cli_bin = cli_dir.join("antigravity");
        fs::create_dir_all(&cli_dir).unwrap();
        fs::write(&cli_bin, "#!/bin/sh\n").unwrap();

        let ide_dir = tmp.path().join("ide-antigravity");
        let ide_bin = ide_dir.join("antigravity");
        fs::create_dir_all(ide_dir.join("resources/app")).unwrap();
        fs::write(&ide_bin, "#!/bin/sh\n").unwrap();
        fs::write(ide_dir.join("resources/app.asar"), b"asar").unwrap();
        fs::write(ide_dir.join("resources/app/product.json"), "{}").unwrap();

        let app_dir = tmp.path().join("opt-antigravity");
        let bin = app_dir.join("antigravity");
        fs::create_dir_all(app_dir.join("resources/app")).unwrap();
        fs::write(&bin, "#!/bin/sh\n").unwrap();
        fs::write(app_dir.join("resources/app.asar"), b"asar").unwrap();
        fs::write(
            app_dir.join("resources/app/package.json"),
            r#"{"name":"antigravity","version":"2.34.0"}"#,
        )
        .unwrap();

        let ide_user_data = tmp.path().join("config-ide");
        fs::create_dir_all(ide_user_data.join("User")).unwrap();
        fs::write(ide_user_data.join("Preferences"), "{}").unwrap();
        fs::write(ide_user_data.join("app_storage.json"), "{}").unwrap();
        fs::write(ide_user_data.join("User/settings.json"), "{}").unwrap();

        let user_data = tmp.path().join("config-antigravity");
        fs::create_dir_all(&user_data).unwrap();
        fs::write(user_data.join("Preferences"), "{}").unwrap();

        // Bare CLI binary, VS Code IDE binary, IDE user-data, and Preferences-only dir do not count.
        assert_eq!(
            detect_linux_desktop(
                &[cli_bin.clone(), ide_bin.clone()],
                &[ide_user_data.clone(), user_data.clone()],
            ),
            None
        );

        // Electron desktop binary wins and reads package.json version when present.
        assert_eq!(
            detect_linux_desktop(
                &[cli_bin, ide_bin, bin.clone()],
                &[ide_user_data.clone(), user_data.clone()],
            ),
            Some((bin, Some("2.34.0".into())))
        );

        // AppImage fallback via Antigravity Desktop's app_storage.json marker.
        fs::write(user_data.join("app_storage.json"), "{}").unwrap();
        assert_eq!(
            detect_linux_desktop(&[], &[ide_user_data, user_data.clone()]),
            Some((user_data, None))
        );
    }
}

#[cfg(all(test, unix))]
mod integration_tests {
    use super::*;
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::mode::{
        current::{provider_for, Purpose},
        operation::failpoint,
    };
    use crate::provider::Provider;
    use crate::services::provider::agy_direct;
    use crate::store::AppState;
    use crate::test_support::TestHome;
    use serial_test::serial;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    /// A test home that also disarms any failpoint before the home goes away.
    struct HomeGuard(TestHome);
    impl HomeGuard {
        fn new() -> Self {
            Self(TestHome::new())
        }
        fn path(&self) -> &Path {
            self.0.path()
        }
    }
    impl Drop for HomeGuard {
        fn drop(&mut self) {
            failpoint::crash_at(None);
        }
    }

    fn provider(id: &str, settings: Value, official: bool) -> Provider {
        let mut p = Provider::with_id(id.into(), id.into(), settings, None);
        if official {
            p.category = Some("official".into());
        }
        p
    }

    fn relay(id: &str) -> Provider {
        provider(
            id,
            json!({"env":{"GEMINI_API_KEY":"fixture","GOOGLE_GEMINI_BASE_URL":"https://example.test"},"config":{"model":{"name":"Gemini 3.1 Pro (High)"}}}),
            false,
        )
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                out.extend(walk(&path));
            } else if path.is_file() {
                out.push(path);
            }
        }
        out
    }

    #[test]
    #[serial]
    fn cards_switch_only_the_gateway_block() {
        use crate::services::ProviderService;
        let home = HomeGuard::new();
        fs::create_dir_all(agy_dir()).unwrap();
        let original = r#"{"model":"Gemini 3.8 Flash (Medium)","theme":"dark"}"#;
        fs::write(settings_path(), original).unwrap();
        // Sibling Gemini files are never targets either.
        let sibling = home.path().join(".gemini/settings.json");
        fs::write(&sibling, "{\"keep\":true}").unwrap();
        // The desktop app and the plugin system share config.json.
        fs::create_dir_all(customizations_dir()).unwrap();
        fs::write(
            gateway_config_path(),
            r#"{"plugins":{"a":1},"userSettings":{"enableAdc":true}}"#,
        )
        .unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        let login = provider(
            "login",
            json!({"env":{},"config":{"model":{"name":"Gemini 3.1 Pro (High)"}}}),
            true,
        );
        let relay = relay("relay");
        // The first card becomes current; later cards are only saved.
        assert!(ProviderService::add(&state, AppType::Agy, login.clone(), true).unwrap());
        assert!(ProviderService::add(&state, AppType::Agy, relay.clone(), true).unwrap());
        assert_eq!(
            provider_for(&db, &AppType::Agy, Purpose::Direct).unwrap(),
            Some("login".into())
        );
        assert!(read_json(&gateway_config_path()).get("gateway").is_none());

        ProviderService::switch(&state, AppType::Agy, "relay").unwrap();
        let live = read_json(&gateway_config_path());
        assert_eq!(live["plugins"], json!({"a": 1}));
        assert_eq!(live["userSettings"], json!({"enableAdc": true}));
        assert_eq!(live["gateway"]["url"], "https://example.test");
        assert_eq!(live["gateway"]["apiKey"], "fixture");
        assert_eq!(
            provider_for(&db, &AppType::Agy, Purpose::Direct).unwrap(),
            Some("relay".into())
        );
        assert!(live_gateway_enabled());
        // The current card can't be deleted.
        assert!(ProviderService::delete(&state, AppType::Agy, "relay").is_err());

        ProviderService::switch(&state, AppType::Agy, "login").unwrap();
        assert_eq!(
            read_json(&gateway_config_path()),
            json!({"plugins":{"a":1},"userSettings":{"enableAdc":true}})
        );
        assert!(!live_gateway_enabled());
        ProviderService::delete(&state, AppType::Agy, "relay").unwrap();

        // Neither agy's own settings nor the Gemini CLI files are touched, and the key
        // only ever lived in config.json (0600) and the database.
        assert_eq!(fs::read_to_string(settings_path()).unwrap(), original);
        assert_eq!(fs::read_to_string(&sibling).unwrap(), "{\"keep\":true}");
        assert_eq!(
            fs::metadata(gateway_config_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        for file in walk(home.path()) {
            if file.starts_with(crate::config::get_home_dir().join(".cc-switch")) {
                continue;
            }
            let text = fs::read(&file).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&text).contains("fixture"),
                "key leaked into {}",
                file.display()
            );
        }
        assert!(!agy_dir().join("bin").exists());
        assert!(!agy_dir().join("env").exists());
        for name in [".zshenv", ".zprofile", ".zshrc", ".bashrc", ".profile"] {
            assert!(!home.path().join(name).exists());
        }
    }

    /// #10426: deleting a card that is in the aggregation list used to wait forever on the
    /// switch lock its own delete was already holding, and the stuck lock then blocked
    /// every later delete and the exit-time detach.
    #[test]
    #[serial]
    fn deleting_an_aggregated_card_does_not_wait_on_its_own_lock() {
        use crate::services::ProviderService;
        use std::sync::mpsc;
        use std::time::Duration;

        let _home = HomeGuard::new();
        fs::create_dir_all(customizations_dir()).unwrap();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let login = provider(
            "login",
            json!({"env":{},"config":{"model":{"name":"Gemini 3.1 Pro (High)"}}}),
            true,
        );
        for card in [login, relay("relay"), relay("spare")] {
            assert!(ProviderService::add(&state, AppType::Agy, card, true).unwrap());
        }
        futures::executor::block_on(crate::mode::controller::set_stack_member(
            &state,
            &AppType::Agy,
            "relay",
            true,
        ))
        .unwrap();
        assert!(crate::mode::stack::is_member(&AppType::Agy, "relay").unwrap());

        let run = |id: &'static str| {
            let state = state.clone();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(ProviderService::delete(&state, AppType::Agy, id));
            });
            rx.recv_timeout(Duration::from_secs(20))
                .unwrap_or_else(|_| panic!("deleting {id} never returned"))
        };
        run("relay").unwrap();
        assert!(!crate::mode::stack::is_member(&AppType::Agy, "relay").unwrap());
        assert!(state
            .db
            .get_provider_by_id("relay", &AppType::Agy)
            .unwrap()
            .is_none());
        // The lock was released: the next delete and the exit-time detach go through.
        run("spare").unwrap();
        let (tx, rx) = mpsc::channel();
        let detach_state = state.clone();
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(crate::mode::controller::detach_all(&detach_state));
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(20))
            .expect("detach_all never returned");
    }

    #[test]
    #[serial]
    fn key_launch_prepares_a_private_profile_with_its_own_gateway() {
        let _home = HomeGuard::new();
        let shared = customizations_dir();
        fs::create_dir_all(shared.join("skills")).unwrap();
        fs::write(shared.join("mcp_config.json"), "{}").unwrap();
        // The live file points at another card; the terminal must not inherit it.
        fs::write(
            shared.join("config.json"),
            r#"{"plugins":{"a":1},"gateway":{"enabled":true,"url":"https://other.test","apiKey":"other","customHeaders":{"x-goog-api-key":"other"}},"models":{"list":[{"modelId":"o"}]}}"#,
        )
        .unwrap();
        let row = relay("relay");
        let dir = key_profile_dir("relay");
        // An older version linked the whole config directory.
        fs::create_dir_all(&dir).unwrap();
        create_dir_link(&shared, &dir.join("config")).unwrap();
        fs::create_dir_all(dir.join("antigravity-cli")).unwrap();
        fs::write(
            dir.join("antigravity-cli/settings.json"),
            r#"{"modelProvider":"gemini","model":"Gemini 3.1 Pro (High)","trustedWorkspaces":["/w"]}"#,
        )
        .unwrap();

        let launch = prepare_launch(&row.id, &row.settings_config).unwrap();
        assert_eq!(launch.gemini_dir.as_deref(), Some(dir.as_path()));
        // Keys never travel in the environment; exported gateway variables are cleared.
        assert!(launch.env.iter().all(|(_, value)| value.is_none()));
        assert!(launch
            .env
            .iter()
            .any(|(name, _)| *name == "AGY_LLM_GATEWAY_HEADERS"));

        let settings = read_json(&dir.join("antigravity-cli/settings.json"));
        assert_eq!(settings, json!({"trustedWorkspaces": ["/w"]}));
        let config = dir.join("config");
        assert!(!fs::symlink_metadata(&config)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_link(config.join("mcp_config.json")).unwrap(),
            shared.join("mcp_config.json")
        );
        assert_eq!(
            fs::read_link(config.join("skills")).unwrap(),
            shared.join("skills")
        );
        let own = read_json(&config.join("config.json"));
        assert_eq!(own["plugins"], json!({"a": 1}));
        assert_eq!(own["gateway"]["url"], "https://example.test");
        assert_eq!(own["gateway"]["apiKey"], "fixture");
        assert_eq!(
            own["gateway"]["customHeaders"],
            json!({"x-goog-api-key": "fixture"})
        );
        assert!(own.get("models").is_none());
        assert_eq!(
            fs::metadata(config.join("config.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        // The shared file still belongs to the other card.
        assert_eq!(
            read_json(&shared.join("config.json"))["gateway"]["apiKey"],
            "other"
        );

        // The global prompt lives in the shared customization root, so the
        // private profile loads it too (linked on the next launch).
        let prompt = crate::prompt_files::prompt_file_path(&AppType::Agy).unwrap();
        assert_eq!(prompt, shared.join("AGENTS.md"));
        fs::write(&prompt, "rules").unwrap();
        fs::remove_file(shared.join("mcp_config.json")).unwrap();
        prepare_launch(&row.id, &row.settings_config).unwrap();
        assert_eq!(
            fs::read_to_string(config.join("AGENTS.md")).unwrap(),
            "rules"
        );
        assert!(fs::symlink_metadata(config.join("mcp_config.json")).is_err());
    }

    #[test]
    #[serial]
    fn key_profile_sessions_are_listed_and_resume_with_their_provider() {
        let _home = HomeGuard::new();
        let db = Database::memory().unwrap();
        let row = relay("relay one");
        db.save_provider(&AppType::Agy, &row).unwrap();
        let launch = prepare_launch(&row.id, &row.settings_config).unwrap();
        let dir = launch.gemini_dir.unwrap();
        let logs = dir.join("antigravity-cli/brain/abc-123/.system_generated/logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join("transcript_full.jsonl"),
            r#"{"step_index":0,"type":"USER_INPUT","content":"hi"}"#,
        )
        .unwrap();

        let sessions = crate::session_manager::providers::agy::scan_sessions();
        assert_eq!(sessions.len(), 1);
        let command = sessions[0].resume_command.clone().unwrap();
        assert!(!command.contains("fixture"), "{command}");
        assert_eq!(command, resume_command(Some(&dir), "abc-123"));
        let (found, id) = agy_direct::key_resume_target(&db, &command)
            .unwrap()
            .unwrap();
        assert_eq!(found.id, "relay one");
        assert_eq!(id, "abc-123");
        // Login sessions and tampered ids are left to the plain command.
        assert!(
            agy_direct::key_resume_target(&db, "agy --conversation=abc-123")
                .unwrap()
                .is_none()
        );
        assert!(
            agy_direct::key_resume_target(&db, &format!("{command}; rm -rf /"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    #[serial]
    fn login_launch_uses_native_agy_without_a_private_profile() {
        let _home = HomeGuard::new();
        let row = provider(
            "login",
            json!({"env":{},"config":{"model":{"name":"Gemini 3.8 Flash (Low)"}}}),
            true,
        );
        let launch = prepare_launch(&row.id, &row.settings_config).unwrap();
        assert_eq!(launch.gemini_dir, None);
        assert_eq!(launch.model.as_deref(), Some("Gemini 3.8 Flash (Low)"));
        assert!(launch.env.is_empty());
        assert!(!key_profiles_root().exists());
        assert!(!settings_path().exists());
    }

    #[test]
    #[serial]
    fn live_gateway_is_imported_as_the_current_key_card() {
        let _home = HomeGuard::new();
        fs::create_dir_all(customizations_dir()).unwrap();
        fs::write(
            gateway_config_path(),
            r#"{"gateway":{"enabled":true,"url":"https://relay.test","apiKey":"fixture","wireProtocol":"openai","customHeaders":{"x-goog-api-key":"fixture","X-Team":"dev"}},"models":{"defaultModelId":"b","list":[{"modelId":"a"},{"modelId":"b","displayName":"Bee","maxTokens":200000,"maxOutputTokens":32000,"supportsThinking":true}]},"caCertPath":"/ca.pem"}"#,
        )
        .unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        assert!(
            crate::services::ProviderService::import_default_config(&state, AppType::Agy).unwrap()
        );
        let row = db
            .get_provider_by_id("default", &AppType::Agy)
            .unwrap()
            .unwrap();
        assert_eq!(row.category.as_deref(), Some("custom"));
        assert_eq!(
            row.settings_config,
            json!({
                "env": {"GEMINI_API_KEY": "fixture", "GOOGLE_GEMINI_BASE_URL": "https://relay.test"},
                "config": {},
                "gateway": {
                    "wireProtocol": "openai",
                    "customHeaders": {"x-goog-api-key": "fixture", "X-Team": "dev"},
                    "models": ["a", "b"],
                    "defaultModel": "b",
                    "modelOptions": {"b": {"displayName": "Bee", "maxTokens": 200000,
                                           "maxOutputTokens": 32000, "supportsThinking": true}},
                    "caCertPath": "/ca.pem",
                },
            })
        );
        // Re-projecting the imported card leaves the file as it was.
        let before = fs::read(gateway_config_path()).unwrap();
        crate::services::ProviderService::sync_current_to_live(&state).unwrap();
        assert_eq!(
            read_json(&gateway_config_path()),
            serde_json::from_slice::<Value>(&before).unwrap()
        );
    }

    /// 直连 Google 的网关 Key 只在 `x-goog-api-key` 头里（#10365），照样读得回来。
    #[test]
    #[serial]
    fn google_gateway_key_is_read_back_from_the_goog_header() {
        let _home = HomeGuard::new();
        fs::create_dir_all(customizations_dir()).unwrap();
        let settings = json!({
            "env": {
                "GEMINI_API_KEY": "fixture",
                "GOOGLE_GEMINI_BASE_URL": "https://generativelanguage.googleapis.com",
            },
            "config": {},
            "gateway": {"wireProtocol": "genai", "customHeaders": {"X-Team": "dev"}},
        });
        let top = crate::live::project::agy::AgyProjection::of(&settings, false).top;
        assert_eq!(top["gateway"]["apiKey"], "");
        fs::write(gateway_config_path(), Value::Object(top).to_string()).unwrap();
        assert_eq!(read_live_settings().unwrap(), settings);

        // 别家地址没有 Key 时不从请求头里猜。
        fs::write(
            gateway_config_path(),
            r#"{"gateway":{"enabled":true,"url":"https://relay.test","apiKey":"","customHeaders":{"x-goog-api-key":"fixture"}}}"#,
        )
        .unwrap();
        assert!(read_gateway_settings().unwrap().is_none());
    }

    #[test]
    #[serial]
    fn existing_empty_agy_settings_are_not_imported() {
        let _home = HomeGuard::new();
        fs::create_dir_all(agy_dir()).unwrap();
        fs::write(settings_path(), r#"{"theme":"dark"}"#).unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        assert!(
            !crate::services::ProviderService::import_default_config(&state, AppType::Agy).unwrap()
        );
        assert!(db.get_all_providers(&AppType::Agy).unwrap().is_empty());

        // A stored provider is not applied by a full sync either.
        let blank = provider("blank", json!({"env":{},"config":{}}), false);
        db.save_provider(&AppType::Agy, &blank).unwrap();
        db.set_current_provider(&AppType::Agy, "blank").unwrap();
        let result = crate::services::ProviderService::sync_current_to_live(&state);
        if let Err(error) = &result {
            assert!(!error.to_string().contains("provider/agy"), "{error}");
        }
        assert_eq!(
            fs::read_to_string(settings_path()).unwrap(),
            r#"{"theme":"dark"}"#
        );
    }

    #[test]
    #[serial]
    fn missing_agy_settings_import_nothing_without_an_error() {
        // Only the desktop app installed: agy CLI never wrote settings.json.
        let _home = HomeGuard::new();
        assert!(!settings_path().exists());
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        assert!(
            !crate::services::ProviderService::import_default_config(&state, AppType::Agy).unwrap()
        );
        assert!(db.get_all_providers(&AppType::Agy).unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn settings_with_a_model_are_still_imported() {
        let _home = HomeGuard::new();
        fs::create_dir_all(agy_dir()).unwrap();
        fs::write(settings_path(), r#"{"model":"Gemini 3.8 Flash (High)"}"#).unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let state = AppState::new(db.clone());
        assert!(
            crate::services::ProviderService::import_default_config(&state, AppType::Agy).unwrap()
        );
        // The key never lives in a file, so anything imported is agy's own login.
        let imported = db
            .get_provider_by_id("default", &AppType::Agy)
            .unwrap()
            .unwrap();
        assert_eq!(imported.category.as_deref(), Some("official"));
        assert!(agy_direct::is_official(&imported));
    }

    /// 造一份 #8268 测试版留下的现场。
    fn legacy_install(home: &Path) -> PathBuf {
        let bin = agy_dir().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(
            bin.join("agy"),
            format!("#!/bin/sh\n# {}\nexec agy \"$@\"\n", legacy::WRAPPER_MARK),
        )
        .unwrap();
        fs::write(
            agy_dir().join("env"),
            format!("# {}\nGEMINI_API_KEY='fixture'\n", legacy::PATH_MARK),
        )
        .unwrap();
        let block = legacy::path_entry_block(&bin);
        fs::write(
            home.join(".zshenv"),
            format!("# user\nexport KEEP=1\n{block}"),
        )
        .unwrap();
        fs::write(home.join(".zshrc"), &block).unwrap();
        fs::write(
            home.join(".profile"),
            format!("# user without newline{block}"),
        )
        .unwrap();
        bin
    }

    #[test]
    #[serial]
    fn legacy_launcher_cleanup_removes_only_marked_content() {
        let home = HomeGuard::new();
        let bin = legacy_install(home.path());
        assert!(remove_legacy_launcher().unwrap());
        assert!(!bin.exists());
        assert!(!agy_dir().join("env").exists());
        assert_eq!(
            fs::read_to_string(home.path().join(".zshenv")).unwrap(),
            "# user\nexport KEEP=1\n"
        );
        assert!(!home.path().join(".zshrc").exists(), "file we created");
        assert_eq!(
            fs::read_to_string(home.path().join(".profile")).unwrap(),
            "# user without newline"
        );
        // Idempotent.
        assert!(!remove_legacy_launcher().unwrap());
    }

    #[test]
    #[serial]
    fn legacy_cleanup_never_touches_unmanaged_files() {
        let home = HomeGuard::new();
        let bin = agy_dir().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("agy"), "#!/bin/sh\necho user script\n").unwrap();
        fs::write(agy_dir().join("env"), "GEMINI_API_KEY=mine\n").unwrap();
        let foreign = format!(
            "export PATH=\"$HOME/x:$PATH\"\n# my own note about {}\n\n# {}\nexport PATH='/some/other/bin':\"$PATH\"\n",
            legacy::PATH_MARK,
            legacy::PATH_MARK
        );
        fs::write(home.path().join(".zshenv"), &foreign).unwrap();
        assert!(!remove_legacy_launcher().unwrap());
        assert!(bin.join("agy").exists());
        assert!(agy_dir().join("env").exists());
        assert_eq!(
            fs::read_to_string(home.path().join(".zshenv")).unwrap(),
            foreign
        );
    }

    #[test]
    #[serial]
    fn legacy_migration_rewrites_settings_back_to_login_mode() {
        let home = HomeGuard::new();
        legacy_install(home.path());
        fs::write(
            settings_path(),
            r#"{"modelProvider":"gemini","model":"Gemini 3.1 Pro (High)"}"#,
        )
        .unwrap();
        let db = Database::memory().unwrap();
        agy_direct::migrate_legacy_launcher(&db).unwrap();
        let doc = read_json(&settings_path());
        assert!(doc.get("modelProvider").is_none());
        assert_eq!(doc["model"], "Gemini 3.1 Pro (High)");
        assert!(!agy_dir().join("env").exists());

        // Without a legacy install nothing is touched, not even a stray modelProvider.
        let untouched = r#"{"modelProvider":"gemini"}"#;
        fs::write(settings_path(), untouched).unwrap();
        agy_direct::migrate_legacy_launcher(&db).unwrap();
        assert_eq!(fs::read_to_string(settings_path()).unwrap(), untouched);
    }

    fn fake_agy(dir: &Path) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join("agy");
        fs::write(&path, "#!/bin/sh\nprintf 'real:%s\\n' \"$@\"\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn resolver_searches_common_dirs_when_the_gui_path_is_minimal() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let gui_path = std::ffi::OsString::from("/usr/bin:/bin:/usr/sbin:/sbin");
        let brew = tmp.path().join("brew");

        // Nothing installed: no fabricated ~/.local/bin/agy fallback.
        assert_eq!(
            resolve_real_agy(&gui_path, &home, std::slice::from_ref(&brew), false),
            None
        );
        let found = fake_agy(&brew);
        assert_eq!(
            resolve_real_agy(&gui_path, &home, std::slice::from_ref(&brew), false),
            Some(found)
        );
        // ~/.local/bin wins over system dirs.
        let local = fake_agy(&home.join(".local/bin"));
        assert_eq!(
            resolve_real_agy(&gui_path, &home, &[brew], false),
            Some(local)
        );
    }

    #[test]
    fn resolver_finds_desktop_only_agy_in_gemini_bin() {
        // 只装了桌面版：agy 在 ~/.gemini/bin，GUI 的 PATH 里没有（#10162）。
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let gui_path = std::ffi::OsString::from("/usr/bin:/bin:/usr/sbin:/sbin");
        let dirs = vec![home.join(".gemini").join("bin")];
        let desktop = fake_agy(&dirs[0]);
        assert_eq!(
            resolve_real_agy(&gui_path, &home, &dirs, false),
            Some(desktop)
        );
        // 另装了 CLI 时官方位置 ~/.local/bin 优先。
        let local = fake_agy(&home.join(".local/bin"));
        assert_eq!(
            resolve_real_agy(&gui_path, &home, &dirs, false),
            Some(local)
        );
    }

    #[test]
    fn resolver_skips_legacy_wrappers_and_non_executables() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let wrapper_dir = tmp.path().join("wrapper");
        fs::create_dir_all(&wrapper_dir).unwrap();
        fs::write(
            wrapper_dir.join("agy"),
            format!("#!/bin/sh\n# {}\n", legacy::WRAPPER_MARK),
        )
        .unwrap();
        fs::set_permissions(wrapper_dir.join("agy"), fs::Permissions::from_mode(0o755)).unwrap();
        let plain = tmp.path().join("plain");
        fs::create_dir_all(&plain).unwrap();
        fs::write(plain.join("agy"), "binary").unwrap();
        let real_dir = tmp.path().join("real");
        let real = fake_agy(&real_dir);
        let path = std::env::join_paths([&wrapper_dir, &plain, &real_dir]).unwrap();
        assert_eq!(resolve_real_agy(&path, &home, &[], false), Some(real));
    }

    #[test]
    fn login_shell_falls_back_to_interactive_for_zsh_and_bash_only() {
        let tmp = tempfile::tempdir().unwrap();
        let zsh = tmp.path().join("zsh");
        let sh = tmp.path().join("sh");
        let agy = fake_agy(&tmp.path().join("custom"));
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"-l\" ] && [ \"$2\" = \"-i\" ]; then\n  echo 'welcome'\n  printf '%s\\n' '{}'\n  exit 0\nfi\nexit 1\n",
            agy.display()
        );
        for bin in [&zsh, &sh] {
            fs::write(bin, &script).unwrap();
            fs::set_permissions(bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(login_shell_agy_in(&zsh.to_string_lossy()), Some(agy));
        assert_eq!(login_shell_agy_in(&sh.to_string_lossy()), None);
    }

    #[test]
    #[serial]
    fn background_command_disables_auto_update_and_injects_global_proxy() {
        use std::collections::HashMap;
        use std::ffi::OsString;

        struct ProxyGuard(Option<String>);
        impl Drop for ProxyGuard {
            fn drop(&mut self) {
                let _ = crate::proxy::http_client::apply_proxy(self.0.as_deref());
            }
        }

        let _guard = ProxyGuard(crate::proxy::http_client::get_current_proxy_url());
        let env_map = |cmd: &tokio::process::Command| -> HashMap<OsString, Option<OsString>> {
            cmd.as_std()
                .get_envs()
                .map(|(k, v)| (k.to_os_string(), v.map(|s| s.to_os_string())))
                .collect()
        };

        crate::proxy::http_client::apply_proxy(None).unwrap();
        let direct = env_map(&background_command(Path::new("agy")));
        assert_eq!(
            direct.get(std::ffi::OsStr::new("AGY_CLI_DISABLE_AUTO_UPDATE")),
            Some(&Some(OsString::from("true")))
        );
        assert!(!direct.contains_key(std::ffi::OsStr::new("HTTPS_PROXY")));

        crate::proxy::http_client::apply_proxy(Some("http://127.0.0.1:7890")).unwrap();
        let proxied = env_map(&background_command(Path::new("agy")));
        assert_eq!(
            proxied.get(std::ffi::OsStr::new("AGY_CLI_DISABLE_AUTO_UPDATE")),
            Some(&Some(OsString::from("true")))
        );
        for key in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
            assert_eq!(
                proxied.get(std::ffi::OsStr::new(key)),
                Some(&Some(OsString::from("http://127.0.0.1:7890")))
            );
        }
    }

    #[test]
    fn login_shell_cache_reuses_hits_and_expires_misses_and_deleted_binaries() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let tmp = tempfile::tempdir().unwrap();
        let agy = fake_agy(&tmp.path().join("bin"));
        let agy2 = fake_agy(&tmp.path().join("bin2"));
        let cache: Mutex<Option<LoginShellCacheEntry>> = Mutex::new(None);
        let probes = AtomicUsize::new(0);
        let t0 = Instant::now();

        // 1. 首次命中被缓存，即使超过 MISS_TTL 且二进制仍存在也不会重跑探测
        let hit1 = cached_login_shell_agy_with(&cache, "/bin/zsh", t0, false, |_| {
            probes.fetch_add(1, Ordering::SeqCst);
            Some(agy.clone())
        });
        assert_eq!(hit1, Some(agy.clone()));
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        let hit2 = cached_login_shell_agy_with(
            &cache,
            "/bin/zsh",
            t0 + LOGIN_SHELL_MISS_TTL + Duration::from_secs(300),
            false,
            |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                None
            },
        );
        assert_eq!(hit2, Some(agy.clone()));
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        // 2. 二进制失去可执行权限或被删除时立刻失效，重新探测新路径
        fs::set_permissions(&agy, fs::Permissions::from_mode(0o644)).unwrap();
        let after_chmod = cached_login_shell_agy_with(&cache, "/bin/zsh", t0, false, |_| {
            probes.fetch_add(1, Ordering::SeqCst);
            Some(agy2.clone())
        });
        assert_eq!(after_chmod, Some(agy2.clone()));
        assert_eq!(probes.load(Ordering::SeqCst), 2);

        fs::remove_file(&agy2).unwrap();
        let miss1 = cached_login_shell_agy_with(
            &cache,
            "/bin/zsh",
            t0 + Duration::from_secs(10),
            false,
            |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                None
            },
        );
        assert_eq!(miss1, None);
        assert_eq!(probes.load(Ordering::SeqCst), 3);

        // 3. 未命中在 MISS_TTL 内直接复用，过期后重新探测
        let miss2 = cached_login_shell_agy_with(
            &cache,
            "/bin/zsh",
            t0 + Duration::from_secs(10) + LOGIN_SHELL_MISS_TTL - Duration::from_secs(1),
            false,
            |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                Some(fake_agy(&tmp.path().join("should-not-run-yet")))
            },
        );
        assert_eq!(miss2, None);
        assert_eq!(probes.load(Ordering::SeqCst), 3);

        let newly_installed = fake_agy(&tmp.path().join("bin3"));
        let after_ttl = cached_login_shell_agy_with(
            &cache,
            "/bin/zsh",
            t0 + Duration::from_secs(10) + LOGIN_SHELL_MISS_TTL,
            false,
            |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                Some(newly_installed.clone())
            },
        );
        assert_eq!(after_ttl, Some(newly_installed.clone()));
        assert_eq!(probes.load(Ordering::SeqCst), 4);

        // 4. 切换 SHELL 会重新探测；probe 返回旧版包装脚本时规范化为 None 并缓存 miss
        let wrapper_dir = tmp.path().join("wrapper");
        fs::create_dir_all(&wrapper_dir).unwrap();
        let wrapper = wrapper_dir.join("agy");
        fs::write(&wrapper, format!("#!/bin/sh\n# {}\n", legacy::WRAPPER_MARK)).unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();

        let wrapper_miss = cached_login_shell_agy_with(
            &cache,
            "/bin/bash",
            t0 + Duration::from_secs(100),
            false,
            |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                Some(wrapper.clone())
            },
        );
        assert_eq!(wrapper_miss, None);
        assert_eq!(probes.load(Ordering::SeqCst), 5);

        let cached_wrapper_miss = cached_login_shell_agy_with(
            &cache,
            "/bin/bash",
            t0 + Duration::from_secs(105),
            false,
            |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                Some(newly_installed.clone())
            },
        );
        assert_eq!(cached_wrapper_miss, None);
        assert_eq!(probes.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn login_shell_cache_runs_interactive_probe_script_only_once_for_hit_and_miss() {
        let tmp = tempfile::tempdir().unwrap();
        let hit_zsh = tmp.path().join("hit-dir").join("zsh");
        let miss_zsh = tmp.path().join("miss-dir").join("zsh");
        fs::create_dir_all(hit_zsh.parent().unwrap()).unwrap();
        fs::create_dir_all(miss_zsh.parent().unwrap()).unwrap();

        let hit_count = tmp.path().join("hit.count");
        let miss_count = tmp.path().join("miss.count");
        let agy = fake_agy(&tmp.path().join("custom"));

        fs::write(
            &hit_zsh,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"-l\" ] && [ \"$2\" = \"-i\" ]; then\n  printf 'x' >> '{}'\n  printf '%s\\n' '{}'\n  exit 0\nfi\nexit 1\n",
                hit_count.display(),
                agy.display()
            ),
        )
        .unwrap();
        fs::write(
            &miss_zsh,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"-l\" ] && [ \"$2\" = \"-i\" ]; then\n  printf 'x' >> '{}'\nfi\nexit 1\n",
                miss_count.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&hit_zsh, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&miss_zsh, fs::Permissions::from_mode(0o755)).unwrap();

        let cache: Mutex<Option<LoginShellCacheEntry>> = Mutex::new(None);
        let t0 = Instant::now();
        for _ in 0..3 {
            assert_eq!(
                cached_login_shell_agy_with(
                    &cache,
                    &hit_zsh.to_string_lossy(),
                    t0,
                    false,
                    login_shell_agy_in,
                ),
                Some(agy.clone())
            );
        }
        assert_eq!(fs::read_to_string(&hit_count).unwrap().len(), 1);

        for i in 0..3 {
            assert_eq!(
                cached_login_shell_agy_with(
                    &cache,
                    &miss_zsh.to_string_lossy(),
                    t0 + Duration::from_secs(i),
                    false,
                    login_shell_agy_in,
                ),
                None
            );
        }
        assert_eq!(fs::read_to_string(&miss_count).unwrap().len(), 1);
    }

    #[test]
    fn login_shell_cache_miss_bypass_reprobes_only_misses_and_reuses_valid_hits() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let tmp = tempfile::tempdir().unwrap();
        let agy = fake_agy(&tmp.path().join("bin"));
        let cache: Mutex<Option<LoginShellCacheEntry>> = Mutex::new(None);
        let probes = AtomicUsize::new(0);
        let t0 = Instant::now();

        // 1. 冷启动时 bypass_miss = true 只探测一次（不会重复拉起两次 shell）
        let cold_miss = cached_login_shell_agy_with(&cache, "/bin/zsh", t0, true, |_| {
            probes.fetch_add(1, Ordering::SeqCst);
            None
        });
        assert_eq!(cold_miss, None);
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        // 2. 普通路径在 60s TTL 内复用 miss；bypass_miss = true 跳过 miss 缓存重新探测
        let cached_miss = cached_login_shell_agy_with(
            &cache,
            "/bin/zsh",
            t0 + Duration::from_secs(5),
            false,
            |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                Some(agy.clone())
            },
        );
        assert_eq!(cached_miss, None);
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        let reprobed = cached_login_shell_agy_with(
            &cache,
            "/bin/zsh",
            t0 + Duration::from_secs(10),
            true,
            |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                Some(agy.clone())
            },
        );
        assert_eq!(reprobed, Some(agy.clone()));
        assert_eq!(probes.load(Ordering::SeqCst), 2);

        // 3. 命中真实可执行文件后，即使 bypass_miss = true 也直接复用缓存、不重复探测
        let hit_reused = cached_login_shell_agy_with(
            &cache,
            "/bin/zsh",
            t0 + Duration::from_secs(15),
            true,
            |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                None
            },
        );
        assert_eq!(hit_reused, Some(agy));
        assert_eq!(probes.load(Ordering::SeqCst), 2);
    }

    #[test]
    #[serial]
    fn real_agy_bin_fresh_clears_login_shell_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let agy = fake_agy(&tmp.path().join("fresh-bin"));
        *LOGIN_SHELL_CACHE.lock_recover() = Some(LoginShellCacheEntry {
            shell: "/bin/zsh".to_string(),
            found: Some(agy),
            probed_at: Instant::now(),
        });
        assert!(LOGIN_SHELL_CACHE.lock_recover().is_some());

        let _home = HomeGuard::new();
        let _ = real_agy_bin_fresh();
        assert!(LOGIN_SHELL_CACHE.lock_recover().is_none());
    }

    #[test]
    fn agy_root_from_override_normalizes_subdirectories_and_root_paths() {
        let base = PathBuf::from("/custom/gemini");
        assert_eq!(agy_root_from_override(&base), base);
        assert_eq!(agy_root_from_override(&base.join("antigravity-cli")), base);
        assert_eq!(agy_root_from_override(&base.join("antigravity")), base);
        assert_eq!(agy_root_from_override(&base.join("config")), base);
    }

    #[test]
    #[serial]
    fn agy_override_dir_redirects_cli_desktop_and_customizations_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", dir.path());
        let custom_root = dir.path().join("wsl-gemini");
        let prev = crate::settings::get_settings();
        let mut next = prev.clone();
        next.agy_config_dir = Some(
            custom_root
                .join("antigravity-cli")
                .to_string_lossy()
                .into_owned(),
        );
        crate::settings::update_settings(next).unwrap();

        assert_eq!(agy_dir(), custom_root.join("antigravity-cli"));
        assert_eq!(desktop_dir(), custom_root.join("antigravity"));
        assert_eq!(customizations_dir(), custom_root.join("config"));
        assert_eq!(
            gateway_config_path(),
            custom_root.join("config").join("config.json")
        );

        crate::settings::update_settings(prev).unwrap();
    }
}
