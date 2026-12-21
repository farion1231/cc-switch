#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::process::{env_selects_node_mode, ProcessTracker, GRACEFUL_STOP_TIMEOUT};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::CacheKey;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::app_config::AppType;
#[cfg(target_os = "macos")]
use crate::desktop_app::is_macos_bundle;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::Duration;
#[cfg(any(target_os = "linux", test))]
use std::{collections::HashMap, sync::OnceLock};

#[cfg(target_os = "macos")]
pub(super) type Target = PathBuf;
#[cfg(target_os = "linux")]
pub(super) type Target = LinuxTarget;

// A package launcher (or symlink to it) is not necessarily the image shown in /proc.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LinuxTarget {
    pub(super) launcher: PathBuf,
    pub(super) executable: PathBuf,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Default)]
pub(super) struct Discovery {
    #[cfg(target_os = "linux")]
    linux: OnceLock<LinuxDesktopIndex>,
}

#[cfg(target_os = "macos")]
const MACOS_QUIT_SCRIPT: &str = "on run argv\ntell application (item 1 of argv) to quit\nend run";

/// macOS 桌面版识别：`Codex.app` 直接认定；`ChatGPT.app` 可能是独立聊天客户端，必须检查内含
/// Codex CLI 资源，避免同时装有旧版 ChatGPT.app 和 Codex.app 时误判。
#[cfg(any(target_os = "macos", test))]
fn is_macos_codex_desktop_bundle(bundle: &Path) -> bool {
    if bundle
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("Codex.app"))
    {
        return true;
    }
    crate::codex_config::CODEX_DESKTOP_CLI_IN_BUNDLE
        .iter()
        .any(|rel| bundle.join(rel).is_file())
        || bundle
            .join(crate::codex_config::CODEX_DESKTOP_CLI_PACKAGE_IN_BUNDLE)
            .is_file()
}

#[cfg(any(target_os = "macos", test))]
fn find_macos_codex_bundle_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    crate::codex_config::CODEX_DESKTOP_APP_BUNDLES
        .iter()
        .find_map(|bundle| {
            crate::desktop_app::find_macos_bundle_in(dirs, bundle, is_macos_codex_desktop_bundle)
        })
}

#[cfg(target_os = "macos")]
pub(super) fn find_target(key: &CacheKey, home: &Path, _discovery: &Discovery) -> Option<Target> {
    use crate::desktop_app::find_macos_bundle;

    match key.app {
        AppType::Codex => {
            find_macos_codex_bundle_in(&[PathBuf::from("/Applications"), home.join("Applications")])
        }
        AppType::ClaudeDesktop => crate::claude_desktop_config::macos_app_bundle_candidates()
            .into_iter()
            .find(|path| is_macos_bundle(path)),
        AppType::OpenCode => find_macos_bundle(home, "OpenCode.app"),
        AppType::Agy => {
            crate::agy_config::desktop_launch_target().filter(|path| is_macos_bundle(path))
        }
        AppType::Dsh => find_macos_bundle(home, "DeepSeek Harness.app"),
        AppType::WorkBuddy => {
            let edition = key
                .workbuddy_edition
                .unwrap_or_else(crate::workbuddy_config::current_edition);
            edition
                .mac_app_bundle_names()
                .iter()
                .find_map(|bundle| find_macos_bundle(home, bundle))
        }
        AppType::ZCode => find_macos_bundle(home, "ZCode.app"),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
pub(super) fn is_current(target: &Path, key: &CacheKey) -> bool {
    if !is_macos_bundle(target) {
        return false;
    }
    if key.app == AppType::Codex {
        return is_macos_codex_desktop_bundle(target);
    }
    if key.app == AppType::Agy {
        return !target.join("Contents/Resources/app/product.json").is_file();
    }
    true
}

#[cfg(target_os = "macos")]
pub(super) fn is_running(target: &Path, _key: &CacheKey) -> Result<bool, String> {
    let mut tracker = MacOsProcessTracker::new(target);
    Ok(!tracker.matching_pids()?.is_empty())
}

#[cfg(target_os = "macos")]
pub(super) fn stop(target: &Path, key: &CacheKey, label: &str) -> Result<(), String> {
    if !is_current(target, key) {
        return Err(format!("{label} desktop bundle is no longer available"));
    }
    let mut tracker = MacOsProcessTracker::new(target);
    let mut remaining = tracker.matching_pids()?;
    if remaining.is_empty() {
        return Ok(());
    }

    let _ = Command::new("osascript")
        .arg("-e")
        .arg(MACOS_QUIT_SCRIPT)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    tracker.wait_for_exit(&mut remaining, GRACEFUL_STOP_TIMEOUT)?;
    if remaining.is_empty() {
        return Ok(());
    }

    for &pid in &remaining {
        if tracker.matches_pid(pid) {
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        }
    }
    tracker.wait_for_exit(&mut remaining, Duration::from_secs(2))?;
    if remaining.is_empty() {
        return Ok(());
    }

    for &pid in &remaining {
        if tracker.matches_pid(pid) {
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        }
    }
    tracker.wait_for_exit(&mut remaining, Duration::from_secs(3))?;
    if remaining.is_empty() {
        return Ok(());
    }

    let pids = remaining
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "{label} did not exit completely; remaining process IDs: {pids}"
    ))
}

