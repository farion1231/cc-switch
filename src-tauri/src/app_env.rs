//! 运行环境（Windows + WSL）：同一个应用在 Windows 和 WSL 里各有一份配置时，每个应用
//! 同一时刻只接一个环境，另一个停放起来，切换时整体互换。
//!
//! 接着的环境照旧用目录覆盖（`*_config_dir`）和直连指针（`current_provider_*`），写入引擎、
//! MCP、Skills、提示词、会话都按它工作，不用知道还有别的环境。停放的环境放在三处，切换时
//! 一起换：
//!
//! - 目录和直连指针：`settings.json` 的 `parkedEnvs`（[`crate::settings::ParkedEnv`]）
//! - 设备状态（模式、写入记录、契约、Stack）：`live-state.json` 的 `parked`
//! - Codex 的登录暂存和托管账号标记：同名加 `.parked` 的文件
//!
//! 切换本身不写客户端文件；接着代理的环境先分离（写回直连，同退出 CC Switch 时），换进来的
//! 环境是代理模式就接上（见 `mode::controller::switch_env`）。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::DeviceStore;
use crate::mode::state;
use crate::services::profile::ProfileScope;
use crate::settings;

/// 有运行环境切换的应用：四个切换式应用。
pub const ENV_APPS: [AppType; 4] = [
    AppType::Claude,
    AppType::Codex,
    AppType::Gemini,
    AppType::GrokBuild,
];

pub fn supports_env(app: &AppType) -> bool {
    ENV_APPS.contains(app)
}

/// 「应用」页里的工具名（`commands::misc` 的 `VALID_TOOLS`）。
pub fn tool_name(app: &AppType) -> Option<&'static str> {
    match app {
        AppType::Claude => Some("claude"),
        AppType::Codex => Some("codex"),
        AppType::Gemini => Some("gemini"),
        AppType::GrokBuild => Some("grok"),
        _ => None,
    }
}

/// 应用在用户主目录下的默认配置目录名。
fn home_dir_name(app: &AppType) -> Option<&'static str> {
    match app {
        AppType::Claude => Some(".claude"),
        AppType::Codex => Some(".codex"),
        AppType::Gemini => Some(".gemini"),
        AppType::GrokBuild => Some(".grok"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvKind {
    Windows,
    Wsl,
}

/// WSL 网络路径（`\\wsl.localhost\<发行版>\...` 或 `\\wsl$\<发行版>\...`）指向的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslLocation {
    pub distro: String,
    /// 发行版里的路径，比如 `/home/jason/.codex`。
    pub linux_path: String,
}

/// 按字面解析 WSL 网络路径，不访问文件系统（访问会把没运行的发行版拉起来）。
pub fn parse_wsl_unc(raw: &str) -> Option<WslLocation> {
    let normalized = raw.trim().replace('/', "\\");
    let rest = normalized
        .strip_prefix("\\\\?\\UNC\\")
        .or_else(|| normalized.strip_prefix("\\\\"))?;
    let mut parts = rest.split('\\').filter(|part| !part.is_empty());
    let server = parts.next()?;
    if !server.eq_ignore_ascii_case("wsl$") && !server.eq_ignore_ascii_case("wsl.localhost") {
        return None;
    }
    let distro = parts.next()?.to_string();
    let linux_path = parts.fold(String::new(), |mut path, part| {
        path.push('/');
        path.push_str(part);
        path
    });
    Some(WslLocation {
        distro,
        linux_path: if linux_path.is_empty() {
            "/".to_string()
        } else {
            linux_path
        },
    })
}

pub fn env_kind_of(dir: Option<&str>) -> EnvKind {
    match dir.and_then(parse_wsl_unc) {
        Some(_) => EnvKind::Wsl,
        None => EnvKind::Windows,
    }
}

/// 这个应用现在接着的是不是 WSL：配置目录是 WSL 网络路径（接入 WSL 的环境，或老用户直接把
/// 目录指向 WSL）。只看设置里的字面路径，不访问文件系统。
pub fn attached_to_wsl(app: &AppType) -> bool {
    crate::settings::get_override_dir(app)
        .is_some_and(|dir| env_kind_of(Some(&dir.to_string_lossy())) == EnvKind::Wsl)
}

/// 目录覆盖的比较键：原样去掉首尾空白，默认目录是空串。
pub fn dir_key(dir: Option<&str>) -> String {
    dir.map(str::trim).unwrap_or_default().to_string()
}

/// 发行版里某个用户主目录下这个应用的配置目录，写成 Windows 能访问的网络路径。
pub fn wsl_app_dir(distro: &str, home: &str, app: &AppType) -> Option<String> {
    let name = home_dir_name(app)?;
    let mut dir = format!("\\\\wsl.localhost\\{distro}");
    for part in home.split('/').filter(|part| !part.is_empty()) {
        dir.push('\\');
        dir.push_str(part);
    }
    dir.push('\\');
    dir.push_str(name);
    Some(dir)
}

/// 一个环境：种类、目录覆盖（默认目录是 `None`）、WSL 的发行版和发行版里的路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvSide {
    pub kind: EnvKind,
    pub dir: Option<String>,
    pub distro: Option<String>,
    pub linux_path: Option<String>,
}

