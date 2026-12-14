//! 桌面端应用在本机的安装探测与跨模块共用辅助函数。
//!
//! 既服务于只认桌面版的应用（ZCode、WorkBuddy 在应用页的接入状态），也提供
//! macOS `.app` bundle、Windows 卸载注册表 / Appx 包根与 OpenCode Desktop 布局校验。

#[cfg(any(target_os = "macos", windows, test))]
use std::path::{Path, PathBuf};

/// 本机有没有装名为 `product_name` 的桌面应用。
///
/// - macOS 认 `/Applications` 和 `~/Applications` 下的应用包。
/// - Windows 认系统「已安装的应用」列表（卸载注册表），用户改过安装位置也查得到。
/// - Linux 没有固定的安装位置，一律返回 `false`，由调用方按配置文件判断。
pub fn is_installed(product_name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        bundle_in(
            &[
                PathBuf::from("/Applications"),
                crate::config::get_home_dir().join("Applications"),
            ],
            product_name,
        )
    }
    #[cfg(windows)]
    {
        in_windows_uninstall_list(product_name)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = product_name;
        false
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn is_macos_bundle(path: &Path) -> bool {
    path.is_dir() && path.join("Contents/Info.plist").is_file()
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn find_macos_bundle_in(
    dirs: &[PathBuf],
    bundle_name: &str,
    predicate: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(bundle_name))
        .find(|bundle| is_macos_bundle(bundle) && predicate(bundle))
}

#[cfg(target_os = "macos")]
pub(crate) fn find_macos_bundle(home: &Path, bundle_name: &str) -> Option<PathBuf> {
    find_macos_bundle_in(
        &[PathBuf::from("/Applications"), home.join("Applications")],
        bundle_name,
        |_| true,
    )
}

#[cfg(target_os = "macos")]
fn bundle_in(applications: &[PathBuf], product_name: &str) -> bool {
    let bundle = format!("{product_name}.app");
    applications
        .iter()
        .any(|dir| is_macos_bundle(&dir.join(&bundle)))
}

#[cfg(windows)]
fn in_windows_uninstall_list(product_name: &str) -> bool {
    !read_windows_uninstall_entries(|display_name| is_display_name_of(display_name, product_name))
        .is_empty()
}

#[cfg(windows)]
pub(crate) fn windows_package_roots(filter: impl Fn(&str) -> bool) -> Vec<(String, PathBuf)> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    const SUBKEY: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    let Ok(parent) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(SUBKEY) else {
        return Vec::new();
    };
    let mut packages = Vec::new();
    for full_name in parent.enum_keys().flatten() {
        if !filter(&full_name) {
            continue;
        }
        let Ok(item) = parent.open_subkey(&full_name) else {
            continue;
        };
        let Ok(root) = item.get_value::<String, _>("PackageRootFolder") else {
            continue;
        };
        let trimmed = root.trim();
        if !trimmed.is_empty() {
            packages.push((full_name, PathBuf::from(trimmed)));
        }
    }
    packages
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone)]
pub(crate) struct WindowsUninstallAppEntry {
    pub display_icon: Option<String>,
    pub install_location: Option<String>,
    pub uninstall_string: Option<String>,
}

#[cfg(windows)]
pub(crate) fn read_windows_uninstall_entries(
    predicate: impl Fn(&str) -> bool,
) -> Vec<WindowsUninstallAppEntry> {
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
        for key in parent.enum_keys().flatten() {
            let Ok(item) = parent.open_subkey(&key) else {
                continue;
            };
            let Ok(display_name) = item.get_value::<String, _>("DisplayName") else {
                continue;
            };
            if !predicate(&display_name) {
                continue;
            }
            entries.push(WindowsUninstallAppEntry {
                display_icon: item.get_value::<String, _>("DisplayIcon").ok(),
                install_location: item.get_value::<String, _>("InstallLocation").ok(),
                uninstall_string: item.get_value::<String, _>("UninstallString").ok(),
            });
        }
    }
    entries
}

#[cfg(any(windows, test))]
fn strip_wrapping_quotes(raw: &str) -> &str {
    raw.trim().trim_matches('"').trim()
}

#[cfg(any(windows, test))]
fn split_windows_path(path: &str) -> (Option<&str>, &str) {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(idx) => {
            let parent = &trimmed[..idx];
            let name = &trimmed[idx + 1..];
            let parent = if parent.is_empty() {
                None
            } else if parent.ends_with(':') {
                Some(&trimmed[..=idx])
            } else {
                Some(parent)
            };
            (parent, name)
        }
        None => (None, trimmed),
    }
}

#[cfg(any(windows, test))]
fn parse_display_icon_exe(raw: &str, exe_names: &[&str]) -> Option<PathBuf> {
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
    let (_, file_name) = split_windows_path(path_str);
    exe_names
        .iter()
        .any(|expected| file_name.eq_ignore_ascii_case(expected))
        .then(|| PathBuf::from(path_str))
}

#[cfg(any(windows, test))]
fn join_windows_path(dir: &str, child: &str) -> PathBuf {
    let trimmed = dir.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        PathBuf::from(child)
    } else {
        PathBuf::from(format!("{trimmed}\\{child}"))
    }
}

#[cfg(any(windows, test))]
fn parse_uninstall_dir(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_str = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split_once('"')?.0
    } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
        &trimmed[..idx + 4]
    } else {
        trimmed.split_whitespace().next()?
    };
    split_windows_path(exe_str).0
}