#[cfg(target_os = "macos")]
pub(super) fn launch(target: &Path, label: &str) -> Result<(), String> {
    if !is_macos_bundle(target) {
        return Err(format!("{label} desktop bundle is no longer available"));
    }
    let status = Command::new("open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("Failed to launch {label}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "Failed to launch {label}: open exited with {status}"
        ))
    }
}

#[cfg(any(target_os = "macos", test))]
fn macos_bundle_process_prefixes(bundle: &Path) -> Vec<PathBuf> {
    let mut prefixes = Vec::new();
    let mut push_bundle = |root: &Path| {
        for sub in ["Contents/MacOS", "Contents/Frameworks"] {
            let prefix = root.join(sub);
            if !prefixes.contains(&prefix) {
                prefixes.push(prefix);
            }
        }
    };
    push_bundle(bundle);
    if let Ok(canonical) = std::fs::canonicalize(bundle) {
        push_bundle(&canonical);
    }
    prefixes
}

#[cfg(target_os = "macos")]
struct MacOsProcessTracker {
    bundle_prefixes: Vec<PathBuf>,
}

#[cfg(target_os = "macos")]
impl MacOsProcessTracker {
    fn new(bundle: &Path) -> Self {
        Self {
            bundle_prefixes: macos_bundle_process_prefixes(bundle),
        }
    }

    fn matches_command(&self, comm: &str) -> bool {
        macos_comm_matches_bundle_prefixes(comm, &self.bundle_prefixes)
    }
}

#[cfg(target_os = "macos")]
impl ProcessTracker for MacOsProcessTracker {
    type Pid = u32;

    fn matching_pids(&mut self) -> Result<Vec<u32>, String> {
        let output = Command::new("ps")
            .args(["-axo", "pid=,comm="])
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("Failed to list processes: {error}"))?;
        if !output.status.success() {
            return Err(format!("ps exited with status {}", output.status));
        }
        let current_pid = std::process::id();
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout
            .lines()
            .filter_map(parse_ps_pid_and_comm)
            .filter(|(pid, comm)| {
                *pid != current_pid && self.matches_command(comm) && !macos_runs_as_node(*pid)
            })
            .map(|(pid, _)| pid)
            .collect())
    }

    fn matches_pid(&mut self, pid: u32) -> bool {
        let Ok(output) = Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .stdin(Stdio::null())
            .output()
        else {
            return false;
        };
        if !output.status.success() {
            return false;
        }
        let comm = String::from_utf8_lossy(&output.stdout);
        self.matches_command(comm.trim()) && !macos_runs_as_node(pid)
    }
}

/// Arguments and environment of one process (`KERN_PROCARGS2`), separated by NUL bytes.
/// `None` when the process is gone or belongs to another user.
#[cfg(target_os = "macos")]
fn macos_process_strings(pid: u32) -> Option<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut read = |buffer: *mut libc::c_void, size: &mut libc::size_t| unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            buffer,
            size,
            std::ptr::null_mut(),
            0,
        ) == 0
    };
    let mut size = 0;
    if !read(std::ptr::null_mut(), &mut size) {
        return None;
    }
    let mut buffer = vec![0u8; size];
    if !read(buffer.as_mut_ptr().cast(), &mut size) {
        return None;
    }
    buffer.truncate(size);
    Some(buffer)
}

#[cfg(target_os = "macos")]
fn macos_runs_as_node(pid: u32) -> bool {
    macos_process_strings(pid)
        .is_some_and(|strings| env_selects_node_mode(strings.split(|&byte| byte == 0)))
}

#[cfg(any(target_os = "macos", test))]
fn parse_ps_pid_and_comm(line: &str) -> Option<(u32, &str)> {
    let trimmed = line.trim_start();
    let split = trimmed.find(char::is_whitespace)?;
    let pid = trimmed[..split].parse::<u32>().ok()?;
    let comm = trimmed[split..].trim();
    (!comm.is_empty()).then_some((pid, comm))
}

