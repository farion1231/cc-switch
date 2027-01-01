//! Grok Build Desktop（原 Cursor）安装探测、路径解析与只读进程检测。
//!
//! 统一纳管在 `AppType::GrokBuild` 下，与 Grok CLI 共用同一应用入口。
//! 只提供安装状态与只读进程检查——写 `state.vscdb` 前只提示用户手动关闭桌面端，绝不主动杀进程。
//! 用户点「重启应用」走 `services::desktop_app`，那里也只请它自己退出。

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::config::get_home_dir;

/// 覆盖 Grok Build Desktop 的 Cursor 用户数据目录（测试用）。
pub const DESKTOP_USER_DATA_DIR_ENV: &str = "CC_SWITCH_GROKBUILD_DESKTOP_USER_DATA_DIR";

/// `~/.grok/build-desktop`：Molten 引擎存放 BYOK、模型目录等数据的目录。
pub fn grok_build_desktop_dir() -> PathBuf {
    crate::grok_config::get_grok_config_dir().join("build-desktop")
}

/// `~/.grok/build-desktop/byok.json`
pub fn grok_build_desktop_byok_path() -> PathBuf {
    grok_build_desktop_dir().join("byok.json")
}

/// `~/.grok/build-desktop/model-catalog.json`
pub fn grok_build_desktop_model_catalog_path() -> PathBuf {
    grok_build_desktop_dir().join("model-catalog.json")
}

/// `<Cursor 用户目录>/molten`（`MOLTEN_GLASS_USER_DATA`）
pub fn desktop_molten_dir() -> PathBuf {
    cursor_user_data_dir().join("molten")
}

/// `<Cursor 用户目录>/molten/run-modes.json`
pub fn grok_build_desktop_run_modes_path() -> PathBuf {
    desktop_molten_dir().join("run-modes.json")
}

/// `<Cursor 用户目录>/molten/prefs.json`
pub fn grok_build_desktop_prefs_path() -> PathBuf {
    desktop_molten_dir().join("prefs.json")
}

/// `~/.cursor`
pub fn cursor_dot_dir() -> PathBuf {
    get_home_dir().join(".cursor")
}

/// `~/.cursor/mcp.json`
pub fn cursor_mcp_path() -> PathBuf {
    cursor_dot_dir().join("mcp.json")
}

/// `~/.cursor/plugins`
pub fn cursor_plugins_dir() -> PathBuf {
    cursor_dot_dir().join("plugins")
}

/// Returns true when local Grok Build Desktop data directory (`~/.grok/build-desktop`) exists.
pub fn has_desktop_data_dir() -> bool {
    grok_build_desktop_dir().is_dir()
}

/// Grok Build Desktop（Cursor 内核）的用户数据根目录：
/// - Windows: `%APPDATA%\Cursor`
/// - macOS: `~/Library/Application Support/Cursor`
/// - Linux: `$XDG_CONFIG_HOME/Cursor` 或 `~/.config/Cursor`
pub fn cursor_user_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(DESKTOP_USER_DATA_DIR_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = get_home_dir();
    let has_test_home = crate::config::test_home_override().is_some();
    #[cfg(windows)]
    {
        if has_test_home {
            return home.join("AppData").join("Roaming").join("Cursor");
        }
        std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"))
            .join("Cursor")
    }
    #[cfg(target_os = "macos")]
    {
        let _ = has_test_home;
        home.join("Library")
            .join("Application Support")
            .join("Cursor")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if has_test_home {
            return home.join(".config").join("Cursor");
        }
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("Cursor")
    }
}

/// `%APPDATA%\Cursor\User\globalStorage\state.vscdb`（或对应平台的等价路径）。
pub fn desktop_state_db_path() -> PathBuf {
    cursor_user_data_dir()
        .join("User")
        .join("globalStorage")
        .join("state.vscdb")
}

/// Grok Build 桌面应用的本机安装状态（仅本机检测，不联网）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrokBuildDesktopStatus {
    pub supported: bool,
    pub installed: bool,
    pub version: Option<String>,
    pub install_path: Option<String>,
    pub data_dir_exists: bool,
}

