use crate::error::AppError;
use auto_launch::{AutoLaunch, AutoLaunchBuilder};

/// 获取 macOS 上的 .app bundle 路径
/// 将 `/path/to/CC Switch.app/Contents/MacOS/CC Switch` 转换为 `/path/to/CC Switch.app`
#[cfg(target_os = "macos")]
fn get_macos_app_bundle_path(exe_path: &std::path::Path) -> Option<std::path::PathBuf> {
    let path_str = exe_path.to_string_lossy();
    // 查找 .app/Contents/MacOS/ 模式
    if let Some(app_pos) = path_str.find(".app/Contents/MacOS/") {
        let app_bundle_end = app_pos + 4; // ".app" 的结束位置
        Some(std::path::PathBuf::from(&path_str[..app_bundle_end]))
    } else {
        None
    }
}

/// 解析 Linux 下的开机自启可执行路径。
/// 在 AppImage 中 `current_exe()` 返回临时 FUSE 挂载路径（`/tmp/.mount_...`），
/// 退出后会失效；应优先使用 `APPIMAGE` 环境变量指向的真实镜像路径。
#[cfg(target_os = "linux")]
fn resolve_linux_app_path(
    exe_path: std::path::PathBuf,
    appimage_env: Option<std::ffi::OsString>,
) -> std::path::PathBuf {
    match appimage_env {
        Some(path) if !path.is_empty() => std::path::PathBuf::from(path),
        _ => exe_path,
    }
}