impl EnvSide {
    fn of(dir: Option<String>) -> Self {
        let wsl = dir.as_deref().and_then(parse_wsl_unc);
        Self {
            kind: if wsl.is_some() {
                EnvKind::Wsl
            } else {
                EnvKind::Windows
            },
            distro: wsl.as_ref().map(|loc| loc.distro.clone()),
            linux_path: wsl.map(|loc| loc.linux_path),
            dir,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEnvView {
    pub app: String,
    /// 接着的环境。
    pub active: EnvSide,
    /// 能切过去的另一个环境；只有一个环境时是 `None`。
    pub other: Option<EnvSide>,
}

/// 另一个环境：停放的那个；没有停放记录、但接着的是 WSL 时，是默认目录那份 Windows 配置
/// （旧版把目录指到 WSL 的用户升级后，切换就自动出现）。
fn other_side(active: &EnvSide, parked: Option<settings::ParkedEnv>) -> Option<EnvSide> {
    match parked {
        Some(parked) => Some(EnvSide::of(parked.dir)),
        None if active.kind == EnvKind::Wsl => Some(EnvSide::of(None)),
        None => None,
    }
}

pub fn app_env_view(app: &AppType) -> AppEnvView {
    let active = EnvSide::of(settings::active_env_dir(app));
    let other = other_side(&active, settings::get_parked_env(app));
    AppEnvView {
        app: app.as_str().to_string(),
        active,
        other,
    }
}

pub fn app_env_views() -> Vec<AppEnvView> {
    ENV_APPS.iter().map(app_env_view).collect()
}

/// 接着的环境在共享数据库里的标记（见 [`settings::EnvMarks`]）。
pub fn read_env_marks(db: &Database, app: &AppType) -> Result<settings::EnvMarks, AppError> {
    let current_profile = match ProfileScope::for_app(app) {
        Some(scope) => db.get_current_profile_id(scope.as_str())?,
        None => None,
    };
    let enabled_prompt = db
        .get_prompts(app)?
        .into_values()
        .find(|prompt| prompt.enabled)
        .map(|prompt| prompt.id);
    Ok(settings::EnvMarks {
        current_profile,
        enabled_prompt,
    })
}

/// 把换进来的环境的标记写回数据库。只改标记，不写提示词文件（文件本来就是那个环境的）。
pub fn apply_env_marks(
    db: &Database,
    app: &AppType,
    marks: &settings::EnvMarks,
) -> Result<(), AppError> {
    if let Some(scope) = ProfileScope::for_app(app) {
        db.set_current_profile_id(scope.as_str(), marks.current_profile.as_deref())?;
    }
    for mut prompt in db.get_prompts(app)?.into_values() {
        let enabled = marks.enabled_prompt.as_deref() == Some(prompt.id.as_str());
        if prompt.enabled != enabled {
            prompt.enabled = enabled;
            db.save_prompt(app, &prompt)?;
        }
    }
    Ok(())
}

/// 「应用」页同时检测的发行版：用户选过的（包括选了不检测）；没选过时取哪个应用已经接着
/// 或停放的 WSL 目录所在的发行版（旧版把目录指到 WSL 的用户不用再选一次）。
pub fn detect_distro() -> Option<String> {
    settings::get_wsl_detect_choice().unwrap_or_else(|| {
        app_env_views().into_iter().find_map(|view| {
            [Some(view.active), view.other]
                .into_iter()
                .flatten()
                .find_map(|side| side.distro)
        })
    })
}

/// 切换到一半崩溃（设备状态换了、设置文件没换）时把设备状态换回来。启动时对每个应用跑一次。
pub fn reconcile(store: &DeviceStore, app: &AppType) -> Result<(), AppError> {
    finish_file_swap(store, app)?;
    let Some(tag) = state::env_dir(store, app.as_str())? else {
        return Ok(());
    };
    let active_key = dir_key(settings::active_env_dir(app).as_deref());
    if tag == active_key {
        return Ok(());
    }
    let parked_key = dir_key(
        settings::get_parked_env(app)
            .and_then(|parked| parked.dir)
            .as_deref(),
    );
    // 停放的状态是空的（直连、什么都没记）时 live-state 里没有那一条，照样要换：文件跟着换。
    if tag == parked_key {
        log::warn!(
            "{} 的设备状态属于停放的环境（上次切换环境没做完），换回来",
            app.as_str()
        );
        swap_state_and_files(store, app, &active_key)?;
    }
    // 其余情况是用户在设置页改了目录覆盖：状态跟着新目录走，和改目录覆盖的老行为一样。
    Ok(())
}

/// 随环境停放的设备文件（不在客户端目录里、却描述客户端文件的那些）。
fn device_files(store: &DeviceStore, app: &AppType) -> Vec<PathBuf> {
    match app {
        AppType::Codex => vec![
            store.file(crate::services::provider::codex_login::STASH_FILENAME),
            crate::codex_config::get_codex_managed_oauth_live_auth_marker_path(),
        ],
        _ => Vec::new(),
    }
}

fn parked_path(path: &Path) -> PathBuf {
    with_suffix(path, ".parked")
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

fn rename(from: &Path, to: &Path) -> Result<(), AppError> {
    std::fs::rename(from, to).map_err(|source| AppError::io(from, source))
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(AppError::io(path, source)),
    }
}

/// 备好「`path` 和 `path.parked` 互换」要写的临时文件，一个都还没换。
fn stage_swap(paths: &[PathBuf]) -> Result<Vec<state::StagedSwap>, AppError> {
    let mut staged = Vec::new();
    let result = (|| {
        for path in paths {
            let parked = parked_path(path);
            let active_bytes = read_optional(path)?;
            let parked_bytes = read_optional(&parked)?;
            if active_bytes.is_none() && parked_bytes.is_none() {
                continue;
            }
            for (target, bytes) in [(path.clone(), parked_bytes), (parked, active_bytes)] {
                let tmp = match bytes {
                    Some(bytes) => {
                        let tmp = with_suffix(&target, ".env-swap");
                        crate::config::atomic_write_private(&tmp, &bytes)?;
                        Some(tmp)
                    }
                    None => None,
                };
                staged.push(state::StagedSwap {
                    path: target,
                    staged: tmp,
                });
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(staged),
        Err(err) => {
            discard_staged(&staged);
            Err(err)
        }
    }
}

/// 按备好的临时文件换进去。可以重复执行：已经换进去的临时文件不在了，跳过。
fn publish_staged(files: &[state::StagedSwap]) -> Result<(), AppError> {
    for file in files {
        match &file.staged {
            Some(tmp) if tmp.exists() => rename(tmp, &file.path)?,
            Some(_) => {}
            None => match std::fs::remove_file(&file.path) {
                Ok(()) => {}
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(source) => return Err(AppError::io(&file.path, source)),
            },
        }
    }
    Ok(())
}

fn discard_staged(files: &[state::StagedSwap]) {
    for tmp in files.iter().filter_map(|file| file.staged.as_ref()) {
        let _ = std::fs::remove_file(tmp);
    }
}

/// 补完上次没换完的设备文件。
pub fn finish_file_swap(store: &DeviceStore, app: &AppType) -> Result<(), AppError> {
    let files = state::env_file_swap(store, app.as_str())?;
    if files.is_empty() {
        return Ok(());
    }
    publish_staged(&files)?;
    state::clear_env_file_swap(store, app.as_str())
}

/// 备好要换的设备文件，再把设备状态换成停放的那份（记成属于 `dir_key`）。文件怎么换和状态
/// 互换写在同一次 live-state 更新里，所以之后哪一步崩溃，启动时都能补完或整体换回来。
/// 文件还没换进去：调用方写完设置后调 [`finish_file_swap`]，或者用 [`undo_swap`] 撤回。
pub fn begin_swap(store: &DeviceStore, app: &AppType, dir_key: &str) -> Result<(), AppError> {
    finish_file_swap(store, app)?;
    let files = stage_swap(&device_files(store, app))?;
    if let Err(err) = state::swap_parked(store, app.as_str(), dir_key, files.clone()) {
        discard_staged(&files);
        return Err(err);
    }
    Ok(())
}

/// 撤回 [`begin_swap`]：设置没写成时把状态换回来，丢掉备好的文件。
pub fn undo_swap(store: &DeviceStore, app: &AppType, dir_key: &str) -> Result<(), AppError> {
    let files = state::env_file_swap(store, app.as_str())?;
    state::swap_parked(store, app.as_str(), dir_key, Vec::new())?;
    discard_staged(&files);
    Ok(())
}

fn swap_state_and_files(store: &DeviceStore, app: &AppType, dir_key: &str) -> Result<(), AppError> {
    begin_swap(store, app, dir_key)?;
    finish_file_swap(store, app)
}

/// 断开停放的环境时把它的设备文件挪到一旁（`.parked.disconnected-<时间>`），不删：里面可能
/// 是那个环境的官方登录。
pub fn set_aside_parked_files(store: &DeviceStore, app: &AppType) -> Result<(), AppError> {
    finish_file_swap(store, app)?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    for path in device_files(store, app) {
        let parked = parked_path(&path);
        match std::fs::metadata(&parked) {
            Ok(_) => {
                let mut name = parked.file_name().unwrap_or_default().to_os_string();
                name.push(format!(".disconnected-{stamp}"));
                rename(&parked, &parked.with_file_name(name))?;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(source) => return Err(AppError::io(&parked, source)),
        }
    }
    Ok(())
}

/// 发行版名只允许字母数字和 `-_.`：它会拼进 `wsl.exe -d` 的参数和网络路径。
pub fn is_valid_distro_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WslDistro {
    pub name: String,
    pub running: bool,
}

/// `wsl.exe -l -q` 的输出：老版本是 UTF-16LE，设了 `WSL_UTF8=1` 的新版本是 UTF-8。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn decode_wsl_output(bytes: &[u8]) -> String {
    let looks_utf16 = bytes.len() >= 2 && bytes.iter().skip(1).step_by(2).all(|b| *b == 0);
    if looks_utf16 {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn parse_distro_names(output: &str) -> Vec<String> {
    output
        .lines()
        .map(|line| line.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}'))
        .filter(|name| is_valid_distro_name(name))
        // Docker Desktop 自己的发行版不是给用户装工具用的。
        .filter(|name| !name.starts_with("docker-desktop"))
        .map(str::to_string)
        .collect()
}

#[cfg(target_os = "windows")]
fn run_wsl(args: &[&str]) -> Result<std::process::Output, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("wsl.exe")
        .args(args)
        .env("WSL_UTF8", "1")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("运行 wsl.exe 失败: {e}"))
}

/// 本机的 WSL 发行版。只列名字和是否在运行，不启动任何发行版。
#[cfg(target_os = "windows")]
pub fn list_wsl_distros() -> Result<Vec<WslDistro>, String> {
    let all = run_wsl(&["-l", "-q"])?;
    if !all.status.success() {
        // 没装 WSL 或没有发行版。
        return Ok(Vec::new());
    }
    let running = run_wsl(&["-l", "-q", "--running"])
        .ok()
        .filter(|out| out.status.success())
        .map(|out| parse_distro_names(&decode_wsl_output(&out.stdout)))
        .unwrap_or_default();
    Ok(parse_distro_names(&decode_wsl_output(&all.stdout))
        .into_iter()
        .map(|name| WslDistro {
            running: running.contains(&name),
            name,
        })
        .collect())
}

#[cfg(not(target_os = "windows"))]
pub fn list_wsl_distros() -> Result<Vec<WslDistro>, String> {
    Ok(Vec::new())
}

/// 发行版里默认用户的主目录。会启动没运行的发行版，只在用户点「接入」时调用。
#[cfg(target_os = "windows")]
pub fn wsl_home(distro: &str) -> Result<String, String> {
    if !is_valid_distro_name(distro) {
        return Err(format!("发行版名称无效: {distro}"));
    }
    let out = run_wsl(&["-d", distro, "--", "sh", "-c", "printf %s \"$HOME\""])?;
    let home = decode_wsl_output(&out.stdout).trim().to_string();
    if out.status.success() && home.starts_with('/') {
        Ok(home)
    } else {
        Err(format!(
            "读不到 {distro} 里的用户主目录：{}",
            decode_wsl_output(&out.stderr).trim()
        ))
    }
}

#[cfg(not(target_os = "windows"))]
pub fn wsl_home(_distro: &str) -> Result<String, String> {
    Err("只有 Windows 版能接入 WSL".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_wsl_hosts_and_slash_styles() {
        let expected = Some(WslLocation {
            distro: "Ubuntu-24.04".to_string(),
            linux_path: "/home/jason/.codex".to_string(),
        });
        assert_eq!(
            parse_wsl_unc(r"\\wsl.localhost\Ubuntu-24.04\home\jason\.codex"),
            expected
        );
        assert_eq!(
            parse_wsl_unc(r"\\wsl$\Ubuntu-24.04\home\jason\.codex\"),
            expected
        );
        assert_eq!(
            parse_wsl_unc("//wsl.localhost/Ubuntu-24.04/home/jason/.codex"),
            expected
        );
        assert_eq!(
            parse_wsl_unc(r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\jason\.codex"),
            expected
        );
    }

    #[test]
    fn non_wsl_paths_are_windows() {
        assert_eq!(parse_wsl_unc(r"C:\Users\jason\.codex"), None);
        assert_eq!(parse_wsl_unc(r"\\nas\share\.codex"), None);
        assert_eq!(parse_wsl_unc("~/.codex"), None);
        assert_eq!(env_kind_of(None), EnvKind::Windows);
        assert_eq!(
            env_kind_of(Some(r"\\wsl$\Debian\root\.claude")),
            EnvKind::Wsl
        );
    }

    #[test]
    fn builds_wsl_app_dirs_from_the_distro_home() {
        assert_eq!(
            wsl_app_dir("Ubuntu", "/home/jason", &AppType::Codex).as_deref(),
            Some(r"\\wsl.localhost\Ubuntu\home\jason\.codex")
        );
        assert_eq!(
            wsl_app_dir("Debian", "/root/", &AppType::GrokBuild).as_deref(),
            Some(r"\\wsl.localhost\Debian\root\.grok")
        );
        assert_eq!(wsl_app_dir("Ubuntu", "/home/a", &AppType::OpenCode), None);
    }

    #[test]
    fn wsl_without_parked_record_offers_the_default_windows_dir() {
        let active = EnvSide::of(Some(r"\\wsl.localhost\Ubuntu\home\a\.codex".into()));
        let other = other_side(&active, None).unwrap();
        assert_eq!(other.kind, EnvKind::Windows);
        assert_eq!(other.dir, None);

        let windows = EnvSide::of(None);
        assert_eq!(other_side(&windows, None), None);
    }

    #[test]
    fn decodes_utf16_and_utf8_distro_lists() {
        let utf16: Vec<u8> = "Ubuntu\r\ndocker-desktop\r\nDebian\r\n"
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        assert_eq!(
            parse_distro_names(&decode_wsl_output(&utf16)),
            vec!["Ubuntu", "Debian"]
        );
        assert_eq!(
            parse_distro_names(&decode_wsl_output("\u{feff}Ubuntu-24.04\n\n".as_bytes())),
            vec!["Ubuntu-24.04"]
        );
    }

    #[test]
    fn swaps_files_with_their_parked_copy() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("stash.json");
        let parked = parked_path(&live);
        let swap = || {
            let staged = stage_swap(std::slice::from_ref(&live)).unwrap();
            publish_staged(&staged).unwrap();
            // 重复补一次不改变结果。
            publish_staged(&staged).unwrap();
        };

        std::fs::write(&live, "windows").unwrap();
        swap();
        assert!(!live.exists());
        assert_eq!(std::fs::read_to_string(&parked).unwrap(), "windows");

        std::fs::write(&live, "wsl").unwrap();
        swap();
        assert_eq!(std::fs::read_to_string(&live).unwrap(), "windows");
        assert_eq!(std::fs::read_to_string(&parked).unwrap(), "wsl");

        swap();
        assert_eq!(std::fs::read_to_string(&live).unwrap(), "wsl");
        assert_eq!(std::fs::read_to_string(&parked).unwrap(), "windows");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().ends_with(".env-swap"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn swap_parked_moves_state_and_refuses_pending() {
        use crate::mode::state::{op, Mode, Pending, PendingTarget};

        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::at(dir.path());
        state::update(&store, |s| {
            s.apps.entry("codex".into()).or_default().mode = Some(Mode::Proxy);
        })
        .unwrap();

        state::swap_parked(
            &store,
            "codex",
            r"\\wsl.localhost\U\home\a\.codex",
            Vec::new(),
        )
        .unwrap();
        assert_eq!(state::mode_state(&store, "codex").unwrap().mode, None);
        assert_eq!(
            state::env_dir(&store, "codex").unwrap().as_deref(),
            Some(r"\\wsl.localhost\U\home\a\.codex")
        );

        state::swap_parked(&store, "codex", "", Vec::new()).unwrap();
        assert_eq!(
            state::mode_state(&store, "codex").unwrap().mode,
            Some(Mode::Proxy)
        );

        state::set_pending(
            &store,
            "codex",
            Some(Pending {
                op: op::SWITCH.to_string(),
                files: Vec::new(),
                target: PendingTarget::pointer(None),
                published: false,
            }),
        )
        .unwrap();
        assert!(state::swap_parked(&store, "codex", "x", Vec::new()).is_err());
        assert_eq!(
            state::mode_state(&store, "codex").unwrap().mode,
            Some(Mode::Proxy)
        );
    }
}
