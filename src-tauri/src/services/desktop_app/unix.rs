#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::process::{ProcessTracker, GRACEFUL_STOP_TIMEOUT};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};
#[cfg(any(target_os = "linux", test))]
use std::{collections::HashMap, sync::OnceLock};

#[cfg(target_os = "macos")]
use crate::{codex_config::CODEX_DESKTOP_APP_BUNDLES, desktop_app::find_macos_bundle};

#[cfg(target_os = "macos")]
pub(super) type Target = PathBuf;
#[cfg(target_os = "linux")]
pub(super) type Target = LinuxTarget;

// A package launcher (or a symlink to it) is not necessarily the image shown
// in /proc. Cache the validated pair; never match a shell or an entire folder.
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

#[cfg(any(target_os = "macos", test))]
const MACOS_QUIT_SCRIPT: &str = "on run argv\ntell application (item 1 of argv) to quit\nend run";

#[cfg(target_os = "macos")]
pub(super) fn find_target(app: &str, home: &Path, _discovery: &Discovery) -> Option<Target> {
    match app {
        "codex" => CODEX_DESKTOP_APP_BUNDLES
            .iter()
            .find_map(|bundle| find_macos_bundle(home, bundle)),
        "claude-desktop" => crate::claude_desktop_config::macos_app_bundle_candidates()?
            .into_iter()
            .find(|path| is_current(path)),
        "opencode" => find_macos_bundle(home, "OpenCode.app"),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
pub(super) fn is_current(target: &Path) -> bool {
    crate::desktop_app::is_macos_bundle(target)
}

#[cfg(any(target_os = "macos", test))]
fn application_bundle(application: &Path) -> &Path {
    application
        .ancestors()
        .find(|path| path.extension().and_then(|value| value.to_str()) == Some("app"))
        .unwrap_or(application)
}

#[cfg(target_os = "linux")]
pub(super) fn is_current(target: &Target) -> bool {
    linux_gui_command(&target.launcher)
        .and_then(|app| LinuxTarget::resolve(app, &target.launcher))
        .as_ref()
        == Some(target)
}

#[cfg(target_os = "linux")]
pub(super) fn find_target(app: &str, home: &Path, discovery: &Discovery) -> Option<Target> {
    let packages: &[&str] = match app {
        "codex" => &[
            "/usr/lib/chatgpt/codex-launcher",
            "/usr/lib/chatgpt/ChatGPT",
            "/opt/ChatGPT/ChatGPT",
            "/opt/chatgpt/ChatGPT",
            "/opt/chatgpt/chatgpt",
            "/opt/Codex/Codex",
            "/opt/codex-desktop/codex-desktop",
            "/usr/lib/codex-desktop/codex-desktop",
        ],
        "claude-desktop" => CLAUDE_PACKAGES,
        "opencode" => &[],
        _ => return None,
    };
    let index = discovery.linux.get_or_init(|| LinuxDesktopIndex {
        executable_directories: linux_desktop_executable_directories(home),
        data_directories: linux_desktop_data_directories(home),
        ..Default::default()
    });
    index.find(app, home, packages)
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
    opencode_appimage: OnceLock<Option<LinuxTarget>>,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxDesktopIndex {
    fn find(&self, app: &str, home: &Path, packages: &[&str]) -> Option<LinuxTarget> {
        let names: &[&str] = match app {
            "codex" => &["chatgpt", "codex-desktop"],
            "claude-desktop" => &["claude-desktop"],
            "opencode" => OPENCODE_DESKTOP_NAMES,
            _ => return None,
        };
        let direct = self
            .executable_directories
            .iter()
            .flat_map(|directory| names.iter().map(move |name| directory.join(name)));
        if let Some(path) = direct
            .chain(packages.iter().map(PathBuf::from))
            .find_map(|path| LinuxTarget::resolve(app, &path))
        {
            return Some(path);
        }

        let entries = self.entries.get_or_init(|| self.scan_entries(home));
        match entries.get(app) {
            None if app == "opencode" => self
                .opencode_appimage
                .get_or_init(|| find_opencode_appimage(home))
                .clone(),
            target => target.cloned(),
        }
    }

    // Keep only the first usable command per GUI, in XDG root and filename order.
    fn scan_entries(&self, home: &Path) -> HashMap<&'static str, LinuxTarget> {
        let mut targets = HashMap::new();
        for directory in &self.data_directories {
            let Ok(entries) = std::fs::read_dir(directory.join("applications")) else {
                continue;
            };
            let mut paths = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
                })
                .collect::<Vec<_>>();
            paths.sort();
            for path in paths {
                if !path.is_file() {
                    continue;
                }
                let Ok(content) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Some((app, command)) = parse_linux_desktop_entry(&path, &content) else {
                    continue;
                };
                if targets.contains_key(app) {
                    continue;
                }
                if let Some(target) =
                    resolve_linux_desktop_command(app, home, &self.executable_directories, &command)
                {
                    targets.insert(app, target);
                }
            }
        }
        targets
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_desktop_entry(path: &Path, content: &str) -> Option<(&'static str, String)> {
    let stem = path
        .file_stem()?
        .to_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut codex = is_codex_desktop_identifier(&stem);
    let mut claude = stem.contains("claude");
    let mut opencode = stem.contains("opencode");
    let mut in_entry = false;
    let mut exec = None;
    for line in content.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line.eq_ignore_ascii_case("[Desktop Entry]");
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.eq_ignore_ascii_case("Exec") {
            exec.get_or_insert(value);
            continue;
        }
        match key.split('[').next()? {
            "Name" => {
                let name = value.to_ascii_lowercase();
                codex |= matches!(
                    name.as_str(),
                    "chatgpt" | "codex" | "codex desktop" | "openai codex"
                ) || name.starts_with("chatgpt ")
                    || name.starts_with("codex desktop ");
                if key == "Name" {
                    claude |= name == "claude";
                    opencode |= name == "opencode"
                        || name.starts_with("opencode beta")
                        || name.starts_with("opencode dev");
                }
            }
            "Icon" | "StartupWMClass" => {
                let icon = value.to_ascii_lowercase();
                codex |= is_codex_desktop_identifier(&icon);
                if matches!(key, "Icon" | "StartupWMClass") {
                    claude |= icon.contains("claude");
                    opencode |= icon.starts_with("ai.opencode.desktop")
                        || matches!(icon.as_str(), "@opencode-aidesktop" | "opencode");
                }
            }
            _ => {}
        }
    }
    if !(codex || claude || opencode) {
        return None;
    }

    // A desktop entry's identity alone is not proof: never use a CLI, browser,
    // shell or a different GUI just because the filename or icon matches.
    let mut tokens = tokenize_linux_desktop_exec(exec?).into_iter();
    let mut command = tokens.next()?;
    if Path::new(&command).file_name()? == "env" {
        command = tokens.find(|token| !token.contains('='))?;
    }
    let app = linux_gui_command(Path::new(&command))?;
    let matches = match app {
        "codex" => codex && !stem.contains("codex-cli") && !stem.contains("codex_cli"),
        "claude-desktop" => claude,
        "opencode" => opencode,
        _ => false,
    };
    matches.then_some((app, command))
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
fn linux_gui_command(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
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
    } else if OPENCODE_DESKTOP_NAMES.contains(&name) || is_opencode_desktop_appimage(path) {
        Some("opencode")
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
impl LinuxTarget {
    fn resolve(app: &str, launcher: &Path) -> Option<Self> {
        if !linux_executable(launcher) {
            return None;
        }
        let resolved = std::fs::canonicalize(launcher).ok()?;
        if linux_gui_command(&resolved)? != app {
            return None;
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
    // an explicit absolute `exec` target, never evaluate or launch the script.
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
fn is_codex_gui_image(path: &Path) -> bool {
    path.is_absolute()
        && matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("ChatGPT" | "Codex")
        )
        && !path.is_symlink()
        && linux_executable(path)
        && has_linux_gui_resources(path)
}

#[cfg(any(target_os = "linux", test))]
fn has_linux_gui_resources(resolved: &Path) -> bool {
    let Some(parent) = resolved.parent() else {
        return false;
    };
    let installation = parent.parent().filter(|_| {
        parent
            .file_name()
            .is_some_and(|name| name == "bin" || name == "resources")
    });
    std::iter::once(parent).chain(installation).any(|root| {
        [
            "resources/app.asar",
            "resources/app/package.json",
            "resources/owl-app.ini",
            "resources/owl-electron-app.json",
            "resources/linux-package-metadata.json",
            "app.asar",
        ]
        .iter()
        .any(|resource| root.join(resource).is_file())
    })
}

#[cfg(any(target_os = "linux", test))]
fn tokenize_linux_desktop_exec(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;

    for character in value.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        if character == '\\' {
            escaped = true;
            continue;
        }
        if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            } else {
                current.push(character);
            }
            continue;
        }
        if character == '"' || character == '\'' {
            quote = Some(character);
        } else if character.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(character);
        }
    }
    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(any(target_os = "linux", test))]
fn resolve_linux_desktop_command(
    app: &str,
    home: &Path,
    executable_directories: &[PathBuf],
    command: &str,
) -> Option<LinuxTarget> {
    let candidate = if let Some(relative) = command.strip_prefix("~/") {
        home.join(relative)
    } else {
        PathBuf::from(command)
    };
    if candidate.is_absolute() {
        return LinuxTarget::resolve(app, &candidate);
    }
    if command.contains('/') {
        return None;
    }
    executable_directories
        .iter()
        .map(|directory| directory.join(&candidate))
        .find_map(|path| LinuxTarget::resolve(app, &path))
}

#[cfg(any(target_os = "linux", test))]
fn find_opencode_appimage(home: &Path) -> Option<LinuxTarget> {
    [
        "Applications",
        ".local/Applications",
        "Downloads",
        "Desktop",
    ]
    .into_iter()
    .find_map(|dir| {
        std::fs::read_dir(home.join(dir))
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| is_opencode_desktop_appimage(path))
            .filter_map(|path| LinuxTarget::resolve("opencode", &path))
            .min_by(|a, b| a.launcher.cmp(&b.launcher))
    })
}