#[cfg(any(target_os = "macos", test))]
fn macos_comm_matches_bundle_prefixes(comm: &str, bundle_prefixes: &[PathBuf]) -> bool {
    let path = Path::new(comm.trim());
    bundle_prefixes
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

#[cfg(target_os = "linux")]
pub(super) fn is_current(target: &Target, key: &CacheKey) -> bool {
    if key.app == AppType::Agy
        && target
            .executable
            .parent()
            .is_some_and(crate::desktop_app::is_vscode_ide)
    {
        return false;
    }
    if key.app == AppType::WorkBuddy {
        let edition = key
            .workbuddy_edition
            .unwrap_or_else(crate::workbuddy_config::current_edition);
        return LinuxTarget::resolve(key.app.as_str(), &target.launcher, Some(edition)).as_ref()
            == Some(target);
    }
    LinuxTarget::resolve(key.app.as_str(), &target.launcher, None).as_ref() == Some(target)
}

#[cfg(target_os = "linux")]
pub(super) fn find_target(key: &CacheKey, home: &Path, discovery: &Discovery) -> Option<Target> {
    if key.app == AppType::Agy {
        if let Some(path) = crate::agy_config::desktop_launch_target() {
            if let Some(resolved) = LinuxTarget::resolve(key.app.as_str(), &path, None) {
                return Some(resolved);
            }
        }
    }
    if key.app == AppType::WorkBuddy {
        let edition = key
            .workbuddy_edition
            .unwrap_or_else(crate::workbuddy_config::current_edition);
        if let Some(bin) = crate::workbuddy_config::find_linux_bin(edition) {
            if let Some(resolved) = LinuxTarget::resolve("workbuddy", &bin, Some(edition)) {
                return Some(resolved);
            }
        }
    }

    let packages: &[&str] = match key.app {
        AppType::Codex => &[
            "/usr/lib/chatgpt/codex-launcher",
            "/usr/lib/chatgpt/ChatGPT",
            "/usr/lib/chatgpt/chatgpt",
            "/opt/ChatGPT/ChatGPT",
            "/opt/chatgpt/ChatGPT",
            "/opt/chatgpt/chatgpt",
            "/opt/Codex/Codex",
            "/opt/codex-desktop/codex-desktop",
            "/usr/lib/codex-desktop/codex-desktop",
        ],
        AppType::ClaudeDesktop => CLAUDE_PACKAGES,
        AppType::OpenCode => &[],
        AppType::Agy => &[
            "/opt/Antigravity/antigravity",
            "/usr/bin/antigravity",
            "/usr/local/bin/antigravity",
        ],
        AppType::Dsh => &[
            "/opt/DeepSeek Harness/deepseek-harness",
            "/opt/deepseek-harness/deepseek-harness",
            "/usr/lib/deepseek-harness/deepseek-harness",
        ],
        AppType::WorkBuddy => &[],
        AppType::ZCode => &["/opt/ZCode/zcode", "/opt/zcode/zcode"],
        _ => return None,
    };

    let index = discovery.linux.get_or_init(|| LinuxDesktopIndex {
        executable_directories: linux_desktop_executable_directories(home),
        data_directories: linux_desktop_data_directories(home),
        ..Default::default()
    });
    index.find(key.app.as_str(), home, packages, key.workbuddy_edition)
}

#[cfg(target_os = "linux")]
pub(super) fn is_running(target: &Target, _key: &CacheKey) -> Result<bool, String> {
    let mut tracker = LinuxProcessTracker::new(target);
    Ok(!tracker.matching_pids()?.is_empty())
}

#[cfg(target_os = "linux")]
pub(super) fn stop(target: &Target, key: &CacheKey, label: &str) -> Result<(), String> {
    if !is_current(target, key) {
        return Err(format!("{label} desktop executable is no longer available"));
    }
    let mut tracker = LinuxProcessTracker::new(target);
    let mut remaining = tracker.matching_pids()?;
    if remaining.is_empty() {
        return Ok(());
    }

    for &pid in &remaining {
        if tracker.matches_pid(pid) {
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        }
    }
    tracker.wait_for_exit(&mut remaining, GRACEFUL_STOP_TIMEOUT)?;
    if remaining.is_empty() {
        return Ok(());
    }

    for &pid in &remaining {
        if tracker.matches_pid(pid) {
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        }
    }
    tracker.wait_for_exit(&mut remaining, Duration::from_secs(5))?;
    if remaining.is_empty() {
        return Ok(());
    }

    let pids = remaining
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "{label} did not exit completely; remaining process IDs: {pids}"
    ))
}

#[cfg(target_os = "linux")]
pub(super) fn launch(target: &Target, label: &str) -> Result<(), String> {
    if !linux_executable(&target.launcher) {
        return Err(format!("{label} desktop executable is no longer available"));
    }
    crate::host_open::spawn_host_executable(&target.launcher, label)
}

#[cfg(target_os = "linux")]
struct LinuxProcessTracker {
    executable: PathBuf,
    canonical_executable: Option<PathBuf>,
    launcher: PathBuf,
    canonical_launcher: Option<PathBuf>,
}

#[cfg(target_os = "linux")]
impl LinuxProcessTracker {
    fn new(target: &LinuxTarget) -> Self {
        Self {
            executable: target.executable.clone(),
            canonical_executable: std::fs::canonicalize(&target.executable).ok(),
            launcher: target.launcher.clone(),
            canonical_launcher: std::fs::canonicalize(&target.launcher).ok(),
        }
    }

    fn matches_path(&self, candidate: &Path) -> bool {
        if candidate == self.executable
            || candidate == self.launcher
            || self
                .canonical_executable
                .as_ref()
                .is_some_and(|exe| candidate == exe)
            || self
                .canonical_launcher
                .as_ref()
                .is_some_and(|launcher| candidate == launcher)
        {
            return true;
        }
        std::fs::canonicalize(candidate).ok().is_some_and(|canon| {
            self.canonical_executable
                .as_ref()
                .is_some_and(|exe| &canon == exe)
                || self
                    .canonical_launcher
                    .as_ref()
                    .is_some_and(|launcher| &canon == launcher)
        })
    }

    fn matches_proc_dir(&self, pid_dir: &Path) -> bool {
        self.matches_image(pid_dir)
            && !std::fs::read(pid_dir.join("environ"))
                .is_ok_and(|env| env_selects_node_mode(env.split(|&byte| byte == 0)))
    }

