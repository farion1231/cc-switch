//! Linux RPM 应用内更新。
//!
//! `tauri-plugin-updater` 的 `Update::download()` 已经用 minisign 校验过完整安装包，
//! 但它在 RPM bundle 下会执行 `rpm -U`。rpm 6 默认启用 `%_pkgverify_level all`，而
//! 官方 RPM 没有 RPM OpenPGP 签名，因此会拒绝安装；插件随后还把这次安装失败当成
//! 提权失败，继续用 `zenity/kdialog + sudo` 重试，导致二次密码框。
//!
//! 这里在 minisign 校验之后自行调用 `rpm -U --nosignature`：`--nosignature` 只跳过
//! RPM 自身的 OpenPGP 校验，Header/Payload 摘要校验仍然保留。只有 pkexec 无法取得
//! 授权时才回退到一次图形化 sudo；rpm 已经执行后返回的错误会直接透传，不再重试。
//! RPM 临时文件先写系统临时目录，失败时回退用户缓存目录；图形化 sudo 优先使用
//! zenity，zenity 自身运行失败时再尝试 kdialog，只有用户主动取消才停止。

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tauri::utils::config::BundleType;

const RPM_MAGIC: [u8; 4] = [0xed, 0xab, 0xee, 0xdb];
const RPM_UPDATE_ARGS: [&str; 2] = ["-U", "--nosignature"];
const PKEXEC_DISMISSED: i32 = 126;
const PKEXEC_AUTH_UNAVAILABLE: i32 = 127;

/// 当前进程运行在 RPM 安装包中。
pub fn is_rpm_bundle() -> bool {
    should_use_custom_installer(tauri::utils::platform::bundle_type())
}

fn should_use_custom_installer(bundle_type: Option<BundleType>) -> bool {
    bundle_type == Some(BundleType::Rpm)
}

/// 安装已经由 Tauri updater 完成 minisign 校验的 RPM 包。
pub fn install_rpm_update(bytes: &[u8]) -> Result<(), String> {
    install_rpm_update_with_tools(bytes, &RpmInstallTools::default())
}

struct RpmInstallTools {
    rpm: OsString,
    pkexec: OsString,
    zenity: OsString,
    kdialog: OsString,
    sudo: OsString,
}

impl Default for RpmInstallTools {
    fn default() -> Self {
        Self {
            rpm: "rpm".into(),
            pkexec: "pkexec".into(),
            zenity: "zenity".into(),
            kdialog: "kdialog".into(),
            sudo: "sudo".into(),
        }
    }
}

fn install_rpm_update_with_tools(bytes: &[u8], tools: &RpmInstallTools) -> Result<(), String> {
    install_rpm_update_with_dirs(bytes, tools, &default_temp_dirs())
}

fn default_temp_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    push_unique_dir(&mut dirs, std::env::temp_dir());
    if let Some(cache_dir) = dirs::cache_dir() {
        push_unique_dir(&mut dirs, cache_dir);
    }
    dirs
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
    if !dirs.contains(&dir) {
        dirs.push(dir);
    }
}

fn install_rpm_update_with_dirs(
    bytes: &[u8],
    tools: &RpmInstallTools,
    temp_dirs: &[PathBuf],
) -> Result<(), String> {
    if !bytes.starts_with(&RPM_MAGIC) {
        return Err("更新包不是有效的 RPM 文件".to_string());
    }

    let package = write_temp_rpm(bytes, temp_dirs)?;
    install_rpm_file(package.path(), tools)
}

fn write_temp_rpm(bytes: &[u8], temp_dirs: &[PathBuf]) -> Result<tempfile::NamedTempFile, String> {
    if temp_dirs.is_empty() {
        return Err("创建临时 RPM 文件失败: 没有可用的临时目录".to_string());
    }

    let mut failures = Vec::with_capacity(temp_dirs.len());
    for dir in temp_dirs {
        let mut package = match tempfile::Builder::new()
            .prefix("cc-switch-update-")
            .suffix(".rpm")
            .tempfile_in(dir)
        {
            Ok(package) => package,
            Err(error) => {
                failures.push(format!("{}: {error}", dir.display()));
                continue;
            }
        };

        if let Err(error) = package.write_all(bytes).and_then(|_| package.flush()) {
            failures.push(format!("{}: {error}", dir.display()));
            continue;
        }

        return Ok(package);
    }

    Err(format!("创建临时 RPM 文件失败: {}", failures.join("; ")))
}