/// 按 FreeDesktop Desktop Entry 规范转义 `Exec` 中的可执行文件路径参数。
/// `auto-launch 0.5` 会直接拼接 `Exec={app_path} {args}`，不加引号或转义；
/// 当 AppImage 位于包含空格或特殊字符的路径下时会导致自启项失效。
#[cfg(target_os = "linux")]
fn escape_linux_desktop_exec_arg(arg: &str) -> String {
    let field_escaped = arg.replace('%', "%%");
    let needs_quoting = field_escaped.chars().any(|c| {
        matches!(
            c,
            ' ' | '\t'
                | '\n'
                | '\r'
                | '"'
                | '\''
                | '\\'
                | '>'
                | '<'
                | '~'
                | '|'
                | '&'
                | ';'
                | '$'
                | '*'
                | '?'
                | '#'
                | '('
                | ')'
                | '`'
        )
    });

    if !needs_quoting {
        return field_escaped;
    }

    let mut quoted = String::with_capacity(field_escaped.len() + 2);
    quoted.push('"');
    for c in field_escaped.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// 解析 Linux 自启目录，与 `auto-launch 0.5` 保持一致（`dirs::home_dir().join(".config/autostart")`）。
/// 注意：有意不读取 `XDG_CONFIG_HOME`——`auto-launch 0.5` 本身固定使用 home 路径，
/// 若此处改走 XDG 只会预创建后端不会写入的目录；且后端仅调用 `fs::create_dir` 而非 `create_dir_all`。
#[cfg(target_os = "linux")]
fn resolve_linux_autostart_dir(home: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    home.filter(|h| !h.as_os_str().is_empty())
        .map(|h| h.join(".config").join("autostart"))
}

/// 确保 Linux 自启目录存在；`auto-launch 0.5` 在 `~/.config` 或 `~/.config/autostart` 缺失时会报错。
#[cfg(target_os = "linux")]
fn ensure_linux_autostart_dir() -> Result<(), AppError> {
    if let Some(autostart_dir) = resolve_linux_autostart_dir(dirs::home_dir()) {
        std::fs::create_dir_all(&autostart_dir).map_err(|e| {
            AppError::Message(format!(
                "创建自启目录失败 ({}): {e}",
                autostart_dir.display()
            ))
        })?;
    }
    Ok(())
}

/// 初始化 AutoLaunch 实例
fn get_auto_launch() -> Result<AutoLaunch, AppError> {
    let app_name = "CC Switch";
    let exe_path =
        std::env::current_exe().map_err(|e| AppError::Message(format!("无法获取应用路径: {e}")))?;

    // macOS 需要使用 .app bundle 路径，否则 AppleScript login item 会打开终端
    #[cfg(target_os = "macos")]
    let app_path = get_macos_app_bundle_path(&exe_path).unwrap_or(exe_path);

    // Linux AppImage 必须使用 APPIMAGE 环境变量，避免写入临时挂载路径
    #[cfg(target_os = "linux")]
    let app_path = resolve_linux_app_path(exe_path, std::env::var_os("APPIMAGE"));

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let app_path = exe_path;

    // 使用 AutoLaunchBuilder 消除平台差异
    // macOS: 使用 AppleScript 方式（默认），需要 .app bundle 路径
    // Windows/Linux: 使用注册表/autostart `.desktop`
    #[cfg(target_os = "linux")]
    let app_path_arg = escape_linux_desktop_exec_arg(&app_path.to_string_lossy());
    #[cfg(not(target_os = "linux"))]
    let app_path_arg = app_path.to_string_lossy().into_owned();

    let auto_launch = AutoLaunchBuilder::new()
        .set_app_name(app_name)
        .set_app_path(&app_path_arg)
        .build()
        .map_err(|e| AppError::Message(format!("创建 AutoLaunch 失败: {e}")))?;

    Ok(auto_launch)
}

/// 启用开机自启
pub fn enable_auto_launch() -> Result<(), AppError> {
    #[cfg(target_os = "linux")]
    ensure_linux_autostart_dir()?;

    let auto_launch = get_auto_launch()?;
    auto_launch
        .enable()
        .map_err(|e| AppError::Message(format!("启用开机自启失败: {e}")))?;
    log::info!("已启用开机自启");
    Ok(())
}

/// 禁用开机自启
pub fn disable_auto_launch() -> Result<(), AppError> {
    let auto_launch = get_auto_launch()?;
    auto_launch
        .disable()
        .map_err(|e| AppError::Message(format!("禁用开机自启失败: {e}")))?;
    log::info!("已禁用开机自启");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn test_get_macos_app_bundle_path_valid() {
        let exe_path = std::path::Path::new("/Applications/CC Switch.app/Contents/MacOS/CC Switch");
        let result = get_macos_app_bundle_path(exe_path);
        assert_eq!(
            result,
            Some(std::path::PathBuf::from("/Applications/CC Switch.app"))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_get_macos_app_bundle_path_with_spaces() {
        let exe_path =
            std::path::Path::new("/Users/test/My Apps/CC Switch.app/Contents/MacOS/CC Switch");
        let result = get_macos_app_bundle_path(exe_path);
        assert_eq!(
            result,
            Some(std::path::PathBuf::from(
                "/Users/test/My Apps/CC Switch.app"
            ))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_get_macos_app_bundle_path_not_in_bundle() {
        let exe_path = std::path::Path::new("/usr/local/bin/cc-switch");
        let result = get_macos_app_bundle_path(exe_path);
        assert_eq!(result, None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_get_macos_app_bundle_path_dev_build() {
        // 开发环境下的路径通常不在 .app bundle 内
        let exe_path = std::path::Path::new("/Users/dev/project/target/debug/cc-switch");
        let result = get_macos_app_bundle_path(exe_path);
        assert_eq!(result, None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_resolve_linux_app_path_prefers_appimage() {
        let exe_path = std::path::PathBuf::from("/tmp/.mount_CC-Swi123456/usr/bin/cc-switch");
        let appimage = std::ffi::OsString::from("/home/user/Applications/CC-Switch.AppImage");
        assert_eq!(
            resolve_linux_app_path(exe_path, Some(appimage.clone())),
            std::path::PathBuf::from(appimage)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_resolve_linux_app_path_falls_back_when_empty_or_unset() {
        let exe_path = std::path::PathBuf::from("/usr/bin/cc-switch");
        assert_eq!(
            resolve_linux_app_path(exe_path.clone(), Some(std::ffi::OsString::new())),
            exe_path
        );
        assert_eq!(resolve_linux_app_path(exe_path.clone(), None), exe_path);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_resolve_linux_autostart_dir_uses_home_config() {
        let dir = resolve_linux_autostart_dir(Some(std::path::PathBuf::from("/home/user")));
        assert_eq!(
            dir,
            Some(std::path::PathBuf::from("/home/user/.config/autostart"))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_resolve_linux_autostart_dir_none_when_unset() {
        assert_eq!(resolve_linux_autostart_dir(None), None);
        assert_eq!(
            resolve_linux_autostart_dir(Some(std::path::PathBuf::new())),
            None
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_escape_linux_desktop_exec_arg_plain_path() {
        let path = "/home/user/Applications/CC-Switch.AppImage";
        assert_eq!(escape_linux_desktop_exec_arg(path), path);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_escape_linux_desktop_exec_arg_spaces_and_special_chars() {
        assert_eq!(
            escape_linux_desktop_exec_arg("/home/user/My Apps/CC-Switch.AppImage"),
            "\"/home/user/My Apps/CC-Switch.AppImage\""
        );
        assert_eq!(
            escape_linux_desktop_exec_arg("/home/user/100%/app$1\"`\\.AppImage"),
            "\"/home/user/100%%/app\\$1\\\"\\`\\\\.AppImage\""
        );
    }
}