    fn matches_image(&self, pid_dir: &Path) -> bool {
        if let Ok(exe) = std::fs::read_link(pid_dir.join("exe")) {
            let exe_name = exe.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if self.matches_path(&exe) {
                return true;
            }
            // Electron / Node main entrypoints (for example Nix wrappers) run under electron/node.
            if matches!(exe_name, "electron" | "node")
                || exe_name.starts_with("electron")
                || exe_name.starts_with("node")
            {
                if let Ok(cmdline) = std::fs::read(pid_dir.join("cmdline")) {
                    if let Some(entry) = cmdline
                        .split(|&b| b == 0)
                        .nth(1)
                        .and_then(|arg| std::str::from_utf8(arg).ok())
                    {
                        if self.matches_path(Path::new(entry)) {
                            return true;
                        }
                    }
                }
            }
        }
        if let Ok(env) = std::fs::read(pid_dir.join("environ")) {
            for entry in env.split(|&b| b == 0) {
                if let Some(appimage) = entry
                    .strip_prefix(b"APPIMAGE=")
                    .and_then(|val| std::str::from_utf8(val).ok())
                {
                    if self.matches_path(Path::new(appimage)) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

#[cfg(target_os = "linux")]
impl ProcessTracker for LinuxProcessTracker {
    type Pid = u32;

    fn matching_pids(&mut self) -> Result<Vec<u32>, String> {
        let entries =
            std::fs::read_dir("/proc").map_err(|error| format!("Failed to read /proc: {error}"))?;
        let current_pid = std::process::id();
        let mut pids = Vec::new();
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            if pid != current_pid && self.matches_proc_dir(&entry.path()) {
                pids.push(pid);
            }
        }
        Ok(pids)
    }

    fn matches_pid(&mut self, pid: u32) -> bool {
        self.matches_proc_dir(&PathBuf::from(format!("/proc/{pid}")))
    }
}

#[cfg(any(target_os = "linux", test))]
const CLAUDE_PACKAGES: &[&str] = &["/opt/Claude/claude", "/opt/claude-desktop/claude"];

#[cfg(any(target_os = "linux", test))]
const OPENCODE_DESKTOP_NAMES: &[&str] = &[
    "ai.opencode.desktop",
    "ai.opencode.desktop.beta",
    "ai.opencode.desktop.dev",
    "opencode-desktop",
    "@opencode-aidesktop",
    "OpenCode",
    "OpenCode Desktop",
];

#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
struct LinuxDesktopIndex {
    executable_directories: Vec<PathBuf>,
    data_directories: Vec<PathBuf>,
    entries: OnceLock<HashMap<&'static str, LinuxTarget>>,
    appimages: OnceLock<HashMap<&'static str, LinuxTarget>>,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxDesktopIndex {
    fn find(
        &self,
        app: &str,
        home: &Path,
        packages: &[&str],
        workbuddy_edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
    ) -> Option<LinuxTarget> {
        let names: &[&str] = match app {
            "codex" => &["chatgpt", "codex-desktop"],
            "claude-desktop" => &["claude-desktop"],
            "opencode" => OPENCODE_DESKTOP_NAMES,
            "agy" => &["antigravity"],
            "dsh" => &["deepseek-harness", "dsh-desktop"],
            "workbuddy" => workbuddy_edition
                .map(|ed| ed.linux_bin_names())
                .unwrap_or(&["workbuddy", "workbuddy-app"]),
            "zcode" => &["zcode"],
            _ => return None,
        };
        let direct = self
            .executable_directories
            .iter()
            .flat_map(|directory| names.iter().map(move |name| directory.join(name)));
        if let Some(path) = direct
            .chain(packages.iter().map(PathBuf::from))
            .find_map(|path| LinuxTarget::resolve(app, &path, workbuddy_edition))
        {
            return Some(path);
        }

        let entries = self.entries.get_or_init(|| {
            scan_linux_desktop_entries(&self.data_directories, &self.executable_directories)
        });
        let entry_key = if app == "workbuddy" {
            match workbuddy_edition {
                Some(crate::workbuddy_config::WorkBuddyEdition::Global) => "workbuddy:global",
                _ => "workbuddy:cn",
            }
        } else {
            app
        };
        if let Some(target) = entries.get(entry_key) {
            return Some(target.clone());
        }

        let appimages = self.appimages.get_or_init(|| scan_linux_appimages(home));
        appimages.get(app).cloned()
    }
}

#[cfg(target_os = "linux")]
fn linux_desktop_executable_directories(home: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![
        home.join(".local/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
    ];
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.is_absolute() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

#[cfg(target_os = "linux")]
fn linux_desktop_data_directories(home: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push = |dir: PathBuf| {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if let Some(xdg_data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        push(PathBuf::from(xdg_data_home).join("applications"));
    }
    push(home.join(".local/share/applications"));
    if let Some(xdg_data_dirs) = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
        for dir in std::env::split_paths(&xdg_data_dirs) {
            if dir.is_absolute() {
                push(dir.join("applications"));
            }
        }
    }
    push(PathBuf::from("/usr/local/share/applications"));
    push(PathBuf::from("/usr/share/applications"));
    dirs
}

#[cfg(any(target_os = "linux", test))]
fn resolve_desktop_command(command: &str, executable_directories: &[PathBuf]) -> Option<PathBuf> {
    let path = Path::new(command);
    if path.components().count() > 1 || path.is_absolute() {
        return Some(path.to_path_buf());
    }
    executable_directories
        .iter()
        .map(|dir| dir.join(command))
        .find(|candidate| linux_executable(candidate))
}

#[cfg(any(target_os = "linux", test))]
fn scan_linux_desktop_entries(
    data_directories: &[PathBuf],
    executable_directories: &[PathBuf],
) -> HashMap<&'static str, LinuxTarget> {
    let mut found = HashMap::new();
    for dir in data_directories {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let Some((entry_key, command)) = parse_linux_desktop_entry(&stem, &content) else {
                continue;
            };
            if found.contains_key(entry_key) {
                continue;
            }
            let Some(command_path) = resolve_desktop_command(&command, executable_directories)
            else {
                continue;
            };
            let (app, edition) = match entry_key {
                "workbuddy:cn" => (
                    "workbuddy",
                    Some(crate::workbuddy_config::WorkBuddyEdition::Cn),
                ),
                "workbuddy:global" => (
                    "workbuddy",
                    Some(crate::workbuddy_config::WorkBuddyEdition::Global),
                ),
                other => (other, None),
            };
            if let Some(target) = LinuxTarget::resolve(app, &command_path, edition) {
                found.insert(entry_key, target);
            }
        }
    }
    found
}

#[cfg(any(target_os = "linux", test))]
fn scan_linux_appimages(home: &Path) -> HashMap<&'static str, LinuxTarget> {
    let mut found = HashMap::new();
    for dir in [
        home.join("Applications"),
        home.join("AppImages"),
        home.join(".local/bin"),
    ] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(app) = linux_appimage_app(&path) else {
                continue;
            };
            if let Some(target) = LinuxTarget::resolve(app, &path, None) {
                found.entry(app).or_insert(target);
            }
        }
    }
    found
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_desktop_entry(stem: &str, content: &str) -> Option<(&'static str, String)> {
    let mut in_desktop_entry = false;
    let mut exec: Option<&str> = None;
    let mut codex = is_codex_desktop_identifier(stem);
    let mut claude = stem.contains("claude") && !stem.contains("claude-code");
    let mut opencode = stem.contains("opencode");
    let mut agy = stem.contains("antigravity");
    let mut dsh = stem.contains("deepseek-harness") || stem.contains("deepseek_harness");
    let mut workbuddy = stem.contains("workbuddy");
    let mut zcode = stem.contains("zcode");

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_desktop_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "NoDisplay" | "Hidden" if value.eq_ignore_ascii_case("true") => return None,
            "Type" if !value.eq_ignore_ascii_case("Application") => return None,
            "Exec" => exec = Some(value),
            "Name" => {
                let lower = value.to_ascii_lowercase();
                codex |= is_codex_desktop_identifier(&lower);
                claude |= lower == "claude" || lower == "claude desktop";
                opencode |= lower == "opencode"
                    || lower.starts_with("opencode beta")
                    || lower.starts_with("opencode dev")
                    || lower == "opencode desktop";
                agy |= lower == "antigravity" || lower == "antigravity desktop";
                dsh |= lower == "deepseek harness" || lower == "deepseek-harness";
                workbuddy |= lower == "workbuddy" || lower == "workbuddy ai";
                zcode |= lower == "zcode";
            }
            "Icon" | "StartupWMClass" => {
                let lower = value.to_ascii_lowercase();
                codex |= is_codex_desktop_identifier(&lower);
                claude |= lower.contains("claude") && !lower.contains("claude-code");
                opencode |= lower.starts_with("ai.opencode.desktop")
                    || matches!(lower.as_str(), "@opencode-aidesktop" | "opencode");
                agy |= lower.contains("antigravity");
                dsh |= lower.contains("deepseek-harness") || lower.contains("deepseek harness");
                workbuddy |= lower.contains("workbuddy");
                zcode |= lower.contains("zcode");
            }
            _ => {}
        }
    }