fn install_rpm_file(package_path: &Path, tools: &RpmInstallTools) -> Result<(), String> {
    match Command::new(&tools.pkexec)
        .arg(&tools.rpm)
        .args(RPM_UPDATE_ARGS)
        .arg(package_path)
        .output()
    {
        Ok(output) if output.status.success() => return Ok(()),
        Ok(output) if output.status.code() == Some(PKEXEC_DISMISSED) => {
            return Err("已取消管理员授权".to_string());
        }
        Ok(output) if output.status.code() == Some(PKEXEC_AUTH_UNAVAILABLE) => {
            log::warn!(
                "pkexec 无法取得 RPM 安装授权，尝试图形化 sudo 回退: {}",
                command_error_details(&output)
            );
        }
        Ok(output) => return Err(format_rpm_failure(&output)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            log::warn!("未找到 pkexec，尝试图形化 sudo 回退");
        }
        Err(error) => return Err(format!("启动 pkexec 失败: {error}")),
    }

    let password = prompt_sudo_password(tools)?;
    run_sudo_rpm(package_path, &password, tools)
}

#[derive(Debug, PartialEq, Eq)]
enum PasswordPromptError {
    Cancelled,
    EmptyPassword,
    Unavailable(String),
}

fn prompt_sudo_password(tools: &RpmInstallTools) -> Result<String, String> {
    let zenity_failure = match prompt_zenity_password(tools) {
        Ok(password) => return Ok(password),
        Err(PasswordPromptError::Cancelled) => {
            return Err("已取消管理员密码输入（zenity）".to_string())
        }
        Err(PasswordPromptError::EmptyPassword) => return Err("未输入管理员密码".to_string()),
        Err(PasswordPromptError::Unavailable(reason)) => reason,
    };

    log::warn!("zenity 密码输入框不可用，尝试 kdialog: {zenity_failure}");
    match prompt_kdialog_password(tools) {
        Ok(password) => Ok(password),
        Err(PasswordPromptError::Cancelled) => Err("已取消管理员密码输入（kdialog）".to_string()),
        Err(PasswordPromptError::EmptyPassword) => Err("未输入管理员密码".to_string()),
        Err(PasswordPromptError::Unavailable(kdialog_failure)) => Err(format!(
            "无法弹出管理员密码输入框（zenity: {zenity_failure}; kdialog: {kdialog_failure}）"
        )),
    }
}

fn prompt_zenity_password(tools: &RpmInstallTools) -> Result<String, PasswordPromptError> {
    run_password_dialog(
        tools.zenity.as_os_str(),
        &[
            "--password",
            "--title=Authentication Required",
            "--text=Enter your password to install the update:",
        ],
    )
}

fn prompt_kdialog_password(tools: &RpmInstallTools) -> Result<String, PasswordPromptError> {
    run_password_dialog(
        tools.kdialog.as_os_str(),
        &["--password", "Enter your password to install the update:"],
    )
}

fn run_password_dialog(program: &OsStr, args: &[&str]) -> Result<String, PasswordPromptError> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| PasswordPromptError::Unavailable(format!("启动失败: {error}")))?;

    if output.status.success() {
        let password = String::from_utf8_lossy(&output.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        return if password.is_empty() {
            Err(PasswordPromptError::EmptyPassword)
        } else {
            Ok(password)
        };
    }

    // 用户主动取消时通常返回 1 且没有错误输出；无显示、缺少 GTK/Qt 依赖等启动失败
    // 也可能返回 1，但会带 stderr，此时应让上层继续尝试另一个密码输入工具。
    let details = command_error_details(&output);
    if output.status.code() == Some(1) && details.is_empty() {
        return Err(PasswordPromptError::Cancelled);
    }

    let reason = if details.is_empty() {
        format!("退出码 {:?}", output.status.code())
    } else {
        details
    };
    Err(PasswordPromptError::Unavailable(reason))
}

