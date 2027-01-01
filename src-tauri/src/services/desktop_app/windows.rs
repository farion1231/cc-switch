use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use super::process::{
    args_run_node_script, args_start_helper, graceful_stop_timeout, ProcessTracker,
    GRACEFUL_STOP_TIMEOUT,
};
use crate::app_config::AppType;
use crate::desktop_app::{
    find_windows_scoop_app, find_windows_scoop_app_in, is_claude_desktop_exe, is_display_name_of,
    read_windows_uninstall_entries, windows_exe_candidates_from_uninstall, windows_package_roots,
    windows_scoop_apps_dirs,
};
use crate::sync_utils::MutexExt;

const CODEX_BETA_PACKAGE: &str = "OpenAI.CodexBeta";
const CODEX_PACKAGES: &[&str] = &["OpenAI.Codex", CODEX_BETA_PACKAGE];
const CLAUDE_PACKAGES: &[&str] = &["Claude", "Anthropic.Claude"];

// Appx activation needs the AUMID, while process control always needs an exact image path.
#[derive(Clone, Debug)]
pub(super) struct Target {
    pub(super) executable: PathBuf,
    pub(super) app_id: Option<String>,
    pub(super) install_root: Option<PathBuf>,
    pub(super) extra_process_names: &'static [&'static str],
    // Keep observed helpers tied to this installation across status and restart scans.
    helper_profiles: Arc<Mutex<HelperProfiles>>,
}

impl Target {
    pub(super) fn application(path: PathBuf) -> Self {
        Self {
            executable: path,
            app_id: None,
            install_root: None,
            extra_process_names: &[],
            helper_profiles: Arc::default(),
        }
    }

    pub(super) fn with_install_root(
        executable: PathBuf,
        install_root: PathBuf,
        extra_process_names: &'static [&'static str],
    ) -> Self {
        Self {
            executable,
            app_id: None,
            install_root: Some(install_root),
            extra_process_names,
            helper_profiles: Arc::default(),
        }
    }
}

#[derive(Default)]
pub(super) struct Discovery {
    packages: OnceLock<Vec<AppxPackage>>,
}

struct AppxPackage {
    name: &'static str,
    family_name: String,
    version: [u16; 4],
    install_location: PathBuf,
}

impl Discovery {
    fn appx_target(&self, names: &[&str]) -> Option<Target> {
        let packages = self.packages.get_or_init(|| {
            let roots =
                windows_package_roots(|full_name| desktop_package_name(full_name).is_some());
            sorted_packages(roots)
        });
        packages
            .iter()
            .filter(|package| names.contains(&package.name))
            .find_map(AppxPackage::target)
    }
}

pub(super) fn find_target(app: &AppType, home: &Path, discovery: &Discovery) -> Option<Target> {
    match app {
        AppType::Codex => discovery
            .appx_target(CODEX_PACKAGES)
            .or_else(|| find_codex_executable(home).map(Target::application)),
        AppType::ClaudeDesktop => find_claude_executable(home)
            .map(claude_target)
            .or_else(|| discovery.appx_target(CLAUDE_PACKAGES)),
        AppType::Agy => crate::agy_config::desktop_launch_target()
            .filter(|path| is_application_file(path))
            .map(Target::application),
        AppType::GrokBuild => crate::grok_desktop::desktop_launch_target()
            .filter(|path| is_application_file(path))
            .map(Target::application),
        _ => None,
    }
}

fn claude_target(executable: PathBuf) -> Target {
    if let Some(root) = squirrel_claude_install_root(&executable) {
        return Target::with_install_root(executable, root, &["Claude.exe"]);
    }
    Target::application(executable)
}

fn squirrel_claude_install_root(executable: &Path) -> Option<PathBuf> {
    let parent = executable.parent()?;
    if parent
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("AnthropicClaude"))
        || parent.join("Update.exe").is_file()
    {
        return Some(parent.to_path_buf());
    }
    if parent
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().starts_with("app-"))
    {
        if let Some(grandparent) = parent.parent() {
            if grandparent.join("Update.exe").is_file() || grandparent.join("claude.exe").is_file()
            {
                return Some(grandparent.to_path_buf());
            }
        }
    }
    None
}

pub(super) fn is_current(target: &Target, app: &AppType) -> bool {
    let path = &target.executable;
    if !is_application_file(path) {
        return false;
    }
    if target.app_id.is_some() {
        return true;
    }
    match app {
        AppType::Codex => is_codex_desktop_executable(path),
        AppType::ClaudeDesktop => has_image_name(path, "Claude.exe"),
        AppType::Agy => !path.parent().is_some_and(crate::desktop_app::is_vscode_ide),
        AppType::GrokBuild => true,
        _ => false,
    }
}

fn is_application_file(path: &Path) -> bool {
    path.is_absolute()
        && path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
}

fn has_image_name(path: &Path, name: &str) -> bool {
    path.file_name()
        .is_some_and(|file| file.eq_ignore_ascii_case(OsStr::new(name)))
}

pub(super) fn is_running(target: &Target, app: &AppType) -> Result<bool, String> {
    let mut matcher = ProcessMatcher::new(target, app).ok_or("Invalid desktop executable")?;
    // Background status errors hide the restart action. Keep confirmation enabled
    // for an uncertain profile and report the reason on an explicit restart.
    Ok(matcher.scan()?.is_running())
}