    if !(codex || claude || opencode || agy || dsh || workbuddy || zcode) {
        return None;
    }

    let mut tokens = tokenize_linux_desktop_exec(exec?).into_iter();
    let mut command = tokens.next()?;
    if Path::new(&command).file_name().and_then(|s| s.to_str()) == Some("env") {
        command = tokens.find(|token| !token.contains('='))?;
    }
    let entry_key = linux_gui_command(Path::new(&command))?;
    let matches = match entry_key {
        "codex" => codex && !stem.contains("codex-cli") && !stem.contains("codex_cli"),
        "claude-desktop" => claude,
        "opencode" => opencode,
        "agy" => agy,
        "dsh" => dsh,
        "workbuddy:cn" | "workbuddy:global" => workbuddy,
        "zcode" => zcode,
        _ => false,
    };
    matches.then_some((entry_key, command))
}

#[cfg(any(target_os = "linux", test))]
fn is_codex_desktop_identifier(value: &str) -> bool {
    matches!(
        value,
        "chatgpt"
            | "openai-chatgpt"
            | "openai.chatgpt"
            | "com.openai.chatgpt"
            | "codex"
            | "openai-codex-electron"
    ) || value.starts_with("chatgpt-")
        || value.starts_with("chatgpt.")
        || value.contains("codex-desktop")
        || value.contains("codex_desktop")
}

