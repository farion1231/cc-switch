//! 只有桌面版、没有命令可探的应用（ZCode、WorkBuddy）在本机装没装。
//!
//! 它们的配置文件要等客户端用过才有，装了没打开过时只看配置文件会误报「未安装」。

#[cfg(target_os = "macos")]
use std::path::PathBuf;

/// 当前平台能不能通过应用本体判断安装状态。Linux 没有固定安装位置，
/// 只能由调用方退回配置文件判断。
pub fn detection_supported() -> bool {
    cfg!(any(target_os = "macos", windows))
}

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

#[cfg(target_os = "macos")]
fn bundle_in(applications: &[PathBuf], product_name: &str) -> bool {
    let bundle = format!("{product_name}.app");
    applications
        .iter()
        .any(|dir| dir.join(&bundle).join("Contents/Info.plist").is_file())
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
        assert!(!bundle_in(&dirs, "WorkBuddy"));

        let installed = contents(&dirs[1], "WorkBuddy.app");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("Info.plist"), "").unwrap();
        assert!(bundle_in(&dirs, "WorkBuddy"));
    }
}