#[cfg(any(target_os = "linux", test))]
fn is_opencode_desktop_appimage(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let file_name = file_name.to_ascii_lowercase();
    file_name.ends_with(".appimage")
        && (file_name.starts_with("opencode-desktop") || file_name.starts_with("opencode_"))
        && !file_name.split(['-', '_', '.']).any(|part| part == "cli")
}

#[cfg(any(target_os = "macos", test))]
fn desktop_process_ids_from_ps(output: &str, application: &Path) -> Vec<i32> {
    let bundle = application_bundle(application);
    let is_bundle = bundle.extension().is_some_and(|ext| ext == "app");
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let split = line.find(char::is_whitespace)?;
            let process_id = line[..split].parse::<i32>().ok()?;
            if process_id <= 0 || process_id == std::process::id() as i32 {
                return None;
            }
            let executable = Path::new(line[split..].trim());
            if !is_bundle {
                return (executable == application).then_some(process_id);
            }
            let relative = executable.strip_prefix(bundle).ok()?;
            // Both bundled CLI layouts can outlive (or run without) the GUI.
            if relative.starts_with("Contents/Resources/codex-cli")
                || relative == Path::new("Contents/Resources/codex")
            {
                return None;
            }
            Some(process_id)
        })
        .collect()
}

#[cfg(target_os = "macos")]
pub(super) fn is_running(application: &Path, _app: &str) -> Result<bool, String> {
    Ok(!macos_processes_for_application(application)?.is_empty())
}