#[cfg(any(target_os = "linux", test))]
fn linux_appimage_app(path: &Path) -> Option<&'static str> {
    let lower = path.file_name()?.to_str()?.to_ascii_lowercase();
    if !lower.ends_with(".appimage") {
        return None;
    }
    if lower.contains("opencode") || lower.contains("ai.opencode.desktop") {
        Some("opencode")
    } else if lower.contains("deepseek-harness") || lower.contains("deepseek_harness") {
        Some("dsh")
    } else if lower.contains("zcode") {
        Some("zcode")
    } else if lower.contains("claude") && !lower.contains("claude-code") {
        Some("claude-desktop")
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_gui_command(path: &Path) -> Option<&'static str> {
    if let Some(app) = linux_appimage_app(path) {
        return Some(app);
    }
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    if name.eq_ignore_ascii_case("chatgpt")
        || matches!(
            name,
            "Codex" | "codex-desktop" | "codex-launcher" | "chatgpt-launcher.sh"
        )
    {
        Some("codex")
    } else if name == "claude-desktop"
        || CLAUDE_PACKAGES
            .iter()
            .any(|package| path == Path::new(package))
    {
        Some("claude-desktop")
    } else if OPENCODE_DESKTOP_NAMES
        .iter()
        .any(|expected| expected.eq_ignore_ascii_case(name))
    {
        Some("opencode")
    } else if lower == "antigravity" {
        Some("agy")
    } else if matches!(
        lower.as_str(),
        "deepseek-harness" | "deepseek harness" | "dsh-desktop"
    ) {
        Some("dsh")
    } else if matches!(lower.as_str(), "workbuddy" | "workbuddy-app") {
        Some("workbuddy:cn")
    } else if matches!(
        lower.as_str(),
        "workbuddy-ai" | "workbuddyai" | "workbuddy-ai-app"
    ) {
        Some("workbuddy:global")
    } else if lower == "zcode" {
        Some("zcode")
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
impl LinuxTarget {
    fn resolve(
        app: &str,
        launcher: &Path,
        workbuddy_edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
    ) -> Option<Self> {
        if !linux_executable(launcher) {
            return None;
        }
        let resolved = std::fs::canonicalize(launcher).ok()?;
        let gui = linux_gui_command(&resolved)?;
        let resolved_app = if gui.starts_with("workbuddy:") {
            "workbuddy"
        } else {
            gui
        };
        if resolved_app != app {
            return None;
        }
        if app == "agy"
            && resolved
                .parent()
                .is_some_and(crate::desktop_app::is_vscode_ide)
        {
            return None;
        }
        if app == "workbuddy" {
            if let Some(edition) = workbuddy_edition {
                let name = resolved.file_name()?.to_str()?;
                if !edition
                    .linux_bin_names()
                    .iter()
                    .any(|expected| name.eq_ignore_ascii_case(expected))
                {
                    return None;
                }
            }
        }
        let executable = if app == "codex" {
            linux_codex_image(resolved)?
        } else {
            resolved
        };
        Some(Self {
            launcher: launcher.to_owned(),
            executable,
        })
    }
}

#[cfg(target_os = "linux")]
use crate::host_open::is_executable as linux_executable;

#[cfg(all(test, not(target_os = "linux")))]
fn linux_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(any(target_os = "linux", test))]
fn has_linux_gui_resources(executable: &Path) -> bool {
    let Some(parent) = executable.parent() else {
        return false;
    };
    let resources = parent.join("resources");
    resources.join("app.asar").is_file()
        || resources.join("app-update.yml").is_file()
        || parent.join("resources.pak").is_file()
}

#[cfg(any(target_os = "linux", test))]
fn is_codex_gui_image(path: &Path) -> bool {
    linux_executable(path)
        && (path.file_name().and_then(|n| n.to_str()) == Some("codex-desktop")
            || has_linux_gui_resources(path))
}

#[cfg(any(target_os = "linux", test))]
fn linux_codex_image(resolved: PathBuf) -> Option<PathBuf> {
    let name = resolved.file_name()?.to_str()?;
    if matches!(name, "codex-launcher" | "chatgpt-launcher.sh") {
        // The packaged symlink points to a script, which execs its sibling GUI.
        return ["ChatGPT", "Codex"]
            .into_iter()
            .map(|image| resolved.with_file_name(image))
            .find(|path| is_codex_gui_image(path));
    }
    if name == "codex-desktop" || has_linux_gui_resources(&resolved) {
        return Some(resolved);
    }
    // Some packages install a small /usr/bin/chatgpt wrapper. Recognize only
    // an explicit absolute `exec` target; never evaluate or launch the script.
    if !name.eq_ignore_ascii_case("chatgpt") || resolved.metadata().ok()?.len() > 32 * 1024 {
        return None;
    }
    let script = std::fs::read_to_string(&resolved).ok()?;
    if !script.starts_with("#!") || script.contains('\0') {
        return None;
    }
    let line = script
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("exec "))?;
    let image = PathBuf::from(tokenize_linux_desktop_exec(line).first()?);
    is_codex_gui_image(&image).then_some(image)
}