pub(super) fn stop(target: &Target, app: &AppType, label: &str) -> Result<(), String> {
    let mut matcher =
        ProcessMatcher::new(target, app).ok_or_else(|| format!("Invalid {label} executable"))?;
    ensure_current(target, app, label)?;
    let mut remaining = matcher.matching_pids()?;
    if remaining.is_empty() {
        return Ok(());
    }

    request_windows_close(&remaining, &mut matcher);
    matcher.wait_for_exit(&mut remaining, graceful_stop_timeout(app))?;
    if remaining.is_empty() {
        return Ok(());
    }
    matcher.ensure_can_terminate(app, &remaining, label)?;

    // Recheck the installation and each image through the handle used for termination.
    ensure_current(target, app, label)?;
    for &process_id in &remaining {
        matcher.terminate_matching_process(process_id);
    }
    matcher.wait_for_exit(&mut remaining, GRACEFUL_STOP_TIMEOUT)?;
    if remaining.is_empty() {
        return Ok(());
    }

    let process_ids = remaining
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "{label} did not exit completely; remaining process IDs: {process_ids}"
    ))
}

fn ensure_current(target: &Target, app: &AppType, label: &str) -> Result<(), String> {
    if is_current(target, app) {
        Ok(())
    } else {
        Err(format!("{label} desktop executable is no longer available"))
    }
}

pub(super) fn launch(target: &Target, label: &str) -> Result<(), String> {
    if !is_application_file(&target.executable) {
        return Err(format!("{label} desktop executable is no longer available"));
    }
    let mut command = match &target.app_id {
        None => Command::new(&target.executable),
        Some(app_id) => {
            let mut command = Command::new(explorer_executable());
            command.arg(format!("shell:AppsFolder\\{app_id}"));
            command
        }
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_console(&mut command);
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Failed to launch {label}: {error}"))
}

fn find_codex_executable(home: &Path) -> Option<PathBuf> {
    find_codex_executable_in_roots(
        &local_app_data(home),
        &program_files_roots(),
        &windows_scoop_apps_dirs(),
    )
}

fn find_codex_executable_in_roots(
    local_app_data: &Path,
    program_files_roots: &[PathBuf],
    scoop_apps_dirs: &[PathBuf],
) -> Option<PathBuf> {
    [
        "OpenAI/Codex/Codex.exe",
        "Programs/OpenAI/Codex/Codex.exe",
        "Programs/Codex/Codex.exe",
    ]
    .into_iter()
    .map(|relative| local_app_data.join(relative))
    .chain(program_files_roots.iter().flat_map(|root| {
        [
            root.join("OpenAI/Codex/Codex.exe"),
            root.join("Codex/Codex.exe"),
        ]
    }))
    .find(|path| is_application_file(path) && has_codex_resources(path))
    .or_else(|| {
        find_windows_scoop_app_in(scoop_apps_dirs, &["ChatGPT.exe", "Codex.exe"], |path| {
            is_application_file(path) && is_codex_desktop_executable(path)
        })
        .map(|(exe, _)| exe)
    })
}

// A standalone codex.exe can be the CLI even in an otherwise plausible directory.
fn has_codex_resources(executable: &Path) -> bool {
    let resources = executable.with_file_name("resources");
    ["app.asar", "owl-app.ini", "owl-electron-app.json"]
        .iter()
        .any(|name| resources.join(name).is_file())
}

fn has_codex_owl_resources(executable: &Path) -> bool {
    let resources = executable.with_file_name("resources");
    ["owl-app.ini", "owl-electron-app.json"]
        .iter()
        .any(|name| resources.join(name).is_file())
}

fn is_codex_desktop_executable(executable: &Path) -> bool {
    if has_image_name(executable, "ChatGPT.exe") {
        return has_codex_owl_resources(executable);
    }
    has_image_name(executable, "Codex.exe") && has_codex_resources(executable)
}

fn find_claude_executable(home: &Path) -> Option<PathBuf> {
    for entry in read_windows_uninstall_entries(|name| is_display_name_of(name, "Claude")) {
        for candidate in windows_exe_candidates_from_uninstall(&entry, &["Claude.exe"]) {
            if is_application_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    let local = local_app_data(home);
    [
        local.join("AnthropicClaude/claude.exe"),
        local.join("Programs/Claude/Claude.exe"),
        local.join("Claude/Claude.exe"),
    ]
    .into_iter()
    .chain(
        program_files_roots()
            .into_iter()
            .map(|root| root.join("Claude/Claude.exe")),
    )
    .find(|path| is_application_file(path))
    .or_else(|| {
        find_windows_scoop_app(&["Claude.exe"], |path| {
            is_application_file(path) && is_claude_desktop_exe(path)
        })
        .map(|(exe, _)| exe)
    })
}

fn local_app_data(home: &Path) -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Local"))
}

fn program_files_roots() -> Vec<PathBuf> {
    ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn desktop_package_name(identity: &str) -> Option<&'static str> {
    let (name, suffix) = identity.split_once('_')?;
    if suffix.is_empty() {
        return None;
    }
    CODEX_PACKAGES
        .iter()
        .chain(CLAUDE_PACKAGES)
        .copied()
        .find(|expected| name.eq_ignore_ascii_case(expected))
}

fn sorted_packages(roots: Vec<(String, PathBuf)>) -> Vec<AppxPackage> {
    let mut packages = roots
        .into_iter()
        .filter_map(|(full_name, root)| AppxPackage::parse(&full_name, root))
        .collect::<Vec<_>>();
    // A newer beta must not outrank a working stable installation.
    packages.sort_by_key(|package| {
        (
            package.name == CODEX_BETA_PACKAGE,
            std::cmp::Reverse(package.version),
        )
    });
    packages
}

impl AppxPackage {
    fn parse(full_name: &str, install_location: PathBuf) -> Option<Self> {
        // Name_Version_Architecture_ResourceId_PublisherId; resource packs are not apps.
        let mut parts = full_name.split('_');
        let name = desktop_package_name(full_name)?;
        let identity = parts.next()?;
        let version = package_version(parts.next()?)?;
        if parts.next()?.is_empty() || !parts.next()?.is_empty() {
            return None;
        }
        let publisher = parts.next()?;
        if publisher.is_empty()
            || parts.next().is_some()
            || !publisher.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            return None;
        }
        Some(Self {
            name,
            family_name: format!("{identity}_{publisher}"),
            version,
            install_location,
        })
    }

    fn target(&self) -> Option<Target> {
        let manifest =
            std::fs::read_to_string(self.install_location.join("AppxManifest.xml")).ok()?;
        // A stale registry path must not turn another package's image into our target.
        let identity = xml_tags(&manifest, "Identity").next()?;
        if !xml_attr(identity, "Name")?.eq_ignore_ascii_case(self.name)
            || package_version(xml_attr(identity, "Version")?)? != self.version
        {
            return None;
        }
        // Bind activation and process matching to the same Application, not the first
        // Id in a multi-application manifest or any image below the package root.
        let mut applications = xml_tags(&manifest, "Application");
        applications.find_map(|tag| {
            let id = xml_attr(tag, "Id")?.trim();
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
            {
                return None;
            }
            let relative = Path::new(xml_attr(tag, "Executable")?.trim());
            if !is_desktop_entry(self.name, id, relative) {
                return None;
            }
            let executable = self.install_location.join(relative);
            is_application_file(&executable).then(|| Target {
                executable,
                app_id: Some(format!("{}!{id}", self.family_name)),
                install_root: None,
                extra_process_names: &[],
                helper_profiles: Arc::default(),
            })
        })
    }
}

// Appx versions have up to four numeric components. Short versions are zero-padded on both sides.
fn package_version(version: &str) -> Option<[u16; 4]> {
    let mut numbers = [0; 4];
    for (index, part) in version.split('.').enumerate() {
        *numbers.get_mut(index)? = part.parse().ok()?;
    }
    Some(numbers)
}

fn is_desktop_entry(package: &str, id: &str, relative: &Path) -> bool {
    let Some(parent) = relative.parent() else {
        return false;
    };
    let in_app = parent.as_os_str().eq_ignore_ascii_case(OsStr::new("app"));
    // Reject absolute paths, traversal and CLI subdirectories such as app/resources/bin.
    if !parent.as_os_str().is_empty() && !in_app {
        return false;
    }
    if CODEX_PACKAGES.contains(&package) {
        // OpenAI.Codex 26.1209 ships App as app/ChatGPT.exe. This is not a
        // general image alias: require both the Codex package and this exact entry.
        return has_image_name(relative, "Codex.exe")
            || (id == "App" && in_app && has_image_name(relative, "ChatGPT.exe"));
    }
    CLAUDE_PACKAGES.contains(&package) && has_image_name(relative, "Claude.exe")
}

fn xml_tags<'a>(mut manifest: &'a str, local_name: &'a str) -> impl Iterator<Item = &'a str> {
    std::iter::from_fn(move || loop {
        let (_, rest) = manifest.split_once('<')?;
        if let Some(comment) = rest.strip_prefix("!--") {
            manifest = comment.split_once("-->")?.1;
            continue;
        }
        if let Some(text) = rest.strip_prefix("![CDATA[") {
            manifest = text.split_once("]]>")?.1;
            continue;
        }
        let (tag, tail) = rest.split_once('>')?;
        manifest = tail;
        let name = tag.split_ascii_whitespace().next().unwrap_or_default();
        if !name.starts_with('/') && name.rsplit(':').next() == Some(local_name) {
            return Some(tag);
        }
    })
}

fn xml_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut attrs = &tag[tag.find(char::is_whitespace)?..];
    while attrs.starts_with(char::is_whitespace) {
        let (key, rest) = attrs.trim_start().split_once('=')?;
        let quoted = rest.trim_start();
        let quote = quoted.chars().next()?;
        if !matches!(quote, '\'' | '"') {
            return None;
        }
        let (value, tail) = quoted[1..].split_once(quote)?;
        if key.trim_end() == name {
            return Some(value);
        }
        attrs = tail;
    }
    None
}