#[cfg(any(windows, test))]
pub(crate) fn windows_exe_candidates_from_uninstall(
    entry: &WindowsUninstallAppEntry,
    exe_names: &[&str],
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };
    if let Some(icon_exe) = entry
        .display_icon
        .as_deref()
        .and_then(|raw| parse_display_icon_exe(raw, exe_names))
    {
        push_unique(icon_exe);
    }
    for dir in [
        entry
            .install_location
            .as_deref()
            .map(strip_wrapping_quotes)
            .filter(|s| !s.is_empty()),
        entry
            .uninstall_string
            .as_deref()
            .and_then(parse_uninstall_dir),
    ]
    .into_iter()
    .flatten()
    {
        for exe in exe_names {
            push_unique(join_windows_path(dir, exe));
        }
    }
    candidates
}

#[cfg(any(windows, test))]
pub(crate) fn is_windows_opencode_desktop(path: &Path) -> bool {
    let is_opencode_exe = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("OpenCode.exe"));
    if !is_opencode_exe || !path.is_file() {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    let resources = parent.join("resources");
    parent.join("opencode-cli.exe").is_file()
        || resources.join("opencode-cli.exe").is_file()
        || resources.join("app.asar").is_file()
        || parent.join("WebView2Loader.dll").is_file()
        || resources.join("app-update.yml").is_file()
}

/// 卸载列表里的显示名是不是这个应用：产品名本身，或后面只跟版本号（electron-builder 默认写
/// `ZCode 4.0.0`）。`WorkBuddy AI 5.9.4` 是另一个应用，数据目录也不同，不能算成 WorkBuddy。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn is_display_name_of(display_name: &str, product_name: &str) -> bool {
    let name = display_name.trim().to_ascii_lowercase();
    let Some(rest) = name.strip_prefix(&product_name.to_ascii_lowercase()) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    rest.strip_prefix(' ').is_some_and(|version| {
        let version = version.trim_start();
        version
            .strip_prefix('v')
            .unwrap_or(version)
            .starts_with(|c: char| c.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_matches_the_product_with_or_without_a_version() {
        for name in ["ZCode", "zcode", " ZCode 4.0.0 ", "ZCode v4.0.0"] {
            assert!(is_display_name_of(name, "ZCode"), "{name}");
        }
        assert!(is_display_name_of("WorkBuddy 5.12.1", "WorkBuddy"));
        assert!(is_display_name_of(
            "DeepSeek Harness 0.2.2",
            "DeepSeek Harness"
        ));
        for name in ["WorkBuddy AI", "WorkBuddy AI 5.9.4", "WorkBuddyX", ""] {
            assert!(!is_display_name_of(name, "WorkBuddy"), "{name}");
        }
    }

    #[test]
    fn windows_opencode_desktop_requires_gui_layout_not_bare_cli() {
        let dir = tempfile::tempdir().unwrap();
        let cli_only = dir.path().join("shim/OpenCode.exe");
        std::fs::create_dir_all(cli_only.parent().unwrap()).unwrap();
        std::fs::write(&cli_only, b"").unwrap();
        assert!(!is_windows_opencode_desktop(&cli_only));

        let desktop = dir.path().join("desktop/OpenCode.exe");
        std::fs::create_dir_all(desktop.parent().unwrap().join("resources")).unwrap();
        std::fs::write(&desktop, b"").unwrap();
        std::fs::write(desktop.parent().unwrap().join("resources/app.asar"), b"").unwrap();
        assert!(is_windows_opencode_desktop(&desktop));

        let wrong_name = dir.path().join("desktop/opencode-cli.exe");
        std::fs::write(&wrong_name, b"").unwrap();
        assert!(!is_windows_opencode_desktop(&wrong_name));
    }

    #[test]
    fn uninstall_entry_collects_icon_install_and_uninstall_candidates() {
        let entry = WindowsUninstallAppEntry {
            display_icon: Some(r#""D:\Apps\DSH\DeepSeek Harness.exe",0"#.to_string()),
            install_location: Some(r#""D:\Apps\DSH""#.to_string()),
            uninstall_string: Some(r#""D:\Apps\DSH\Uninstall.exe" /S"#.to_string()),
        };
        let candidates = windows_exe_candidates_from_uninstall(&entry, &["DeepSeek Harness.exe"]);
        assert_eq!(
            candidates,
            vec![PathBuf::from(r"D:\Apps\DSH\DeepSeek Harness.exe")]
        );

        let distinct = WindowsUninstallAppEntry {
            display_icon: Some(r#""D:\Icon\DSH\DeepSeek Harness.exe",0"#.to_string()),
            install_location: Some(r#""D:\Install\DSH""#.to_string()),
            uninstall_string: Some(r#""D:\Uninstall\DSH\Uninstall.exe" /S"#.to_string()),
        };
        assert_eq!(
            windows_exe_candidates_from_uninstall(&distinct, &["DeepSeek Harness.exe"]),
            vec![
                PathBuf::from(r"D:\Icon\DSH\DeepSeek Harness.exe"),
                PathBuf::from(r"D:\Install\DSH\DeepSeek Harness.exe"),
                PathBuf::from(r"D:\Uninstall\DSH\DeepSeek Harness.exe"),
            ]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finds_the_app_bundle_in_any_applications_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = [tmp.path().join("system"), tmp.path().join("user")];
        // 同名前缀的另一个应用、没有 Info.plist 的空壳都不算
        let contents = |dir: &PathBuf, app: &str| dir.join(app).join("Contents");
        std::fs::create_dir_all(contents(&dirs[0], "WorkBuddy.app")).unwrap();
        let other = contents(&dirs[0], "WorkBuddy AI.app");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("Info.plist"), "").unwrap();
        assert!(!is_macos_bundle(&dirs[0].join("WorkBuddy.app")));
        assert!(is_macos_bundle(&dirs[0].join("WorkBuddy AI.app")));

        let installed = contents(&dirs[1], "WorkBuddy.app");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("Info.plist"), "").unwrap();
        assert!(bundle_in(&dirs, "WorkBuddy"));
    }
}