#[cfg(any(target_os = "linux", test))]
fn tokenize_linux_desktop_exec(exec: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in exec.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => in_quotes = !in_quotes,
            ch if ch.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            ch => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn desktop_exec_path(path: &Path) -> String {
        // Normalize Windows backslashes so tokenize_linux_desktop_exec does not treat them as escapes.
        path.to_string_lossy().replace('\\', "/")
    }

    fn write_executable(path: &Path, contents: &[u8]) {
        fs::write(path, contents).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn macos_bundle_matching_isolates_editions() {
        let prefixes = macos_bundle_process_prefixes(Path::new("/Applications/WorkBuddy.app"));
        assert!(macos_comm_matches_bundle_prefixes(
            "/Applications/WorkBuddy.app/Contents/MacOS/Electron",
            &prefixes
        ));
        assert!(macos_comm_matches_bundle_prefixes(
            "/Applications/WorkBuddy.app/Contents/Frameworks/WorkBuddy Helper.app/Contents/MacOS/WorkBuddy Helper",
            &prefixes
        ));
        assert!(!macos_comm_matches_bundle_prefixes(
            "/Applications/WorkBuddy AI.app/Contents/MacOS/Electron",
            &prefixes
        ));

        let codex_prefixes = macos_bundle_process_prefixes(Path::new("/Applications/ChatGPT.app"));
        assert!(macos_comm_matches_bundle_prefixes(
            "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT",
            &codex_prefixes
        ));
        assert!(macos_comm_matches_bundle_prefixes(
            "/Applications/ChatGPT.app/Contents/Frameworks/ChatGPT Helper.app/Contents/MacOS/ChatGPT Helper",
            &codex_prefixes
        ));
        assert!(!macos_comm_matches_bundle_prefixes(
            "/Applications/ChatGPT.app/Contents/Resources/cua_node/bin/node_repl",
            &codex_prefixes
        ));
        assert!(!macos_comm_matches_bundle_prefixes(
            "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex",
            &codex_prefixes
        ));
        assert_eq!(
            parse_ps_pid_and_comm("  4321 /Applications/Antigravity.app/Contents/MacOS/Electron "),
            Some((
                4321,
                "/Applications/Antigravity.app/Contents/MacOS/Electron"
            ))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_process_strings_include_arguments_of_a_live_process() {
        let strings = macos_process_strings(std::process::id()).unwrap();
        let program = std::env::args().next().unwrap();
        assert!(strings
            .split(|&byte| byte == 0)
            .any(|entry| entry == program.as_bytes()));
    }

    #[test]
    fn macos_codex_bundle_requires_codex_resources_for_chatgpt_app() {
        let dir = tempfile::tempdir().unwrap();
        let apps_dir = dir.path().join("Applications");
        let standalone_chatgpt = apps_dir.join("ChatGPT.app");
        let codex_fallback = apps_dir.join("Codex.app");

        fs::create_dir_all(standalone_chatgpt.join("Contents")).unwrap();
        fs::write(standalone_chatgpt.join("Contents/Info.plist"), "").unwrap();
        fs::create_dir_all(codex_fallback.join("Contents")).unwrap();
        fs::write(codex_fallback.join("Contents/Info.plist"), "").unwrap();

        let dirs = vec![apps_dir];
        assert_eq!(
            find_macos_codex_bundle_in(&dirs).as_deref(),
            Some(codex_fallback.as_path())
        );

        let cli_bin = standalone_chatgpt.join("Contents/Resources/codex-cli/bin/codex");
        fs::create_dir_all(cli_bin.parent().unwrap()).unwrap();
        fs::write(cli_bin, "").unwrap();

        assert_eq!(
            find_macos_codex_bundle_in(&dirs).as_deref(),
            Some(standalone_chatgpt.as_path())
        );
    }

    #[test]
    fn codex_linux_desktop_resolves_the_official_chatgpt_entry() {
        let dir = tempfile::tempdir().unwrap();
        let gui = dir.path().join("ChatGPT");
        write_executable(&gui, b"");
        fs::create_dir_all(dir.path().join("resources")).unwrap();
        fs::write(dir.path().join("resources/app.asar"), "").unwrap();

        let desktop = dir.path().join("chatgpt.desktop");
        let exec_path = desktop_exec_path(&gui);
        fs::write(
            &desktop,
            format!("[Desktop Entry]\nType=Application\nName=ChatGPT\nExec=\"{exec_path}\" %U\n"),
        )
        .unwrap();

        let index = LinuxDesktopIndex {
            executable_directories: vec![],
            data_directories: vec![dir.path().to_path_buf()],
            ..Default::default()
        };
        let resolved = index.find("codex", dir.path(), &[], None).unwrap();
        assert_eq!(resolved.launcher, gui);
    }

    #[test]
    fn linux_desktop_entries_resolve_opencode_agy_dsh_and_zcode() {
        let dir = tempfile::tempdir().unwrap();
        let opencode = dir.path().join("opencode-desktop");
        let agy = dir.path().join("antigravity");
        let dsh = dir.path().join("deepseek-harness");
        let zcode = dir.path().join("zcode");
        for bin in [&opencode, &agy, &dsh, &zcode] {
            write_executable(bin, b"");
        }

        fs::write(
            dir.path().join("opencode.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=OpenCode\nExec=\"{}\"\n",
                desktop_exec_path(&opencode)
            ),
        )
        .unwrap();
        fs::write(
            dir.path().join("antigravity.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=Antigravity\nExec=\"{}\"\n",
                desktop_exec_path(&agy)
            ),
        )
        .unwrap();
        fs::write(
            dir.path().join("deepseek-harness.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=DeepSeek Harness\nExec=\"{}\"\n",
                desktop_exec_path(&dsh)
            ),
        )
        .unwrap();
        fs::write(
            dir.path().join("zcode.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=ZCode\nExec=\"{}\"\n",
                desktop_exec_path(&zcode)
            ),
        )
        .unwrap();

        let index = LinuxDesktopIndex {
            executable_directories: vec![],
            data_directories: vec![dir.path().to_path_buf()],
            ..Default::default()
        };
        assert_eq!(
            index
                .find("opencode", dir.path(), &[], None)
                .unwrap()
                .launcher,
            opencode
        );
        assert_eq!(
            index.find("agy", dir.path(), &[], None).unwrap().launcher,
            agy
        );
        assert_eq!(
            index.find("dsh", dir.path(), &[], None).unwrap().launcher,
            dsh
        );
        assert_eq!(
            index.find("zcode", dir.path(), &[], None).unwrap().launcher,
            zcode
        );
    }

    #[test]
    fn linux_agy_excludes_vscode_ide_installations() {
        let dir = tempfile::tempdir().unwrap();
        let ide_bin = dir.path().join("antigravity");
        write_executable(&ide_bin, b"");
        fs::create_dir_all(dir.path().join("resources/app")).unwrap();
        fs::write(dir.path().join("resources/app/product.json"), "{}").unwrap();
        assert!(LinuxTarget::resolve("agy", &ide_bin, None).is_none());
    }

    #[test]
    fn linux_index_isolates_workbuddy_editions_and_resolves_bare_exec() {
        use crate::workbuddy_config::WorkBuddyEdition;

        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        let apps_dir = dir.path().join("applications");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&apps_dir).unwrap();

        let wb_cn = bin_dir.join("workbuddy-app");
        let wb_global = bin_dir.join("workbuddy-ai-app");
        let claude = bin_dir.join("claude-desktop");
        for bin in [&wb_cn, &wb_global, &claude] {
            write_executable(bin, b"");
        }

        fs::write(
            apps_dir.join("workbuddy.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=WorkBuddy\nExec=\"{}\"\n",
                desktop_exec_path(&wb_cn)
            ),
        )
        .unwrap();
        fs::write(
            apps_dir.join("workbuddy-ai.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=WorkBuddy AI\nExec=\"{}\"\n",
                desktop_exec_path(&wb_global)
            ),
        )
        .unwrap();
        // Bare command without a path separator must resolve through executable_directories.
        fs::write(
            apps_dir.join("claude.desktop"),
            "[Desktop Entry]\nType=Application\nName=Claude\nExec=claude-desktop %U\n",
        )
        .unwrap();

        let index = LinuxDesktopIndex {
            executable_directories: vec![bin_dir],
            data_directories: vec![apps_dir],
            ..Default::default()
        };
        assert_eq!(
            index
                .find("workbuddy", dir.path(), &[], Some(WorkBuddyEdition::Cn))
                .unwrap()
                .launcher,
            wb_cn
        );
        assert_eq!(
            index
                .find("workbuddy", dir.path(), &[], Some(WorkBuddyEdition::Global))
                .unwrap()
                .launcher,
            wb_global
        );
        assert_eq!(
            index
                .find("claude-desktop", dir.path(), &[], None)
                .unwrap()
                .launcher,
            claude
        );
    }

    #[test]
    fn linux_appimages_are_discovered_and_pass_target_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let apps_dir = dir.path().join("Applications");
        fs::create_dir_all(&apps_dir).unwrap();

        let cases = [
            ("opencode", "OpenCode-1.0.0.AppImage"),
            ("dsh", "DeepSeek-Harness-0.2.2.AppImage"),
            ("zcode", "ZCode-4.0.0.AppImage"),
            ("claude-desktop", "Claude-Desktop-1.0.0.AppImage"),
        ];
        for (_, filename) in cases {
            write_executable(&apps_dir.join(filename), b"");
        }

        let index = LinuxDesktopIndex::default();
        for (app, filename) in cases {
            let expected = apps_dir.join(filename);
            let target = index
                .find(app, dir.path(), &[], None)
                .unwrap_or_else(|| panic!("expected AppImage target for {app}"));
            assert_eq!(target.launcher, expected);
            assert_eq!(target.executable, fs::canonicalize(&expected).unwrap());
            assert_eq!(
                LinuxTarget::resolve(app, &target.launcher, None),
                Some(target)
            );
        }
    }
}