pub fn desktop_status() -> GrokBuildDesktopStatus {
    let data_dir_exists = grok_build_desktop_dir().is_dir();
    if !cfg!(any(target_os = "macos", windows, target_os = "linux")) {
        return GrokBuildDesktopStatus {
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
    GrokBuildDesktopStatus {
        supported: true,
        installed,
        version,
        install_path,
        data_dir_exists,
    }
}

/// 本机是否检测到 Grok Build Desktop（避免仅有普通 Cursor 时误写其 `state.vscdb`）。
pub fn is_desktop_detected() -> bool {
    if grok_build_desktop_dir().is_dir() {
        return true;
    }
    if std::env::var_os(DESKTOP_USER_DATA_DIR_ENV).is_some_and(|v| !v.is_empty())
        || crate::config::test_home_override().is_some()
    {
        return false;
    }
    desktop_status().installed
}

/// Grok Build 桌面端可直接启动的入口（Windows/Linux 为可执行文件，macOS 为 `.app` bundle）。
pub fn desktop_launch_target() -> Option<PathBuf> {
    let (path, _) = detect_current_platform_desktop()?;
    is_launchable_desktop_path(&path).then_some(path)
}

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

fn app_resources_root(install_dir: &Path) -> PathBuf {
    let macos_app = install_dir.join("Contents").join("Resources").join("app");
    if macos_app.is_dir() {
        return macos_app;
    }
    install_dir.join("resources").join("app")
}

/// 区分 Grok Build Desktop 与普通旧版 Cursor：检查内置 `grok-build` CLI 或 `product.json` 标识。
#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux", test)),
    allow(dead_code)
)]
fn is_grokbuild_install_dir(dir: &Path) -> bool {
    let app_root = app_resources_root(dir);
    let bin_dir = app_root.join("bin");
    if bin_dir.join("grok-build.cmd").is_file() || bin_dir.join("grok-build").is_file() {
        return true;
    }
    let product_path = app_root.join("product.json");
    if let Ok(raw) = fs::read_to_string(&product_path) {
        let lower = raw.to_ascii_lowercase();
        if lower.contains("grok-build") || lower.contains("grokbuild") {
            return true;
        }
    }
    false
}

#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux", test)),
    allow(dead_code)
)]
fn read_product_or_package_version(install_dir: &Path) -> Option<String> {
    let app_root = app_resources_root(install_dir);
    for file_name in ["product.json", "package.json"] {
        let path = app_root.join(file_name);
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Some(version) = json
            .get("version")
            .and_then(Value::as_str)
            .and_then(sanitize_desktop_version)
        {
            return Some(version);
        }
    }
    None
}