#[cfg(target_os = "linux")]
pub(super) fn is_running(target: &Target, _app: &str) -> Result<bool, String> {
    Ok(linux_matching_processes(&target.executable)?
        .next()
        .is_some())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
struct ProcessMatcher<'a> {
    application: &'a Path,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl ProcessTracker for ProcessMatcher<'_> {
    type Pid = i32;

    #[cfg(target_os = "macos")]
    fn matching_pids(&mut self) -> Result<Vec<i32>, String> {
        macos_processes_for_application(self.application)
    }

    #[cfg(target_os = "macos")]
    fn matches_pid(&mut self, pid: i32) -> bool {
        // Signal 0 checks existence only. Recheck bundle paths with ps before SIGKILL.
        unsafe {
            libc::kill(pid, 0) == 0
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    }

    #[cfg(target_os = "linux")]
    fn matching_pids(&mut self) -> Result<Vec<i32>, String> {
        Ok(linux_matching_processes(self.application)?.collect())
    }

    #[cfg(target_os = "linux")]
    fn matches_pid(&mut self, pid: i32) -> bool {
        linux_process_matches_application(
            pid,
            self.application,
            linux_process_probe(self.application),
        )
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn stop(target: &Target, _app: &str, label: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let application = target.as_path();
    #[cfg(target_os = "linux")]
    let application = target.executable.as_path();
    let mut matcher = ProcessMatcher { application };
    let mut remaining = matcher.matching_pids()?;
    if remaining.is_empty() {
        return Ok(());
    }

    let mut signal_error = None;
    #[cfg(target_os = "macos")]
    macos_request_quit(application)?;
    #[cfg(target_os = "linux")]
    for &pid in &remaining {
        if let Err(error) = signal_process(pid, libc::SIGTERM) {
            signal_error.get_or_insert(error);
        }
    }
    matcher.wait_for_exit(&mut remaining, GRACEFUL_STOP_TIMEOUT)?;
    if remaining.is_empty() {
        return Ok(());
    }
    if !is_current(target) {
        return Err(format!("{label} desktop executable is no longer available"));
    }
    for &pid in &remaining {
        if let Err(error) = signal_process(pid, libc::SIGKILL) {
            signal_error.get_or_insert(error);
        }
    }
    matcher.wait_for_exit(&mut remaining, std::time::Duration::from_secs(1))?;
    if remaining.is_empty() {
        Ok(())
    } else if let Some(error) = signal_error {
        Err(error)
    } else {
        Err(format!(
            "{label} did not exit completely; remaining process IDs: {}",
            remaining
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

#[cfg(target_os = "macos")]
pub(super) fn launch(application: &Path, label: &str) -> Result<(), String> {
    let output = Command::new("open")
        .arg(application_bundle(application))
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Failed to launch {label}: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr);
        Err(format!("Failed to launch {label}: {}", detail.trim()))
    }
}

#[cfg(target_os = "linux")]
pub(super) fn launch(target: &Target, label: &str) -> Result<(), String> {
    if !is_current(target) {
        return Err(format!("{label} desktop executable is no longer available"));
    }
    crate::host_open::spawn_desktop(&target.launcher)
        .map_err(|error| format!("Failed to launch {label}: {error}"))
}

#[cfg(target_os = "macos")]
fn macos_processes_for_application(application: &Path) -> Result<Vec<i32>, String> {
    let output = Command::new("ps")
        .args(["-axww", "-o", "pid=", "-o", "comm="])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Failed to read the process list: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Failed to read the process list: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(desktop_process_ids_from_ps(
        &String::from_utf8_lossy(&output.stdout),
        application,
    ))
}

#[cfg(target_os = "macos")]
fn macos_request_quit(application: &Path) -> Result<(), String> {
    let output = Command::new("osascript")
        .arg("-e")
        .arg(MACOS_QUIT_SCRIPT)
        .arg(application_bundle(application))
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Failed to request application quit: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    let detail = detail.trim();
    if matches!(output.status.code(), Some(-1743 | 1))
        && (detail.contains("Not authorized")
            || detail.contains("not authorized")
            || detail.contains("not allowed"))
    {
        Err("Automation permission was denied. Allow cc-switch to control the desktop app in macOS Privacy & Security > Automation, then retry.".to_string())
    } else {
        Err(format!("Failed to request application quit: {detail}"))
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn signal_process(process_id: i32, signal: i32) -> Result<(), String> {
    if unsafe { libc::kill(process_id, signal) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(format!("Failed to signal process {process_id}: {error}"))
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxProcessProbe<'a> {
    Executable,
    Nix(&'a Path),
    AppImage,
}

#[cfg(any(target_os = "linux", test))]
fn linux_process_probe(application: &Path) -> LinuxProcessProbe<'_> {
    if application
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("appimage"))
    {
        return LinuxProcessProbe::AppImage;
    }
    if let Some(root) = linux_opencode_nix_installation_root(application) {
        return LinuxProcessProbe::Nix(root);
    }
    LinuxProcessProbe::Executable
}

#[cfg(target_os = "linux")]
fn linux_matching_processes(application: &Path) -> Result<impl Iterator<Item = i32> + '_, String> {
    let current_process = std::process::id() as i32;
    let probe = linux_process_probe(application);
    let entries = std::fs::read_dir("/proc")
        .map_err(|error| format!("Failed to read the process list: {error}"))?;
    Ok(entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(move |pid| *pid > 0 && *pid != current_process)
        .filter(move |pid| linux_process_matches_application(*pid, application, probe)))
}

#[cfg(target_os = "linux")]
fn linux_process_matches_application(
    process_id: i32,
    application: &Path,
    probe: LinuxProcessProbe<'_>,
) -> bool {
    use std::os::unix::ffi::OsStrExt;

    let process_directory = PathBuf::from(format!("/proc/{process_id}"));
    // /proc/<pid>/exe already points to the resolved binary. Only wrappers
    // need a second probe; never read arbitrary environments for ordinary apps.
    if std::fs::read_link(process_directory.join("exe")).is_ok_and(|path| path == application) {
        return true;
    }
    match probe {
        LinuxProcessProbe::Executable => false,
        LinuxProcessProbe::Nix(root) => {
            let Ok(command_line) = std::fs::read(process_directory.join("cmdline")) else {
                return false;
            };
            let arguments = command_line
                .split(|byte| *byte == 0)
                .filter(|argument| !argument.is_empty())
                .map(std::ffi::OsStr::from_bytes)
                .collect::<Vec<_>>();
            linux_nix_command_matches(&arguments, root, |path| std::fs::canonicalize(path).ok())
        }
        LinuxProcessProbe::AppImage => {
            std::fs::read(process_directory.join("environ")).is_ok_and(|environment| {
                environment
                    .split(|byte| *byte == 0)
                    .filter_map(|entry| entry.strip_prefix(b"APPIMAGE="))
                    .any(|path| {
                        let path = Path::new(std::ffi::OsStr::from_bytes(path));
                        path.is_absolute() && linux_process_path_matches(path, application)
                    })
            })
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_nix_command_matches(
    arguments: &[&std::ffi::OsStr],
    root: &Path,
    canonicalize: impl Fn(&Path) -> Option<PathBuf>,
) -> bool {
    let Some(executable) = arguments.first().and_then(|arg| Path::new(arg).file_stem()) else {
        return false;
    };
    if !matches!(executable.to_str(), Some("electron" | "node" | "nodejs")) {
        return false;
    }
    // The first non-option argument is the Electron/Node entry point.
    // Never match an arbitrary argument elsewhere in the command line.
    for argument in arguments.iter().skip(1) {
        let Some(argument) = argument.to_str() else {
            return false;
        };
        if argument.starts_with('-') {
            continue;
        }
        if argument.contains('=') && !argument.contains('/') {
            continue;
        }
        let path = Path::new(argument);
        return canonicalize(path)
            .unwrap_or_else(|| path.to_path_buf())
            .starts_with(root);
    }
    false
}

#[cfg(target_os = "linux")]
fn linux_process_path_matches(candidate: &Path, application: &Path) -> bool {
    candidate == application
        || std::fs::canonicalize(candidate)
            .ok()
            .is_some_and(|candidate| candidate == application)
}

#[cfg(any(target_os = "linux", test))]
fn linux_opencode_nix_installation_root(application: &Path) -> Option<&Path> {
    application.ancestors().find(|ancestor| {
        ancestor.parent() == Some(Path::new("/nix/store"))
            && ancestor
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().contains("opencode"))
    })
}

#[cfg(target_os = "linux")]
fn linux_desktop_executable_directories(home: &Path) -> Vec<PathBuf> {
    let mut directories = vec![home.join(".nix-profile/bin")];
    directories.extend(
        [
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/opt/OpenCode",
            "/opt/opencode-desktop",
            "/opt/Claude",
            "/opt/claude-desktop",
            "/run/current-system/sw/bin",
            "/nix/var/nix/profiles/default/bin",
        ]
        .into_iter()
        .map(PathBuf::from),
    );
    directories
}

#[cfg(target_os = "linux")]
fn linux_desktop_data_directories(home: &Path) -> Vec<PathBuf> {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"));
    let mut directories = vec![data_home];
    if let Some(paths) = std::env::var_os("XDG_DATA_DIRS") {
        directories.extend(std::env::split_paths(&paths).filter(|path| path.is_absolute()));
    } else {
        directories.extend([
            PathBuf::from("/usr/local/share"),
            PathBuf::from("/usr/share"),
        ]);
    }
    let mut seen = std::collections::HashSet::new();
    directories.retain(|path| seen.insert(path.clone()));
    directories
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn launcher(target: Option<LinuxTarget>) -> Option<PathBuf> {
        target.map(|target| target.launcher)
    }

    #[test]
    fn explicit_paths_skip_both_fallback_scans() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let bin = home.join("bin");
        let index = LinuxDesktopIndex {
            executable_directories: vec![bin.clone()],
            data_directories: vec![home.join("share")],
            ..Default::default()
        };
        let package = home.join("usr/lib/chatgpt/ChatGPT");
        write(&package, "");
        write(&home.join("usr/lib/chatgpt/resources/app.asar"), "");
        write(&home.join("other/resources/owl-app.ini"), "");
        write(&home.join("other/chatgpt"), "");
        write(
            &home.join("share/applications/chatgpt.desktop"),
            "[Desktop Entry]\nExec=~/other/chatgpt\n",
        );
        assert_eq!(
            launcher(index.find("codex", home, &[package.to_str().unwrap()])),
            Some(package)
        );
        for (app, name) in [
            ("claude-desktop", "claude-desktop"),
            ("opencode", "ai.opencode.desktop"),
        ] {
            let target = bin.join(name);
            write(&target, "");
            assert_eq!(launcher(index.find(app, home, &[])), Some(target));
        }
        assert!(index.entries.get().is_none());
        assert!(index.opencode_appimage.get().is_none());
    }

    #[test]
    fn one_desktop_scan_serves_all_apps_including_windows_hosted_paths() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home with spaces");
        let data = home.join("share");
        let applications = data.join("applications");
        let chatgpt = home.join("bin/chatgpt");
        let claude = home.join("custom/claude-desktop");
        let opencode = home.join("custom/opencode-desktop-linux-amd64.AppImage");
        for target in [&chatgpt, &claude, &opencode] {
            write(target, "");
        }
        write(
            &applications.join("com.openai.chatgpt.desktop"),
            &format!(
                "[Desktop Entry]\nName=ChatGPT\nExec=env CHATGPT_CHANNEL=stable \"{}\" %U\n",
                chatgpt.to_string_lossy().replace('\\', "/")
            ),
        );
        write(&home.join("resources/owl-electron-app.json"), "");
        let claude_entry = applications.join("custom.desktop");
        let opencode_entry = applications.join("opencode.desktop");
        write(
            &claude_entry,
            "[Desktop Entry]\nExec=~/custom/claude-desktop\nName=Claude\n",
        );
        write(
            &opencode_entry,
            "[Desktop Entry]\nExec=~/custom/opencode-desktop-linux-amd64.AppImage\n",
        );
        let new_index = || LinuxDesktopIndex {
            data_directories: vec![data.clone()],
            ..Default::default()
        };
        let index = new_index();
        assert_eq!(launcher(index.find("codex", &home, &[])), Some(chatgpt));
        // Editing the files must not affect other lookups until the next discovery.
        write(&claude_entry, "");
        write(&opencode_entry, "");
        assert_eq!(
            launcher(index.find("claude-desktop", &home, &[])),
            Some(claude)
        );
        assert_eq!(launcher(index.find("opencode", &home, &[])), Some(opencode));
        assert!(index.opencode_appimage.get().is_none());
        assert_eq!(new_index().find("claude-desktop", &home, &[]), None);
    }

    #[test]
    fn codex_requires_a_desktop_binary_or_gui_resources_even_with_an_xdg_entry() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let bin = home.join("bin");
        let chatgpt = bin.join("chatgpt");
        let desktop = bin.join("codex-desktop");
        write(&chatgpt, "#!/usr/bin/env python3\n");
        write(&bin.join("codex"), "");
        write(
            &home.join("share/applications/chatgpt.desktop"),
            "[Desktop Entry]\nExec=chatgpt %U\n",
        );
        let index = LinuxDesktopIndex {
            executable_directories: vec![bin.clone()],
            data_directories: vec![home.join("share")],
            ..Default::default()
        };
        assert_eq!(index.find("codex", home, &[]), None);
        write(&desktop, "");
        assert_eq!(launcher(index.find("codex", home, &[])), Some(desktop));
        write(&home.join("resources/owl-app.ini"), "");
        assert_eq!(launcher(index.find("codex", home, &[])), Some(chatgpt));
        assert!(LinuxTarget::resolve("codex", &bin.join("codex")).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn package_launcher_keeps_its_arguments_but_only_tracks_the_sibling_gui() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        let lib = root.path().join("lib/chatgpt");
        let launcher = lib.join("codex-launcher");
        let image = lib.join("ChatGPT");
        write(&launcher, "#!/bin/sh\nexec ./ChatGPT \"$@\"");
        write(&lib.join("resources/app.asar"), "");
        write(&lib.join("resources/codex"), "");
        std::fs::create_dir_all(&bin).unwrap();
        let alias = bin.join("chatgpt");
        symlink(&launcher, &alias).unwrap();
        assert!(LinuxTarget::resolve("codex", &alias).is_none());
        write(&image, "");
        let target = LinuxTarget::resolve("codex", &alias).unwrap();
        assert_eq!(target.launcher, alias);
        assert_eq!(target.executable, image);
        assert!(is_current(&target));
        std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_current(&target));
        std::fs::remove_file(&image).unwrap();
        symlink(lib.join("resources/codex"), &image).unwrap();
        assert!(!is_current(&target));
    }

    #[test]
    fn wrapper_only_accepts_an_explicit_gui_image_not_an_argument() {
        let root = tempfile::tempdir().unwrap();
        let wrapper = root.path().join("bin/chatgpt");
        let image = root.path().join("lib with spaces/ChatGPT");
        write(&image, "");
        write(&image.with_file_name("resources/owl-app.ini"), "");
        let path = image.to_string_lossy().replace('\\', "/");
        write(&wrapper, &format!("#!/bin/sh\nexec /bin/sh \"{path}\""));
        assert!(LinuxTarget::resolve("codex", &wrapper).is_none());
        write(
            &wrapper,
            &format!("#!/bin/sh\nexec \"{path}\" --flag \"$@\""),
        );
        let target = LinuxTarget::resolve("codex", &wrapper).unwrap();
        assert_eq!(target.launcher, wrapper);
        assert_eq!(target.executable, image);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gui_aliases_cannot_redirect_process_matching_to_a_browser_or_cli() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let index = LinuxDesktopIndex {
            executable_directories: vec![home.to_path_buf()],
            ..Default::default()
        };
        for (app, name, other) in [
            ("opencode", "opencode-desktop", "firefox"),
            ("codex", "codex-desktop", "codex"),
        ] {
            let gui = home.join("package").join(name);
            write(&gui, "");
            std::os::unix::fs::symlink(gui, home.join(name)).unwrap();
            let cached = index.find(app, home, &[]).unwrap();
            assert!(is_current(&cached));

            write(&home.join(other), "");
            std::fs::remove_file(&cached.launcher).unwrap();
            std::os::unix::fs::symlink(home.join(other), &cached.launcher).unwrap();
            assert!(cached.launcher.is_file());
            assert!(!is_current(&cached));
            assert_eq!(index.find(app, home, &[]), None);
        }
    }

    #[test]
    fn xdg_root_then_filename_order_skips_missing_targets() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let index = LinuxDesktopIndex {
            data_directories: vec![home.join("user"), home.join("system")],
            ..Default::default()
        };
        for (entry, dir) in [
            ("system/applications/a.desktop", "system"),
            ("user/applications/z.desktop", "last"),
            ("user/applications/b.desktop", "first"),
            ("user/applications/a.desktop", "missing"),
        ] {
            if dir != "missing" {
                write(&home.join(dir).join("chatgpt"), "");
                write(&home.join(dir).join("resources/app.asar"), "");
            }
            write(
                &home.join(entry),
                &format!("[Desktop Entry]\nName[en]=ChatGPT\nExec=~/{dir}/chatgpt\n"),
            );
        }
        assert_eq!(
            launcher(index.find("codex", home, &[])),
            Some(home.join("first/chatgpt"))
        );
    }

    #[test]
    fn only_opencode_falls_back_to_appimages_and_only_once() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let index = LinuxDesktopIndex::default();
        for name in [
            "OpenCode.AppImage",
            "opencode_cli.AppImage",
            "claude-desktop.AppImage",
            "chatgpt.AppImage",
        ] {
            write(&home.join("Applications").join(name), "");
        }
        let target = home.join("Downloads/opencode-desktop-b.AppImage");
        write(&target, "");
        write(&home.join("Downloads/opencode-desktop-c.AppImage"), "");
        for app in ["codex", "claude-desktop"] {
            assert_eq!(index.find(app, home, &[]), None);
        }
        assert!(index.opencode_appimage.get().is_none());
        assert_eq!(
            launcher(index.find("opencode", home, &[])),
            Some(target.clone())
        );
        write(&home.join("Applications/opencode-desktop-a.AppImage"), "");
        assert_eq!(launcher(index.find("opencode", home, &[])), Some(target));
    }

    #[test]
    fn desktop_identity_must_match_the_gui_command_not_its_arguments() {
        for (stem, command) in [
            ("chatgpt", "codex"),
            ("codex", "codex"),
            ("codex-cli", "codex-desktop"),
            ("codex-desktop", "xdg-open https://chatgpt.com"),
            ("chatgpt", "/tmp/home/.nvm/versions/node/bin/codex"),
            ("chatgpt", "env X=1 chromium --app=https://chatgpt.com"),
            ("claude", "claude"),
            ("claude", "/opt/Claude/firefox"),
            ("claude", "opencode-desktop"),
            ("opencode", "opencode"),
            ("opencode", "opencode-cli"),
            ("opencode", "firefox --app opencode-desktop"),
            ("opencode", "sh -c opencode-desktop"),
            ("opencode", "flatpak run ai.opencode.desktop"),
            ("opencode", "chatgpt"),
            ("unknown", "opencode-desktop"),
        ] {
            let path = format!("{stem}.desktop");
            let entry = format!("[Desktop Entry]\nExec={command}\n[Desktop Action New]\nName=OpenCode\nExec=opencode-desktop");
            assert_eq!(
                parse_linux_desktop_entry(Path::new(&path), &entry),
                None,
                "{path}: {command}"
            );
        }
        for (identity, command, app) in [
            ("Name=Claude", "/opt/Claude/claude", "claude-desktop"),
            ("Name=Codex Desktop", "/custom/codex-desktop", "codex"),
            (
                "Name=ChatGPT",
                "C:/tmp/cc switch/home/.local/bin/chatgpt",
                "codex",
            ),
            (
                "Icon=com.openai.chatgpt",
                "/usr/lib/chatgpt/ChatGPT",
                "codex",
            ),
            (
                "StartupWMClass=ai.opencode.desktop",
                "/opt/OpenCode/OpenCode Desktop",
                "opencode",
            ),
        ] {
            let entry = format!("[Desktop Action New]\nExec=firefox\n[Desktop Entry]\n{identity}\nExec=/usr/bin/env A=1 \"{command}\" %U");
            assert_eq!(
                parse_linux_desktop_entry(Path::new("generic.desktop"), &entry),
                Some((app, command.to_string()))
            );
        }
    }

    #[test]
    fn extra_process_reads_are_limited_to_opencode_nix_and_appimages() {
        for path in [
            "/usr/bin/chatgpt",
            "/usr/bin/opencode-desktop",
            "/nix/store/hash-other/bin/claude-desktop",
        ] {
            assert_eq!(
                linux_process_probe(Path::new(path)),
                LinuxProcessProbe::Executable
            );
        }
        assert_eq!(
            linux_process_probe(Path::new(
                "/nix/store/hash-opencode-desktop-1.0/bin/opencode-desktop"
            )),
            LinuxProcessProbe::Nix(Path::new("/nix/store/hash-opencode-desktop-1.0"))
        );
        assert_eq!(
            linux_process_probe(Path::new("/opt/opencode-desktop.AppImage")),
            LinuxProcessProbe::AppImage
        );
    }

    #[test]
    fn nix_matching_requires_an_interpreter_and_the_first_entry_point() {
        let root = Path::new("/nix/store/hash-opencode-desktop-1.0");
        let main = OsStr::new("/nix/store/hash-opencode-desktop-1.0/lib/app/main.js");
        let electron = OsStr::new("/nix/store/hash-electron/bin/electron");
        let node = OsStr::new("/nix/store/hash-node/bin/node");
        let other = OsStr::new("/tmp/unrelated.js");
        let matches = |args: &[&OsStr]| linux_nix_command_matches(args, root, |_| None);
        assert!(matches(&[electron, main]));
        assert!(matches(&[node, main]));
        assert!(!matches(&[electron, other]));
        assert!(!matches(&[main, other]));
        assert!(!matches(&[OsStr::new("/bin/sh"), other, main]));
        assert!(!matches(&[node, other, main]));
    }

    #[test]
    fn applescript_uses_positional_arguments() {
        assert!(MACOS_QUIT_SCRIPT.contains("item 1 of argv"));
        assert!(!MACOS_QUIT_SCRIPT.contains("tell application \""));
    }

    #[test]
    fn bundled_codex_clis_are_never_counted_or_signalled_as_gui_processes() {
        for name in ["ChatGPT", "Codex"] {
            let bundle = format!("/Applications/{name}.app");
            let cli_only = format!(
                "20 {bundle}/Contents/Resources/codex-cli/bin/codex\n\
                 21 {bundle}/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex\n\
                 22 {bundle}/Contents/Resources/codex\n"
            );
            let root = Path::new(&bundle);
            assert!(desktop_process_ids_from_ps(&cli_only, root).is_empty());
            let running = format!(
                "{cli_only}23 {bundle}/Contents/MacOS/{name}\n\
                 24 {bundle}/Contents/Frameworks/Helper.app/Contents/MacOS/Helper\n"
            );
            assert_eq!(desktop_process_ids_from_ps(&running, root), vec![23, 24]);
        }
    }

    #[test]
    fn process_parser_does_not_match_arbitrary_arguments_or_bundle_prefixes() {
        let bundle = Path::new("/Applications/ChatGPT.app");
        assert_eq!(
            application_bundle(&bundle.join("Contents/MacOS/ChatGPT")),
            bundle
        );
        let ids = desktop_process_ids_from_ps(
            "12 /Applications/ChatGPT.app/Contents/MacOS/ChatGPT\n13 /Applications/Other.app/Contents/MacOS/Other /Applications/ChatGPT.app\n14 /Applications/ChatGPT.app.old/Contents/MacOS/ChatGPT\n",
            bundle,
        );
        assert_eq!(ids, vec![12]);
    }
}
