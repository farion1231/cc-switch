//! 桌面应用安装探测。仅判断是否安装时不必启动客户端或扫描进程。
//!
//! ZCode、WorkBuddy 的配置文件要等客户端用过才有，装了没打开过时只看配置文件会误报「未安装」。

#[cfg(any(target_os = "macos", windows, test))]
use std::path::PathBuf;

/// 本机有没有装名为 `product_name` 的桌面应用。
///
/// - macOS 认 `/Applications` 和 `~/Applications` 下的应用包。
/// - Windows 认系统「已安装的应用」列表（卸载注册表），用户改过安装位置也查得到。
/// - Linux 没有固定的安装位置，一律返回 `false`，由调用方按配置文件判断。
pub fn is_installed(product_name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        find_macos_bundle(
            &crate::config::get_home_dir(),
            &format!("{product_name}.app"),
        )
        .is_some()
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

#[cfg(target_os = "macos")]
pub(crate) fn find_macos_bundle(home: &std::path::Path, bundle: &str) -> Option<PathBuf> {
    bundle_in(
        &[PathBuf::from("/Applications"), home.join("Applications")],
        bundle,
    )
}

#[cfg(any(target_os = "macos", test))]
fn bundle_in(applications: &[PathBuf], bundle: &str) -> Option<PathBuf> {
    applications
        .iter()
        .map(|dir| dir.join(bundle))
        .find(|path| is_macos_bundle(path))
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn is_macos_bundle(path: &std::path::Path) -> bool {
    path.join("Contents/Info.plist").is_file()
        && (path.file_name() != Some(std::ffi::OsStr::new("ChatGPT.app"))
            || crate::codex_config::has_bundled_codex_cli(path))
}

/// OpenCode 的 GUI 和独立 CLI 都叫 `opencode.exe`。两处探测共用同一个判据，
/// 防止把 CLI 当成 GUI 重启，或反过来对 GUI 运行 `--version`。
#[cfg(windows)]
pub(crate) struct OpenCodeDesktop {
    pub(crate) cli: Option<PathBuf>,
}

#[cfg(windows)]
pub(crate) fn windows_opencode_desktop(path: &std::path::Path) -> Option<OpenCodeDesktop> {
    if !path
        .file_name()?
        .eq_ignore_ascii_case(std::ffi::OsStr::new("opencode.exe"))
    {
        return None;
    }
    let root = path.parent()?;
    let resources = root.join("resources");
    let cli = [
        root.join("opencode-cli.exe"),
        resources.join("opencode-cli.exe"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file());
    // 部分 Electron 版本没有捆绑 CLI，仍可用应用资源确认是桌面版。
    (cli.is_some() || resources.join("app.asar").is_file()).then_some(OpenCodeDesktop { cli })
}

/// 只打开目标包的子键。CLI 查找和桌面控制共享枚举逻辑，但各自决定允许哪些包名。
#[cfg(windows)]
pub(crate) fn windows_package_roots(include: impl Fn(&str) -> bool) -> Vec<(String, PathBuf)> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    const PACKAGES_SUBKEY: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    let Ok(packages) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(PACKAGES_SUBKEY) else {
        return Vec::new();
    };
    packages
        .enum_keys()
        .flatten()
        .filter(|name| include(name))
        .filter_map(|name| {
            let key = packages.open_subkey(&name).ok()?;
            let root = ["PackageRootFolder", "InstallLocation"]
                .into_iter()
                .filter_map(|field| key.get_value::<String, _>(field).ok())
                .map(|value| PathBuf::from(value.trim()))
                .find(|path| path.is_absolute())?;
            Some((name, root))
        })
        .collect()
}

#[cfg(windows)]
fn in_windows_uninstall_list(product_name: &str) -> bool {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    [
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
    ]
    .into_iter()
    .filter_map(|(hive, subkey)| RegKey::predef(hive).open_subkey(subkey).ok())
    .any(|parent| {
        parent.enum_keys().flatten().any(|key| {
            parent
                .open_subkey(&key)
                .and_then(|item| item.get_value::<String, _>("DisplayName"))
                .is_ok_and(|name| is_display_name_of(&name, product_name))
        })
    })
}

/// 卸载列表里的显示名是不是这个应用：产品名本身，或后面只跟版本号（electron-builder 默认写
/// `ZCode 4.0.0`）。`WorkBuddy AI 5.9.4` 是另一个应用，数据目录也不同，不能算成 WorkBuddy。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn is_display_name_of(display_name: &str, product_name: &str) -> bool {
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
        for name in ["WorkBuddy AI", "WorkBuddy AI 5.9.4", "WorkBuddyX", ""] {
            assert!(!is_display_name_of(name, "WorkBuddy"), "{name}");
        }
    }

    #[test]
    fn standalone_chatgpt_and_separate_cli_are_not_a_codex_desktop() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = [tmp.path().join("system"), tmp.path().join("user")];
        let renamed = dirs[1].join("ChatGPT.app");
        for dir in &dirs {
            let contents = dir.join("ChatGPT.app/Contents");
            std::fs::create_dir_all(contents.join("Resources/codex-cli")).unwrap();
            std::fs::write(contents.join("Info.plist"), "").unwrap();
        }
        std::fs::write(tmp.path().join("codex"), "").unwrap();
        assert_eq!(bundle_in(&dirs, "ChatGPT.app"), None);
        let package = renamed.join("Contents/Resources/codex-cli/codex-package.json");
        std::fs::write(&package, "{}").unwrap();
        assert_eq!(bundle_in(&dirs, "ChatGPT.app"), Some(renamed.clone()));
        std::fs::remove_file(package).unwrap();
        assert!(!is_macos_bundle(&renamed));
        std::fs::write(renamed.join("Contents/Resources/codex"), "").unwrap();
        assert!(is_macos_bundle(&renamed));
    }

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
        assert_eq!(bundle_in(&dirs, "WorkBuddy.app"), None);

        let installed = contents(&dirs[1], "WorkBuddy.app");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("Info.plist"), "").unwrap();
        assert_eq!(
            bundle_in(&dirs, "WorkBuddy.app"),
            Some(dirs[1].join("WorkBuddy.app"))
        );
        std::fs::write(contents(&dirs[0], "WorkBuddy.app").join("Info.plist"), "").unwrap();
        assert_eq!(
            bundle_in(&dirs, "WorkBuddy.app"),
            Some(dirs[0].join("WorkBuddy.app"))
        );
    }
}