struct OwnedHandle(windows_sys::Win32::Foundation::HANDLE);

impl OwnedHandle {
    fn open(access: u32, pid: u32) -> Option<Self> {
        use windows_sys::Win32::System::Threading::OpenProcess;
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then_some(Self(handle))
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// The arguments a process was started with, `None` when they cannot be read.
fn process_args(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<Vec<String>> {
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::UNICODE_STRING;

    let mut size = 0;
    unsafe {
        NtQueryInformationProcess(
            handle,
            ProcessCommandLineInformation,
            std::ptr::null_mut(),
            0,
            &mut size,
        )
    };
    if (size as usize) < std::mem::size_of::<UNICODE_STRING>() {
        return None;
    }
    // The result is a UNICODE_STRING followed by its text; u64 keeps it aligned.
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    let status = unsafe {
        NtQueryInformationProcess(
            handle,
            ProcessCommandLineInformation,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    };
    if status < 0 {
        return None;
    }
    let text = unsafe { &*buffer.as_ptr().cast::<UNICODE_STRING>() };
    if text.Buffer.is_null() || text.Length == 0 {
        return None;
    }
    let command_line =
        unsafe { std::slice::from_raw_parts(text.Buffer, usize::from(text.Length) / 2) };
    parse_command_line(command_line)
}

fn parse_command_line(command_line: &[u16]) -> Option<Vec<String>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

    let mut command_line = command_line.to_vec();
    command_line.push(0);

    let mut count = 0;
    let args = unsafe { CommandLineToArgvW(command_line.as_ptr(), &mut count) };
    if args.is_null() {
        return None;
    }
    let parsed = (0..count as usize)
        .map(|index| unsafe {
            let arg = *args.add(index);
            let len = (0..).take_while(|&offset| *arg.add(offset) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(arg, len))
        })
        .collect();
    unsafe { LocalFree(args.cast()) };
    Some(parsed)
}

struct ProcessMatcher {
    executables: Vec<Vec<u16>>,
    install_roots: Vec<Vec<u16>>,
    extra_process_names: &'static [&'static str],
    codex_data_dirs: Option<Vec<Vec<u16>>>,
    helper_profiles: Arc<Mutex<HelperProfiles>>,
    buffer: Vec<u16>,
}

fn push_unique_wide_path(list: &mut Vec<Vec<u16>>, path: &Path, trailing_sep: bool) {
    let mut push = |candidate: &Path| {
        let mut wide = wide_normalized(candidate);
        if trailing_sep && !wide.is_empty() && !wide.ends_with(&[b'\\' as u16]) {
            wide.push(b'\\' as u16);
        }
        if !wide.is_empty() && !list.iter().any(|existing| ordinal_eq(existing, &wide)) {
            list.push(wide);
        }
    };
    push(path);
    if let Ok(canonical) = std::fs::canonicalize(path) {
        push(&canonical);
    }
}

// Chromium helpers can spell out the default profile even when the main process
// has no switch. MSIX can redirect the same profile into the package's cache.
fn default_codex_data_dirs(target: &Target) -> Vec<Vec<u16>> {
    let mut roots = Vec::new();
    if let Some(roaming) = dirs::data_dir() {
        roots.push(roaming.join("Codex"));
    }
    if let Some((family, _)) = target.app_id.as_deref().and_then(|id| id.split_once('!')) {
        if let Some(local) = dirs::data_local_dir() {
            roots.push(
                local
                    .join("Packages")
                    .join(family)
                    .join("LocalCache/Roaming/Codex"),
            );
        }
    }
    let mut dirs = Vec::new();
    for root in roots {
        push_unique_wide_path(&mut dirs, &root, false);
        push_unique_wide_path(&mut dirs, &root.join("web/Codex"), false);
    }
    dirs
}

fn is_default_dir(path: &Path, defaults: &[Vec<u16>]) -> bool {
    use std::path::{Component, Prefix};

    let matches = |path: &Path| {
        let wide = wide_normalized(path);
        defaults.iter().any(|default| ordinal_eq(default, &wide))
    };
    // Resolve short paths and junctions without probing arbitrary UNC paths or
    // resolving relative arguments against CC Switch's working directory.
    matches(path)
        || (path.is_absolute()
            && matches!(path.components().next(), Some(Component::Prefix(p))
                if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            && path.canonicalize().is_ok_and(|p| matches(&p)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Profile {
    Default,
    Other,
    Helper,
    Unreadable,
}

fn codex_profile(args: &[String], defaults: &[Vec<u16>]) -> Profile {
    let mut args = args.iter().skip(1);
    let mut helper = false;
    let mut explicit_profile = false;
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        let mut parts = arg.splitn(2, '=');
        let name = parts.next().unwrap_or_default();
        if name.eq_ignore_ascii_case("--type") {
            helper = true;
        } else if name.eq_ignore_ascii_case("--user-data-dir") {
            let Some(dir) = parts.next().or_else(|| args.next().map(String::as_str)) else {
                return Profile::Other;
            };
            let path = Path::new(dir.trim_end_matches(['/', '\\']));
            if !is_default_dir(path, defaults) {
                return Profile::Other;
            }
            explicit_profile = true;
        }
    }
    // An environment-only override on a main process is invisible in argv.
    if helper && !explicit_profile {
        Profile::Helper
    } else {
        Profile::Default
    }
}

fn creation_time(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetProcessTimes;

    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    let ok = unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) };
    (ok != 0).then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

// (PID, creation time) -> whether the helper belongs to the default profile.
type HelperProfiles = HashMap<(u32, u64), bool>;

#[derive(Default)]
struct ProcessScan {
    pids: Vec<u32>,
    error: Option<String>,
    parents: HashMap<u32, (u64, bool)>,
    helpers: Vec<(u64, u32, u32)>,
}

impl ProcessScan {
    fn is_running(&self) -> bool {
        !self.pids.is_empty() || self.error.is_some()
    }

    fn into_pids(self) -> Result<Vec<u32>, String> {
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.pids),
        }
    }

    fn record(&mut self, pid: u32, parent: u32, created: Option<u64>, profile: Profile) {
        match profile {
            Profile::Unreadable => {
                self.error = Some(format!(
                    "Cannot read the command line of Codex (PID {pid}) to verify its profile. \
                     Close Codex manually or run Codex and CC Switch at the same privilege level."
                ));
            }
            Profile::Helper => match created {
                Some(time) => self.helpers.push((time, pid, parent)),
                None => self.unknown_helper(pid),
            },
            Profile::Default | Profile::Other => {
                let managed = profile == Profile::Default;
                if managed {
                    self.pids.push(pid);
                }
                if let Some(time) = created {
                    self.parents.insert(pid, (time, managed));
                }
            }
        }
    }

    fn unknown_helper(&mut self, pid: u32) {
        self.error.get_or_insert_with(|| {
            format!(
                "Cannot verify which profile owns Codex helper PID {pid}. \
                 Check it in Task Manager and close it manually before retrying."
            )
        });
    }

    fn resolve_helpers(&mut self, known: &mut HelperProfiles) {
        // Toolhelp order is arbitrary. Resolve parents first, rejecting reused
        // parent PIDs and remembering only the helpers still in this snapshot.
        self.helpers.sort_unstable();
        let previous = std::mem::take(known);
        for (time, pid, parent) in std::mem::take(&mut self.helpers) {
            let managed = previous.get(&(pid, time)).copied().or_else(|| {
                let &(started, managed) = self.parents.get(&parent)?;
                (started < time).then_some(managed)
            });
            if let Some(managed) = managed {
                known.insert((pid, time), managed);
                self.parents.insert(pid, (time, managed));
                if managed {
                    self.pids.push(pid);
                }
            } else {
                self.unknown_helper(pid);
            }
        }
    }
}

impl ProcessMatcher {
    fn new(target: &Target, app: &AppType) -> Option<Self> {
        let is_expected_app = match (&target.app_id, app) {
            (Some(id), AppType::Codex) => {
                desktop_package_name(id).is_some_and(|name| CODEX_PACKAGES.contains(&name))
            }
            (Some(id), AppType::ClaudeDesktop) => {
                desktop_package_name(id).is_some_and(|name| CLAUDE_PACKAGES.contains(&name))
            }
            (Some(_), _) => false,
            (None, _) => true,
        };
        if !is_expected_app {
            return None;
        }
        let mut executables = Vec::new();
        push_unique_wide_path(&mut executables, &target.executable, false);
        if executables.is_empty() {
            return None;
        }
        let mut install_roots = Vec::new();
        if let Some(root) = target.install_root.as_deref() {
            push_unique_wide_path(&mut install_roots, root, true);
        }
        Some(Self {
            executables,
            install_roots,
            extra_process_names: target.extra_process_names,
            codex_data_dirs: matches!(app, AppType::Codex).then(|| default_codex_data_dirs(target)),
            helper_profiles: target.helper_profiles.clone(),
            buffer: vec![0; 512],
        })
    }

    fn profile(&mut self, handle: windows_sys::Win32::Foundation::HANDLE) -> Option<Profile> {
        use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
        use windows_sys::Win32::System::Threading::{
            QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        };

        loop {
            let mut len = self.buffer.len() as u32;
            let ok = unsafe {
                QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    self.buffer.as_mut_ptr(),
                    &mut len,
                )
            };
            if ok != 0 {
                let image = &self.buffer[..len as usize];
                return self
                    .image_slice_matches(image)
                    .then(|| self.args_profile(process_args(handle).as_deref()));
            }
            let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
            if err == ERROR_INSUFFICIENT_BUFFER && self.buffer.len() < 32_768 {
                self.buffer.resize(self.buffer.len() * 2, 0);
                continue;
            }
            return None;
        }
    }

    fn args_profile(&self, args: Option<&[String]>) -> Profile {
        match (args, &self.codex_data_dirs) {
            (Some(args), _) if args_run_node_script(args) => Profile::Other,
            (Some(args), Some(dirs)) => codex_profile(args, dirs),
            (None, Some(_)) => Profile::Unreadable,
            (_, None) => Profile::Default,
        }
    }

    fn matches_handle(&mut self, pid: u32, handle: windows_sys::Win32::Foundation::HANDLE) -> bool {
        match self.profile(handle) {
            Some(Profile::Default) => true,
            Some(Profile::Helper) => creation_time(handle).is_some_and(|time| {
                self.helper_profiles.lock_recover().get(&(pid, time)) == Some(&true)
            }),
            _ => false,
        }
    }

    fn image_slice_matches(&self, image: &[u16]) -> bool {
        if self
            .executables
            .iter()
            .any(|expected| ordinal_eq(image, expected))
        {
            return true;
        }
        for root in &self.install_roots {
            if image.len() > root.len() && ordinal_eq(&image[..root.len()], root) {
                let tail = String::from_utf16_lossy(&image[root.len()..]);
                if let Some(file_name) = Path::new(&tail).file_name().and_then(|n| n.to_str()) {
                    if self
                        .extra_process_names
                        .iter()
                        .any(|expected| file_name.eq_ignore_ascii_case(expected))
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn terminate_matching_process(&mut self, pid: u32) {
        use windows_sys::Win32::System::Threading::{
            TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        };

        let Some(handle) =
            OwnedHandle::open(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, pid)
        else {
            return;
        };
        // Re-verify the image on the very handle we are about to terminate to defeat PID reuse.
        if self.matches_handle(pid, handle.0) {
            unsafe { TerminateProcess(handle.0, 1) };
        }
    }

    fn scan_pid(&mut self, scan: &mut ProcessScan, pid: u32, parent: u32) {
        use windows_sys::Win32::Foundation::STILL_ACTIVE;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        let Some(handle) = OwnedHandle::open(PROCESS_QUERY_LIMITED_INFORMATION, pid) else {
            return;
        };
        let Some(profile) = self.profile(handle.0) else {
            return;
        };
        // A process that exited between the snapshot and the command-line
        // query no longer needs attention, even if its image is still readable.
        let mut code = 0;
        if profile == Profile::Unreadable
            && unsafe { GetExitCodeProcess(handle.0, &mut code) } != 0
            && code != STILL_ACTIVE as u32
        {
            return;
        }
        let created = self
            .codex_data_dirs
            .as_ref()
            .and_then(|_| creation_time(handle.0));
        scan.record(pid, parent, created, profile);
    }

    fn scan(&mut self) -> Result<ProcessScan, String> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };

        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(format!(
                "Failed to enumerate processes: {}",
                std::io::Error::last_os_error()
            ));
        }
        let _guard = OwnedHandle(snapshot);
        let current_pid = std::process::id();
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        let mut scan = ProcessScan::default();
        if unsafe { Process32FirstW(snapshot, &mut entry) } == 0 {
            return Ok(scan);
        }
        loop {
            let pid = entry.th32ProcessID;
            if pid != 0 && pid != current_pid {
                self.scan_pid(&mut scan, pid, entry.th32ParentProcessID);
            }
            if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
                break;
            }
        }
        if self.codex_data_dirs.is_some() {
            scan.resolve_helpers(&mut self.helper_profiles.lock_recover());
        }
        Ok(scan)
    }
}

impl ProcessTracker for ProcessMatcher {
    type Pid = u32;