fn run_sudo_rpm(
    package_path: &Path,
    password: &str,
    tools: &RpmInstallTools,
) -> Result<(), String> {
    let mut child = Command::new(&tools.sudo)
        .arg("-S")
        .arg(&tools.rpm)
        .args(RPM_UPDATE_ARGS)
        .arg(package_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动 sudo 失败: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(password.as_bytes());
        let _ = stdin.write_all(b"\n");
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("等待 sudo 完成失败: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format_rpm_failure(&output))
    }
}

fn format_rpm_failure(output: &Output) -> String {
    let details = command_error_details(output);
    if details.is_empty() {
        format!("rpm 安装失败（退出码: {:?}）", output.status.code())
    } else {
        format!("rpm 安装失败: {details}")
    }
}

fn command_error_details(output: &Output) -> String {
    for stream in [&output.stderr, &output.stdout] {
        let text = String::from_utf8_lossy(stream);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    fn script(dir: &Path, name: &str, body: &str) -> OsString {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write fake command");
        let mut permissions = fs::metadata(&path)
            .expect("stat fake command")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).expect("chmod fake command");
        path.into_os_string()
    }

    fn valid_rpm_bytes() -> Vec<u8> {
        let mut bytes = RPM_MAGIC.to_vec();
        bytes.extend_from_slice(b"fake-rpm-payload");
        bytes
    }

    fn marker_script(dir: &Path, name: &str, marker: &Path) -> OsString {
        script(
            dir,
            name,
            &format!("touch '{}'\nprintf 'secret\\n'", marker.display()),
        )
    }

    #[test]
    #[serial_test::serial]
    fn only_rpm_bundles_use_the_custom_installer() {
        assert!(should_use_custom_installer(Some(BundleType::Rpm)));
        for bundle_type in [
            BundleType::Deb,
            BundleType::AppImage,
            BundleType::Msi,
            BundleType::Nsis,
            BundleType::App,
            BundleType::Dmg,
            BundleType::Rpm,
        ] {
            assert_eq!(
                should_use_custom_installer(Some(bundle_type.clone())),
                bundle_type == BundleType::Rpm
            );
        }
        assert!(!should_use_custom_installer(None));
    }

    #[test]
    #[serial_test::serial]
    fn rejects_non_rpm_payload_before_running_any_command() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("called");
        let command = marker_script(dir.path(), "command", &marker);
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec: command.clone(),
            zenity: command.clone(),
            kdialog: command.clone(),
            sudo: command,
        };

        let error = install_rpm_update_with_tools(b"not an rpm", &tools).unwrap_err();

        assert!(error.contains("RPM"), "{error}");
        assert!(!marker.exists(), "invalid payload must not run commands");
    }

    #[test]
    #[serial_test::serial]
    fn pkexec_success_runs_rpm_with_nosignature_without_second_prompt() {
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("pkexec.log");
        let prompt_marker = dir.path().join("prompted");
        let pkexec = script(
            dir.path(),
            "pkexec",
            &format!("printf '%s\\n' \"$*\" > '{}'\nexit 0", log.display()),
        );
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec,
            zenity: marker_script(dir.path(), "zenity", &prompt_marker),
            kdialog: marker_script(dir.path(), "kdialog", &prompt_marker),
            sudo: marker_script(dir.path(), "sudo", &prompt_marker),
        };

        install_rpm_update_with_tools(&valid_rpm_bytes(), &tools).unwrap();

        let args = fs::read_to_string(&log).expect("read pkexec log");
        assert!(
            args.starts_with("rpm -U --nosignature "),
            "unexpected rpm args: {args}"
        );
        assert!(args.trim_end().ends_with(".rpm"), "{args}");
        assert!(!prompt_marker.exists(), "success must not prompt again");
    }

    #[test]
    #[serial_test::serial]
    fn pkexec_rpm_failure_returns_error_without_second_prompt() {
        let dir = tempfile::tempdir().expect("tempdir");
        let prompt_marker = dir.path().join("prompted");
        let pkexec = script(
            dir.path(),
            "pkexec",
            "echo 'package does not verify: no signature' >&2\nexit 2",
        );
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec,
            zenity: marker_script(dir.path(), "zenity", &prompt_marker),
            kdialog: marker_script(dir.path(), "kdialog", &prompt_marker),
            sudo: marker_script(dir.path(), "sudo", &prompt_marker),
        };

        let error = install_rpm_update_with_tools(&valid_rpm_bytes(), &tools).unwrap_err();

        assert!(error.contains("no signature"), "{error}");
        assert!(
            !prompt_marker.exists(),
            "rpm failure must not trigger another password prompt"
        );
    }

    #[test]
    #[serial_test::serial]
    fn dismissed_pkexec_prompt_does_not_try_another_dialog() {
        let dir = tempfile::tempdir().expect("tempdir");
        let prompt_marker = dir.path().join("prompted");
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec: script(dir.path(), "pkexec", "exit 126"),
            zenity: marker_script(dir.path(), "zenity", &prompt_marker),
            kdialog: marker_script(dir.path(), "kdialog", &prompt_marker),
            sudo: marker_script(dir.path(), "sudo", &prompt_marker),
        };

        let error = install_rpm_update_with_tools(&valid_rpm_bytes(), &tools).unwrap_err();

        assert!(error.contains("取消"), "{error}");
        assert!(!prompt_marker.exists(), "cancel must not trigger fallback");
    }

    #[test]
    #[serial_test::serial]
    fn unavailable_pkexec_falls_back_to_one_graphical_sudo_attempt() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sudo_log = dir.path().join("sudo.log");
        let sudo = script(
            dir.path(),
            "sudo",
            &format!(
                "read -r password\nprintf '%s\\n' \"$*\" > '{}'\nprintf '%s\\n' \"$password\" >> '{}'",
                sudo_log.display(),
                sudo_log.display()
            ),
        );
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec: script(dir.path(), "pkexec", "exit 127"),
            zenity: script(dir.path(), "zenity", "printf 'secret\\n'"),
            kdialog: script(dir.path(), "kdialog", "exit 1"),
            sudo,
        };

        install_rpm_update_with_tools(&valid_rpm_bytes(), &tools).unwrap();

        let log = fs::read_to_string(&sudo_log).expect("read sudo log");
        let mut lines = log.lines();
        let args = lines.next().expect("sudo args");
        assert!(args.starts_with("-S rpm -U --nosignature "), "{args}");
        assert!(args.ends_with(".rpm"), "{args}");
        assert_eq!(lines.next(), Some("secret"));
    }

    #[test]
    #[serial_test::serial]
    fn missing_pkexec_falls_back_to_graphical_sudo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sudo_marker = dir.path().join("sudo-called");
        let sudo = script(
            dir.path(),
            "sudo",
            &format!("touch '{}'\nexit 0", sudo_marker.display()),
        );
        let absent = PathBuf::from("/definitely/not/a/real/pkexec");
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec: absent.into_os_string(),
            zenity: script(dir.path(), "zenity", "printf 'secret\\n'"),
            kdialog: script(dir.path(), "kdialog", "exit 1"),
            sudo,
        };

        install_rpm_update_with_tools(&valid_rpm_bytes(), &tools).unwrap();

        assert!(sudo_marker.exists());
    }

    #[test]
    #[serial_test::serial]
    fn temp_file_creation_falls_back_to_next_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let unavailable = dir.path().join("missing");
        let cache = dir.path().join("cache");
        fs::create_dir_all(&cache).expect("create cache dir");
        let log = dir.path().join("pkexec.log");
        let pkexec = script(
            dir.path(),
            "pkexec",
            &format!("printf '%s\\n' \"$*\" > '{}'\nexit 0", log.display()),
        );
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec,
            zenity: script(dir.path(), "zenity", "exit 1"),
            kdialog: script(dir.path(), "kdialog", "exit 1"),
            sudo: script(dir.path(), "sudo", "exit 1"),
        };

        install_rpm_update_with_dirs(&valid_rpm_bytes(), &tools, &[unavailable, cache.clone()])
            .expect("fallback directory should be used");

        let args = fs::read_to_string(&log).expect("read pkexec log");
        assert!(
            args.contains(cache.to_str().expect("utf-8 path")),
            "expected temp file under cache dir, got: {args}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn temp_file_failure_reports_all_candidate_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = dir.path().join("missing-one");
        let second = dir.path().join("missing-two");
        let marker = dir.path().join("pkexec-called");
        let command = marker_script(dir.path(), "command", &marker);
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec: command.clone(),
            zenity: command.clone(),
            kdialog: command.clone(),
            sudo: command,
        };

        let error = install_rpm_update_with_dirs(
            &valid_rpm_bytes(),
            &tools,
            &[first.clone(), second.clone()],
        )
        .unwrap_err();

        assert!(error.contains(&first.display().to_string()), "{error}");
        assert!(error.contains(&second.display().to_string()), "{error}");
        assert!(
            !marker.exists(),
            "no installer should run without a temp file"
        );
    }

    #[test]
    #[serial_test::serial]
    fn zenity_cancel_does_not_fall_back_to_kdialog() {
        let dir = tempfile::tempdir().expect("tempdir");
        let kdialog_marker = dir.path().join("kdialog-called");
        let sudo_marker = dir.path().join("sudo-called");
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec: script(dir.path(), "pkexec", "exit 127"),
            zenity: script(dir.path(), "zenity", "exit 1"),
            kdialog: marker_script(dir.path(), "kdialog", &kdialog_marker),
            sudo: marker_script(dir.path(), "sudo", &sudo_marker),
        };

        let error = install_rpm_update_with_tools(&valid_rpm_bytes(), &tools).unwrap_err();

        assert!(error.contains("取消"), "{error}");
        assert!(!kdialog_marker.exists(), "cancel must not try kdialog");
        assert!(!sudo_marker.exists(), "cancel must not invoke sudo");
    }

    #[test]
    #[serial_test::serial]
    fn zenity_runtime_error_falls_back_to_kdialog() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sudo_log = dir.path().join("sudo.log");
        let sudo = script(
            dir.path(),
            "sudo",
            &format!(
                "read -r password\nprintf '%s\\n' \"$*\" > '{}'\nprintf '%s\\n' \"$password\" >> '{}'",
                sudo_log.display(),
                sudo_log.display()
            ),
        );
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec: script(dir.path(), "pkexec", "exit 127"),
            zenity: script(
                dir.path(),
                "zenity",
                "echo 'Failed to open display' >&2\nexit 1",
            ),
            kdialog: script(dir.path(), "kdialog", "printf 'secret\\n'"),
            sudo,
        };

        install_rpm_update_with_tools(&valid_rpm_bytes(), &tools).unwrap();

        let log = fs::read_to_string(&sudo_log).expect("read sudo log");
        let mut lines = log.lines();
        let args = lines.next().expect("sudo args");
        assert!(args.starts_with("-S rpm -U --nosignature "), "{args}");
        assert_eq!(lines.next(), Some("secret"));
    }

    #[test]
    #[serial_test::serial]
    fn reports_both_password_dialog_failures() {
        let dir = tempfile::tempdir().expect("tempdir");
        let absent_kdialog = PathBuf::from("/definitely/not/a/real/kdialog");
        let tools = RpmInstallTools {
            rpm: "rpm".into(),
            pkexec: script(dir.path(), "pkexec", "exit 127"),
            zenity: script(
                dir.path(),
                "zenity",
                "echo 'zenity failed to open display' >&2\nexit 1",
            ),
            kdialog: absent_kdialog.into_os_string(),
            sudo: script(dir.path(), "sudo", "exit 1"),
        };

        let error = install_rpm_update_with_tools(&valid_rpm_bytes(), &tools).unwrap_err();

        assert!(error.contains("zenity failed to open display"), "{error}");
        assert!(error.contains("kdialog"), "{error}");
    }
}