/// Windows 卸载注册表里的 DisplayName 是否属于 Grok Build Desktop。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn is_grokbuild_desktop_display_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower == "grok build" || lower == "grokbuild" {
        return true;
    }
    if let Some(rest) = lower.strip_prefix("grok build ") {
        let rest = rest.trim();
        return !rest.is_empty() && !rest.starts_with("cli");
    }
    if let Some(rest) = lower.strip_prefix("grokbuild ") {
        let rest = rest.trim();
        return !rest.is_empty() && !rest.starts_with("cli");
    }
    false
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
    let is_known_exe = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        n.eq_ignore_ascii_case("cursor.exe")
            || n.eq_ignore_ascii_case("grokbuild.exe")
            || n.eq_ignore_ascii_case("grok build.exe")
    });
    is_known_exe.then_some(path)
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
    fn push_dir_exes(candidates: &mut Vec<PathBuf>, dir: &Path) {
        candidates.push(dir.join("Cursor.exe"));
        candidates.push(dir.join("GrokBuild.exe"));
        candidates.push(dir.join("Grok Build.exe"));
    }

    let mut candidates = Vec::new();
    if let Some(path) = display_icon.and_then(parse_display_icon_exe) {
        candidates.push(path);
    }
    if let Some(dir) = install_location
        .map(strip_wrapping_quotes)
        .filter(|s| !s.is_empty())
    {
        push_dir_exes(&mut candidates, Path::new(dir));
    }
    if let Some(dir) = uninstall_string.and_then(parse_uninstall_dir) {
        push_dir_exes(&mut candidates, &dir);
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

#[cfg(test)]
fn detect_windows_desktop(
    registry_entries: &[WindowsUninstallEntry],
    standard_exes: &[PathBuf],
) -> Option<(PathBuf, Option<String>)> {
    detect_windows_desktop_with_scoop(registry_entries, standard_exes, &[])
}

#[cfg(any(windows, test))]
fn detect_windows_desktop_with_scoop(
    registry_entries: &[WindowsUninstallEntry],
    standard_exes: &[PathBuf],
    scoop_apps_dirs: &[PathBuf],
) -> Option<(PathBuf, Option<String>)> {
    let mut fallback_version: Option<String> = None;
    for entry in registry_entries {
        if !is_grokbuild_desktop_display_name(&entry.display_name) {
            continue;
        }
        let registry_version = entry
            .display_version
            .as_deref()
            .and_then(sanitize_desktop_version);
        let candidates = windows_exe_candidates_from_registry(
            entry.display_icon.as_deref(),
            entry.install_location.as_deref(),
            entry.uninstall_string.as_deref(),
        );
        for candidate in &candidates {
            if candidate.is_file() {
                let version = registry_version
                    .or_else(|| candidate.parent().and_then(read_product_or_package_version));
                return Some((candidate.clone(), version));
            }
        }
        if candidates.is_empty() && fallback_version.is_none() {
            fallback_version = registry_version;
        }
    }
    for exe in standard_exes {
        if exe.is_file() && exe.parent().is_some_and(is_grokbuild_install_dir) {
            let version = exe
                .parent()
                .and_then(read_product_or_package_version)
                .or(fallback_version);
            return Some((exe.clone(), version));
        }
    }
    if let Some((exe, scoop_version)) = crate::desktop_app::find_windows_scoop_app_in(
        scoop_apps_dirs,
        &["Cursor.exe", "GrokBuild.exe", "Grok Build.exe"],
        |exe| exe.parent().is_some_and(is_grokbuild_install_dir),
    ) {
        let version = exe
            .parent()
            .and_then(read_product_or_package_version)
            .or(scoop_version)
            .or(fallback_version);
        return Some((exe, version));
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
            if !is_grokbuild_desktop_display_name(&display_name) {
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

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn detect_macos_desktop(bundles: &[PathBuf]) -> Option<(PathBuf, Option<String>)> {
    for bundle in bundles {
        let plist_path = bundle.join("Contents").join("Info.plist");
        if !bundle.is_dir() || !plist_path.is_file() {
            continue;
        }
        let is_cursor_named = bundle
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Cursor.app"));
        if is_cursor_named && !is_grokbuild_install_dir(bundle) {
            continue;
        }
        let version = read_product_or_package_version(bundle).or_else(|| {
            fs::read_to_string(&plist_path)
                .ok()
                .and_then(|xml| parse_info_plist_version(&xml))
        });
        return Some((bundle.clone(), version));
    }
    None
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn detect_linux_desktop(bin_candidates: &[PathBuf]) -> Option<(PathBuf, Option<String>)> {
    for bin in bin_candidates {
        if !bin.is_file() {
            continue;
        }
        let resolved = fs::canonicalize(bin).unwrap_or_else(|_| bin.clone());
        let Some(install_dir) = resolved.parent() else {
            continue;
        };
        let is_cursor_named = resolved
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("cursor"));
        if is_cursor_named && !is_grokbuild_install_dir(install_dir) {
            continue;
        }
        let version = read_product_or_package_version(install_dir);
        return Some((bin.clone(), version));
    }
    None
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
                    .join("GrokBuild")
                    .join("Cursor.exe"),
            );
            standard_exes.push(
                local_app_data
                    .join("Programs")
                    .join("Grok Build")
                    .join("Cursor.exe"),
            );
            standard_exes.push(local_app_data.join("GrokBuild").join("Cursor.exe"));
            standard_exes.push(
                local_app_data
                    .join("Programs")
                    .join("cursor")
                    .join("Cursor.exe"),
            );
        }
        if let Some(program_files) = std::env::var_os("ProgramFiles").filter(|v| !v.is_empty()) {
            let pf = PathBuf::from(program_files);
            standard_exes.push(pf.join("GrokBuild").join("Cursor.exe"));
            standard_exes.push(pf.join("Grok Build").join("Cursor.exe"));
        }
        detect_windows_desktop_with_scoop(
            &entries,
            &standard_exes,
            &crate::desktop_app::windows_scoop_apps_dirs(),
        )
    }

    #[cfg(target_os = "macos")]
    {
        let home = get_home_dir();
        let bundles = [
            PathBuf::from("/Applications/Grok Build.app"),
            PathBuf::from("/Applications/GrokBuild.app"),
            home.join("Applications").join("Grok Build.app"),
            home.join("Applications").join("GrokBuild.app"),
            PathBuf::from("/Applications/Cursor.app"),
            home.join("Applications").join("Cursor.app"),
        ];
        detect_macos_desktop(&bundles)
    }

    #[cfg(target_os = "linux")]
    {
        let bins = [
            PathBuf::from("/opt/GrokBuild/cursor"),
            PathBuf::from("/opt/grokbuild/cursor"),
            PathBuf::from("/usr/share/grokbuild/cursor"),
            PathBuf::from("/usr/share/cursor/cursor"),
        ];
        detect_linux_desktop(&bins)
    }

    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    {
        None
    }
}

/// 只读检查 Grok Build Desktop 主进程是否正在运行（绝不杀进程）。
pub fn is_desktop_running() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Ok(output) = std::process::Command::new("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .output()
        else {
            return false;
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(is_grokbuild_tasklist_row)
    }
    #[cfg(unix)]
    {
        ps_lines()
            .iter()
            .any(|line| is_grokbuild_process_line(line))
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

/// `tasklist /FO CSV` 一行的第一列映像名是否属于 Grok Build Desktop。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn is_grokbuild_tasklist_row(row: &str) -> bool {
    row.trim_start_matches('"')
        .split('"')
        .next()
        .is_some_and(|name| {
            ["Cursor.exe", "GrokBuild.exe", "Grok Build.exe"]
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known))
        })
}