    fn matching_pids(&mut self) -> Result<Vec<u32>, String> {
        self.scan()?.into_pids()
    }

    fn matches_pid(&mut self, pid: u32) -> bool {
        use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
        let Some(handle) = OwnedHandle::open(PROCESS_QUERY_LIMITED_INFORMATION, pid) else {
            return false;
        };
        self.matches_handle(pid, handle.0)
    }

    fn is_main_process(&mut self, pid: u32) -> bool {
        use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
        // Unreadable arguments count as the app itself, so it is not terminated by mistake.
        OwnedHandle::open(PROCESS_QUERY_LIMITED_INFORMATION, pid).is_some_and(|handle| {
            !process_args(handle.0)
                .is_some_and(|args| args_start_helper(args.iter().map(|arg| arg.as_bytes())))
        })
    }
}

fn wide_normalized(path: &Path) -> Vec<u16> {
    let simplified = dunce::simplified(path);
    simplified
        .as_os_str()
        .encode_wide()
        .map(|unit| {
            if unit == b'/' as u16 {
                b'\\' as u16
            } else {
                unit
            }
        })
        .collect()
}

fn ordinal_eq(left: &[u16], right: &[u16]) -> bool {
    use windows_sys::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
    if left.len() != right.len() {
        return false;
    }
    unsafe {
        CompareStringOrdinal(
            left.as_ptr(),
            left.len() as i32,
            right.as_ptr(),
            right.len() as i32,
            1,
        ) == CSTR_EQUAL
    }
}

fn request_windows_close(process_ids: &[u32], matcher: &mut ProcessMatcher) {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };

    struct CloseRequest<'a> {
        process_ids: &'a [u32],
        matcher: &'a mut ProcessMatcher,
    }

    fn owner(window: HWND) -> u32 {
        let mut process_id = 0;
        unsafe { GetWindowThreadProcessId(window, &mut process_id) };
        process_id
    }

    unsafe extern "system" fn close_window(window: HWND, parameter: LPARAM) -> i32 {
        let request = unsafe { &mut *(parameter as *mut CloseRequest<'_>) };
        let pid = owner(window);
        if request.process_ids.contains(&pid)
            && request.matcher.matches_pid(pid)
            && owner(window) == pid
        {
            unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
        }
        1
    }
    let mut request = CloseRequest {
        process_ids,
        matcher,
    };
    unsafe { EnumWindows(Some(close_window), &mut request as *mut _ as LPARAM) };
}

fn explorer_executable() -> PathBuf {
    let system_root = std::env::var_os("SystemRoot")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let executable = system_root.join("explorer.exe");
    if executable.is_file() {
        executable
    } else {
        PathBuf::from("explorer.exe")
    }
}

fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const CODEX_FULL_NAME: &str = "OpenAI.Codex_26.1209.2770.0_x64__2p2nqsd0c76g0";

    fn write_file(root: &Path, relative: &str, contents: &str) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn package(root: &Path, full_name: &str, image: &str) -> (String, PathBuf) {
        let directory = root.join(full_name);
        write_file(&directory, image, "");
        let mut parts = full_name.split('_');
        let name = parts.next().unwrap();
        let version = parts.next().unwrap();
        let manifest = format!(
            r#"<Package><Identity Name="{name}" Version="{version}" />
            <Applications><Application Id="App" Executable="{image}" /></Applications></Package>"#
        );
        write_file(&directory, "AppxManifest.xml", &manifest);
        (full_name.to_owned(), directory)
    }

    #[test]
    fn package_filter_requires_exact_desktop_names() {
        for name in [
            "OpenAI.Codex",
            "OpenAI.CodexBeta",
            "Claude",
            "Anthropic.Claude",
        ] {
            let full_name = format!("{}_1.2.3.4_x64__pub", name.to_ascii_lowercase());
            assert_eq!(desktop_package_name(&full_name), Some(name));
        }
        for name in [
            "OpenAI.ChatGPT",
            "OpenAI.CodexCLI",
            "OpenAI.CodexBeta2",
            "Other.Codex",
            "ClaudeCode",
        ] {
            assert_eq!(desktop_package_name(&format!("{name}_99.0_x64__pub")), None);
        }
        assert_eq!(desktop_package_name("OpenAI.Codex_"), None);
        assert!(AppxPackage::parse("OpenAI.Codex_1.0_neutral_en-us_pub", PathBuf::new()).is_none());
        assert!(AppxPackage::parse("OpenAI.Codex_bad_x64__pub", PathBuf::new()).is_none());
    }

    #[test]
    fn compares_package_versions_numerically_with_zero_padding_on_both_sides() {
        assert!(package_version("1.10.0") > package_version("1.9.9"));
        assert_eq!(package_version("1.0"), package_version("1.0.0"));
        assert!(package_version("1.0") < package_version("1.0.1"));
        assert!(package_version("1.0.1") > package_version("1.0"));
        assert_eq!(package_version("1.0.0.0.1"), None);
    }

    #[test]
    fn shared_package_index_prefers_newest_usable_stable_before_beta() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let beta = package(root, "OpenAI.CodexBeta_99.0_x64__pub", "app/Codex.exe");
        let older = package(root, "OpenAI.Codex_1.9_x64__pub", "Codex.exe");
        let newer = package(root, "OpenAI.Codex_1.10.0.0_x64__pub", "app/Codex.exe");
        let packages = sorted_packages(vec![beta, older, newer.clone()]);
        assert_eq!(packages[0].version, [1, 10, 0, 0]);
        let target = packages[0].target().unwrap();
        assert_eq!(target.executable, newer.1.join("app/Codex.exe"));
        assert_eq!(target.app_id.as_deref(), Some("OpenAI.Codex_pub!App"));
    }

    #[test]
    fn codex_package_allows_bundled_chatgpt_entry_only_for_app_id_inside_codex_package() {
        let root = tempfile::tempdir().unwrap();
        let (_, dir) = package(root.path(), CODEX_FULL_NAME, "app/ChatGPT.exe");
        let parsed = AppxPackage::parse(CODEX_FULL_NAME, dir).unwrap();
        let target = parsed.target().unwrap();
        assert_eq!(
            target.app_id.as_deref(),
            Some("OpenAI.Codex_2p2nqsd0c76g0!App")
        );
        assert!(!is_desktop_entry(
            "OpenAI.Codex",
            "Other",
            Path::new("app/ChatGPT.exe")
        ));
        assert!(!is_desktop_entry(
            "OpenAI.Codex",
            "App",
            Path::new("app/resources/bin/Codex.exe")
        ));
    }

    #[test]
    fn xml_parser_ignores_comments_and_respects_attribute_boundaries() {
        let tag = r#"Application DataId="wrong" Id='App' Executable="app/Codex.exe""#;
        assert_eq!(xml_attr(tag, "Id"), Some("App"));
        assert_eq!(xml_attr(tag, "Executable"), Some("app/Codex.exe"));

        let manifest = r#"
            <Package>
              <!-- <Identity Name="Fake" Version="99.0.0.0" /> -->
              <Identity Name="OpenAI.Codex" Version="1.0.0.0" />
            </Package>
        "#;
        let identity = xml_tags(manifest, "Identity").next().unwrap();
        assert_eq!(xml_attr(identity, "Name"), Some("OpenAI.Codex"));
    }

    #[test]
    fn rejects_a_standalone_codex_cli_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("local");
        let gui = write_file(&local, "Programs/OpenAI/Codex/Codex.exe", "");
        assert!(find_codex_executable_in_roots(&local, &[], &[]).is_none());

        write_file(&local, "Programs/OpenAI/Codex/resources/app.asar", "");
        assert_eq!(find_codex_executable_in_roots(&local, &[], &[]), Some(gui));
    }

    #[test]
    fn finds_scoop_codex_desktop_while_rejecting_scoop_codex_cli() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("local");
        let scoop_apps = tmp.path().join("scoop/apps");

        // Scoop 安装的独立 Codex CLI（无 resources）不应被误判为桌面端
        write_file(&scoop_apps, "codex/current/Codex.exe", "");
        assert_eq!(
            find_codex_executable_in_roots(&local, &[], std::slice::from_ref(&scoop_apps)),
            None
        );

        let scoop_gui = write_file(&scoop_apps, "codex-desktop/current/Codex.exe", "");
        write_file(&scoop_apps, "codex-desktop/current/resources/app.asar", "");
        assert_eq!(
            find_codex_executable_in_roots(&local, &[], std::slice::from_ref(&scoop_apps)),
            Some(scoop_gui)
        );

        // 新版 Scoop `chatgpt` 包（MSIX 解压）同时含 ChatGPT.exe 主程序与 Codex.exe 垫片
        let chatgpt_apps = tmp.path().join("scoop2/apps");
        let chatgpt_gui = write_file(&chatgpt_apps, "chatgpt/current/ChatGPT.exe", "");
        write_file(&chatgpt_apps, "chatgpt/current/Codex.exe", "");
        write_file(&chatgpt_apps, "chatgpt/current/resources/owl-app.ini", "");
        assert_eq!(
            find_codex_executable_in_roots(&local, &[], &[chatgpt_apps]),
            Some(chatgpt_gui.clone())
        );
        assert!(is_current(
            &Target::application(chatgpt_gui),
            &AppType::Codex
        ));
    }

    #[test]
    fn reads_the_command_line_of_a_live_process() {
        use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
        let handle =
            OwnedHandle::open(PROCESS_QUERY_LIMITED_INFORMATION, std::process::id()).unwrap();
        let expected: Vec<String> = std::env::args().collect();
        assert_eq!(process_args(handle.0), Some(expected));
    }

    fn command_profile(matcher: &ProcessMatcher, command: &str) -> Profile {
        let args = parse_command_line(&command.encode_utf16().collect::<Vec<_>>()).unwrap();
        matcher.args_profile(Some(&args))
    }

    fn matches_command_line(matcher: &ProcessMatcher, command: &str) -> bool {
        command_profile(matcher, command) == Profile::Default
    }

    #[test]
    fn unreadable_codex_requires_confirmation_and_blocks_restart_before_close() {
        let target = Target::application(PathBuf::from(r"C:\Programs\Codex.exe"));
        let matcher = ProcessMatcher::new(&target, &AppType::Codex).unwrap();
        let mut scan = ProcessScan::default();
        scan.record(42, 1, None, matcher.args_profile(None));
        assert!(scan.is_running());
        scan.record(43, 1, Some(1), Profile::Default);
        let error = scan.into_pids().unwrap_err();
        assert!(error.contains("command line"));
        assert!(error.contains("PID 42"));
        assert!(error.contains("privilege level"));
    }

    #[test]
    fn codex_helpers_keep_their_parents_profile_after_exit() {
        let target = Target::application(PathBuf::from(r"C:\Programs\Codex.exe"));
        let matcher = ProcessMatcher::new(&target, &AppType::Codex).unwrap();
        let utility = command_profile(&matcher, "Codex.exe --type=utility");
        let gpu = command_profile(&matcher, "Codex.exe --type=gpu-process");
        let mut scan = ProcessScan::default();
        scan.record(11, 10, Some(2), utility);
        scan.record(21, 20, Some(3), gpu);
        scan.record(12, 11, Some(4), gpu);
        scan.record(20, 1, Some(1), Profile::Other);
        scan.record(10, 1, Some(1), Profile::Default);
        scan.resolve_helpers(&mut matcher.helper_profiles.lock_recover());
        assert_eq!(scan.into_pids().unwrap(), [10, 11, 12]);

        let restart = ProcessMatcher::new(&target, &AppType::Codex).unwrap();
        let mut scan = ProcessScan::default();
        scan.record(21, 20, Some(3), gpu);
        scan.record(11, 10, Some(2), utility);
        scan.resolve_helpers(&mut restart.helper_profiles.lock_recover());
        assert_eq!(scan.into_pids().unwrap(), [11]);
    }

    #[test]
    fn unattributed_codex_helper_is_reported_even_if_pids_were_reused() {
        let mut known = HelperProfiles::from([((11, 2), true)]);
        let mut scan = ProcessScan::default();
        scan.record(11, 10, Some(5), Profile::Helper);
        scan.record(10, 1, Some(6), Profile::Default);
        scan.resolve_helpers(&mut known);
        assert!(known.is_empty());
        assert!(scan.into_pids().unwrap_err().contains("PID 11"));

        let mut scan = ProcessScan::default();
        scan.record(12, 10, Some(7), Profile::Helper);
        scan.resolve_helpers(&mut known);
        assert!(scan.is_running());
        assert!(scan.into_pids().unwrap_err().contains("Task Manager"));
    }

    #[test]
    fn existing_codex_directory_alias_must_resolve_to_the_default() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Codex");
        fs::create_dir_all(root.join("subdir")).unwrap();
        let mut defaults = Vec::new();
        push_unique_wide_path(&mut defaults, &root, false);
        assert!(is_default_dir(&root.join(r"subdir\.."), &defaults));
        assert!(!is_default_dir(&root.join("subdir"), &defaults));
    }

    #[test]
    fn codex_matcher_excludes_independent_profiles_including_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, dir) = package(tmp.path(), CODEX_FULL_NAME, "app/ChatGPT.exe");
        let target = AppxPackage::parse(CODEX_FULL_NAME, dir)
            .unwrap()
            .target()
            .unwrap();
        let matcher = ProcessMatcher::new(&target, &AppType::Codex).unwrap();
        for command in [
            r#""C:\Program Files\Codex\ChatGPT.exe" --user-data-dir=D:\profile2"#,
            r#"ChatGPT.exe --user-data-dir "D:\Other Account\数据""#,
            r#"ChatGPT.exe --type=renderer --user-data-dir="D:\Other Account""#,
            r#"ChatGPT.exe "--user-data-dir=D:\Other Account" --type=gpu-process"#,
            r#"ChatGPT.exe --USER-DATA-DIR "D:\Other Account""#,
            r#"ChatGPT.exe --user-data-dir="#,
            r#"ChatGPT.exe --user-data-dir"#,
        ] {
            assert!(!matches_command_line(&matcher, command), "{command}");
        }
        let local = dirs::data_local_dir().unwrap();
        let default =
            local.join(r"Packages\OpenAI.Codex_2p2nqsd0c76g0\LocalCache\Roaming\Codex\web\Codex");
        let command = format!(
            r#"ChatGPT.exe --type=renderer --user-data-dir="{}""#,
            default.display()
        );
        assert!(matches_command_line(&matcher, &command));
        assert!(!matches_command_line(
            &matcher,
            &command.replace("2p2nqsd0c76g0", "other")
        ));
        assert!(!matches_command_line(
            &matcher,
            &format!(r#"{command} --user-data-dir=D:\other"#)
        ));
    }

    #[test]
    fn codex_matcher_accepts_default_profile_but_not_node_scripts() {
        let target = Target::application(PathBuf::from(r"C:\Programs\Codex.exe"));
        let matcher = ProcessMatcher::new(&target, &AppType::Codex).unwrap();
        assert!(matches_command_line(&matcher, "Codex.exe"));
        assert!(matches_command_line(&matcher, "Codex.exe --hidden"));
        assert!(matches_command_line(
            &matcher,
            r"Codex.exe -- --user-data-dir=D:\other"
        ));
        assert!(matches_command_line(
            &matcher,
            r#"Codex.exe --label="--user-data-dir=D:\other""#
        ));
        assert!(!matches_command_line(
            &matcher,
            r#"Codex.exe "C:\My App\worker.js""#
        ));

        let roaming = dirs::data_dir().unwrap().display().to_string();
        for command in [
            format!(r#"Codex.exe --user-data-dir "{roaming}\Codex""#),
            format!(
                r#"Codex.exe --type=crashpad-handler --user-data-dir="{roaming}/CODEX/web/Codex/""#
            ),
        ] {
            assert!(matches_command_line(&matcher, &command), "{command}");
        }
        let custom = format!(r#"Codex.exe --user-data-dir="{roaming}\Codex\other""#);
        assert!(!matches_command_line(&matcher, &custom));
    }

    #[test]
    fn other_desktop_apps_still_allow_user_data_dirs_and_exclude_node_scripts() {
        let target = Target::application(PathBuf::from(r"C:\Programs\Antigravity.exe"));
        let matcher = ProcessMatcher::new(&target, &AppType::Agy).unwrap();
        assert!(matches_command_line(
            &matcher,
            r#"Antigravity.exe --type=renderer --user-data-dir="D:\Other Account""#
        ));
        assert_eq!(matcher.args_profile(None), Profile::Default);
        assert!(!matches_command_line(
            &matcher,
            "Antigravity.exe --expose-internals"
        ));
    }

    #[test]
    fn claude_squirrel_matcher_covers_stub_and_versioned_process() {
        let tmp = tempfile::tempdir().unwrap();
        let stub = write_file(tmp.path(), "AnthropicClaude/claude.exe", "");
        let versioned = write_file(tmp.path(), "AnthropicClaude/app-0.12.0/Claude.exe", "");
        let unrelated = write_file(tmp.path(), "OtherApp/Claude.exe", "");

        let target = claude_target(stub.clone());
        assert_eq!(
            target.install_root,
            Some(tmp.path().join("AnthropicClaude"))
        );

        let matcher = ProcessMatcher::new(&target, &AppType::ClaudeDesktop).unwrap();
        assert!(matcher.image_slice_matches(&wide_normalized(&stub)));
        assert!(matcher.image_slice_matches(&wide_normalized(&versioned)));
        assert!(!matcher.image_slice_matches(&wide_normalized(&unrelated)));
    }
}