#[cfg(unix)]
fn ps_lines() -> Vec<String> {
    let Ok(output) = std::process::Command::new("ps")
        .args(["-axo", "comm="])
        .stdin(std::process::Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_string())
        .collect()
}

#[cfg_attr(not(any(unix, test)), allow(dead_code))]
fn is_grokbuild_process_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let path = Path::new(trimmed);
    let matches_segment = |seg: &str| {
        [
            "Cursor",
            "Cursor.app",
            "GrokBuild",
            "GrokBuild.app",
            "Grok Build",
            "Grok Build.app",
            "cursor",
            "grokbuild",
        ]
        .iter()
        .any(|known| seg.eq_ignore_ascii_case(known))
    };
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(matches_segment)
    {
        return true;
    }
    path.components().any(|comp| {
        comp.as_os_str().to_str().is_some_and(|s| {
            ["Cursor.app", "GrokBuild.app", "Grok Build.app"]
                .iter()
                .any(|known| s.eq_ignore_ascii_case(known))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_grokbuild_display_names_and_rejects_unrelated() {
        assert!(is_grokbuild_desktop_display_name("Grok Build (User)"));
        assert!(is_grokbuild_desktop_display_name("Grok Build"));
        assert!(is_grokbuild_desktop_display_name("GrokBuild"));
        assert!(is_grokbuild_desktop_display_name("GrokBuild 3.33.38"));
        assert!(!is_grokbuild_desktop_display_name("Cursor"));
        assert!(!is_grokbuild_desktop_display_name("Grok CLI"));
        assert!(!is_grokbuild_desktop_display_name("Grok Build CLI"));
    }

    #[test]
    fn detects_windows_desktop_from_registry_and_reads_product_version_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("Cursor.exe");
        fs::write(&exe, b"stub").unwrap();
        let app_dir = dir.path().join("resources").join("app");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(
            app_dir.join("product.json"),
            r#"{"nameShort":"Cursor","version":"3.33.38"}"#,
        )
        .unwrap();

        let entries = vec![WindowsUninstallEntry {
            display_name: "Grok Build (User)".to_string(),
            display_version: Some("3.33.38".to_string()),
            display_icon: Some(format!("\"{}\",0", exe.display())),
            install_location: Some(dir.path().to_string_lossy().into_owned()),
            uninstall_string: Some(format!("\"{}\"", dir.path().join("unins000.exe").display())),
        }];

        let found = detect_windows_desktop(&entries, &[]).expect("should detect from registry");
        assert_eq!(found.0, exe);
        assert_eq!(found.1.as_deref(), Some("3.33.38"));

        // Registry without DisplayVersion falls back to product.json
        let no_reg_ver = vec![WindowsUninstallEntry {
            display_name: "Grok Build (User)".to_string(),
            display_version: None,
            display_icon: None,
            install_location: Some(dir.path().to_string_lossy().into_owned()),
            uninstall_string: None,
        }];
        let found_fallback = detect_windows_desktop(&no_reg_ver, &[]).expect("detect");
        assert_eq!(found_fallback.1.as_deref(), Some("3.33.38"));
    }

    #[test]
    fn fallback_standard_exe_requires_grokbuild_marker() {
        let plain_cursor = tempfile::tempdir().unwrap();
        let plain_exe = plain_cursor.path().join("Cursor.exe");
        fs::write(&plain_exe, b"stub").unwrap();
        let plain_app = plain_cursor.path().join("resources").join("app");
        fs::create_dir_all(&plain_app).unwrap();
        fs::write(
            plain_app.join("product.json"),
            r#"{"nameShort":"Cursor","version":"0.45.0"}"#,
        )
        .unwrap();

        assert!(detect_windows_desktop(&[], &[plain_exe]).is_none());

        let grok_dir = tempfile::tempdir().unwrap();
        let grok_exe = grok_dir.path().join("Cursor.exe");
        fs::write(&grok_exe, b"stub").unwrap();
        let bin_dir = grok_dir.path().join("resources").join("app").join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::write(bin_dir.join("grok-build.cmd"), b"@echo off\n").unwrap();
        fs::write(
            grok_dir
                .path()
                .join("resources")
                .join("app")
                .join("product.json"),
            r#"{"nameShort":"Cursor","version":"3.33.38"}"#,
        )
        .unwrap();

        let found =
            detect_windows_desktop(&[], std::slice::from_ref(&grok_exe)).expect("should detect");
        assert_eq!(found.0, grok_exe);
        assert_eq!(found.1.as_deref(), Some("3.33.38"));
    }

    #[test]
    fn scoop_windows_detection_finds_grokbuild_and_rejects_plain_cursor() {
        let tmp = tempfile::tempdir().unwrap();
        let scoop_apps = tmp.path().join("scoop/apps");

        // 普通 Scoop Cursor 不能被误判为 Grok Build Desktop
        let cursor_dir = scoop_apps.join("cursor/current");
        let cursor_app = cursor_dir.join("resources/app");
        fs::create_dir_all(&cursor_app).unwrap();
        fs::write(cursor_dir.join("Cursor.exe"), b"stub").unwrap();
        fs::write(
            cursor_app.join("product.json"),
            r#"{"nameShort":"Cursor","version":"0.45.0"}"#,
        )
        .unwrap();
        fs::write(cursor_dir.join("manifest.json"), r#"{"version":"0.45.0"}"#).unwrap();
        assert_eq!(
            detect_windows_desktop_with_scoop(&[], &[], std::slice::from_ref(&scoop_apps)),
            None
        );

        // Scoop 安装的 Grok Build Desktop：缺少 product.json 版本时兜底 Scoop manifest.json 版本
        let grok_dir = scoop_apps.join("grok-build/current");
        let grok_exe = grok_dir.join("Cursor.exe");
        let grok_bin = grok_dir.join("resources/app/bin");
        fs::create_dir_all(&grok_bin).unwrap();
        fs::write(&grok_exe, b"stub").unwrap();
        fs::write(grok_bin.join("grok-build.cmd"), b"@echo off\n").unwrap();
        fs::write(grok_dir.join("manifest.json"), r#"{"version":"3.40.1"}"#).unwrap();
        assert_eq!(
            detect_windows_desktop_with_scoop(&[], &[], std::slice::from_ref(&scoop_apps)),
            Some((grok_exe.clone(), Some("3.40.1".into())))
        );

        // product.json 有版本时优先采用
        fs::write(
            grok_dir.join("resources/app/product.json"),
            r#"{"nameShort":"Cursor","version":"3.40.2"}"#,
        )
        .unwrap();
        assert_eq!(
            detect_windows_desktop_with_scoop(&[], &[], &[scoop_apps]),
            Some((grok_exe, Some("3.40.2".into())))
        );
    }

    #[test]
    fn tasklist_and_ps_helpers_match_desktop_processes_only() {
        let row = |name: &str| format!("\"{name}\",\"1234\",\"Console\",\"1\",\"10,000 K\"");
        assert!(is_grokbuild_tasklist_row(&row("Cursor.exe")));
        assert!(is_grokbuild_tasklist_row(&row("cursor.exe")));
        assert!(is_grokbuild_tasklist_row(&row("GrokBuild.exe")));
        assert!(is_grokbuild_tasklist_row(&row("Grok Build.exe")));
        assert!(!is_grokbuild_tasklist_row(&row("grok.exe")));
        assert!(!is_grokbuild_tasklist_row(&row("Code.exe")));
        assert!(!is_grokbuild_tasklist_row(""));

        assert!(is_grokbuild_process_line(
            "/Applications/Grok Build.app/Contents/MacOS/Cursor"
        ));
        assert!(is_grokbuild_process_line(
            "/Applications/Cursor.app/Contents/MacOS/Cursor Helper"
        ));
        assert!(!is_grokbuild_process_line("/usr/local/bin/grok"));
    }

    #[test]
    #[serial_test::serial]
    fn test_home_override_isolates_cursor_user_data_dir_from_host_env() {
        let test_home = tempfile::tempdir().expect("tempdir");
        let host_appdata = tempfile::tempdir().expect("host appdata");
        let _env = crate::test_support::EnvVars::new()
            .remove(DESKTOP_USER_DATA_DIR_ENV)
            .set("CC_SWITCH_TEST_HOME", test_home.path())
            .set("APPDATA", host_appdata.path())
            .set("XDG_CONFIG_HOME", host_appdata.path());

        let resolved = cursor_user_data_dir();
        assert!(
            resolved.starts_with(test_home.path()),
            "expected cursor_user_data_dir ({}) to stay inside CC_SWITCH_TEST_HOME ({})",
            resolved.display(),
            test_home.path().display()
        );
        assert!(
            !resolved.starts_with(host_appdata.path()),
            "cursor_user_data_dir ({}) must not leak into host APPDATA/XDG_CONFIG_HOME",
            resolved.display()
        );
    }

    #[test]
    #[serial_test::serial]
    fn is_desktop_detected_checks_isolated_test_home() {
        let test_home = tempfile::tempdir().expect("tempdir");
        let _env = crate::test_support::EnvVars::new()
            .remove(DESKTOP_USER_DATA_DIR_ENV)
            .set("CC_SWITCH_TEST_HOME", test_home.path());

        assert!(!is_desktop_detected());

        let db_path = desktop_state_db_path();
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        fs::write(&db_path, b"").unwrap();
        assert!(!is_desktop_detected());

        fs::create_dir_all(grok_build_desktop_dir()).unwrap();
        assert!(is_desktop_detected());
    }
}
