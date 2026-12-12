use super::process::{ProcessTracker, GRACEFUL_STOP_TIMEOUT};
use crate::desktop_app::windows_opencode_desktop;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

const CODEX_BETA_PACKAGE: &str = "OpenAI.CodexBeta";
const CODEX_PACKAGES: &[&str] = &["OpenAI.Codex", CODEX_BETA_PACKAGE];
const CLAUDE_PACKAGES: &[&str] = &["Claude", "Anthropic.Claude"];

// Appx activation needs the AUMID, but process control always needs one exact image path.
#[derive(Clone, Debug)]
pub(super) struct Target {
    executable: PathBuf,
    app_id: Option<String>,
}

impl Target {
    pub(super) fn application(path: PathBuf) -> Self {
        Self {
            executable: path,
            app_id: None,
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
            let roots = crate::desktop_app::windows_package_roots(|full_name| {
                desktop_package_name(full_name).is_some()
            });
            sorted_packages(roots)
        });
        packages
            .iter()
            .filter(|package| names.contains(&package.name))
            .find_map(AppxPackage::target)
    }
}

pub(super) fn find_target(app: &str, home: &Path, discovery: &Discovery) -> Option<Target> {
    match app {
        "codex" => discovery
            .appx_target(CODEX_PACKAGES)
            .or_else(|| find_codex_executable(home).map(Target::application)),
        "claude-desktop" => find_claude_executable(home)
            .map(Target::application)
            .or_else(|| discovery.appx_target(CLAUDE_PACKAGES)),
        "opencode" => find_opencode_application(home).map(Target::application),
        _ => None,
    }
}

pub(super) fn is_current(target: &Target) -> bool {
    let path = &target.executable;
    if !is_application_file(path) {
        return false;
    }
    if target.app_id.is_some() {
        return true;
    }
    if has_image_name(path, "Codex.exe") {
        return has_codex_resources(path);
    }
    has_image_name(path, "Claude.exe") || windows_opencode_desktop(path).is_some()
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

pub(super) fn is_running(target: &Target, app: &str) -> Result<bool, String> {
    let mut matcher = ProcessMatcher::new(target, app).ok_or("Invalid desktop executable")?;
    Ok(!matcher.matching_process_ids(true)?.is_empty())
}

pub(super) fn stop(target: &Target, app: &str, label: &str) -> Result<(), String> {
    let mut matcher = ProcessMatcher::new(target, app)
        .ok_or_else(|| format!("Invalid {label} desktop executable"))?;
    ensure_current(target, label)?;
    let mut remaining = matcher.matching_pids()?;
    if remaining.is_empty() {
        return Ok(());
    }

    request_windows_close(&remaining, &mut matcher);
    matcher.wait_for_exit(&mut remaining, GRACEFUL_STOP_TIMEOUT)?;
    if remaining.is_empty() {
        return Ok(());
    }

    // Recheck the installation and each image through the handle used for termination.
    ensure_current(target, label)?;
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

fn ensure_current(target: &Target, label: &str) -> Result<(), String> {
    if is_current(target) {
        Ok(())
    } else {
        Err(format!("{label} desktop executable is no longer available"))
    }
}

pub(super) fn launch(target: &Target, label: &str) -> Result<(), String> {
    ensure_current(target, label)?;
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
    find_codex_executable_in_roots(&local_app_data(home), &program_files_roots())
}

fn find_codex_executable_in_roots(
    local_app_data: &Path,
    program_files_roots: &[PathBuf],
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
}

// A stand-alone codex.exe can be the CLI even in an otherwise plausible directory.
fn has_codex_resources(executable: &Path) -> bool {
    let resources = executable.with_file_name("resources");
    ["app.asar", "owl-app.ini", "owl-electron-app.json"]
        .iter()
        .any(|name| resources.join(name).is_file())
}

fn find_claude_executable(home: &Path) -> Option<PathBuf> {
    let local = local_app_data(home);
    [
        local.join("Programs/Claude/Claude.exe"),
        local.join("Claude/Claude.exe"),
    ]
    .into_iter()
    .find(|path| is_application_file(path))
}

fn find_opencode_application(home: &Path) -> Option<PathBuf> {
    find_opencode_application_in_roots(&local_app_data(home), &program_files_roots())
}

fn find_opencode_application_in_roots(
    local_app_data: &Path,
    program_files_roots: &[PathBuf],
) -> Option<PathBuf> {
    // Windows paths are case-insensitive; don't probe OpenCode and opencode twice.
    [
        "Programs/@opencode-aidesktop/OpenCode.exe",
        "Programs/OpenCode/OpenCode.exe",
        "OpenCode/OpenCode.exe",
    ]
    .into_iter()
    .map(|relative| local_app_data.join(relative))
    .chain(program_files_roots.iter().flat_map(|root| {
        [
            root.join("@opencode-aidesktop/OpenCode.exe"),
            root.join("OpenCode/OpenCode.exe"),
        ]
    }))
    .find(|path| is_application_file(path) && windows_opencode_desktop(path).is_some())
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
            })
        })
    }
}

// Appx versions have four numeric components. Short versions are zero-padded on both sides.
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

struct ProcessMatcher {
    image_name: Vec<u16>,
    executable: Vec<u16>,
    buffer: Vec<u16>,
}

impl ProcessMatcher {
    fn new(target: &Target, app: &str) -> Option<Self> {
        let is_expected_app = match (&target.app_id, app) {
            (Some(id), "codex") => {
                desktop_package_name(id).is_some_and(|name| CODEX_PACKAGES.contains(&name))
            }
            (Some(id), "claude-desktop") => {
                desktop_package_name(id).is_some_and(|name| CLAUDE_PACKAGES.contains(&name))
            }
            (None, "codex") => has_image_name(&target.executable, "Codex.exe"),
            (None, "claude-desktop") => has_image_name(&target.executable, "Claude.exe"),
            (None, "opencode") => has_image_name(&target.executable, "OpenCode.exe"),
            _ => false,
        };
        if !is_expected_app || !target.executable.is_absolute() {
            return None;
        }
        let image_name = target.executable.file_name()?.encode_wide().collect();
        let executable = win32_path(&target.executable);
        // Only an exact Win32 path can match. Size once for that path plus NUL,
        // including long paths, and reuse the buffer across PIDs and stop polls.
        let buffer = vec![0; executable.len() + 1];
        Some(Self {
            image_name,
            executable,
            buffer,
        })
    }

    fn matches_image(&self, name: &[u16]) -> bool {
        name.get(self.image_name.len()) == Some(&0)
            && wide_eq_ignore_case(&name[..self.image_name.len()], &self.image_name)
    }

    fn matching_process_ids(&mut self, first_only: bool) -> Result<Vec<u32>, String> {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };

        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(format!(
                "Failed to read the process list: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ids = Vec::new();
        let mut found = unsafe { Process32FirstW(snapshot, &mut entry) };
        while found != 0 {
            let pid = entry.th32ProcessID;
            if pid != 0 && self.matches_image(&entry.szExeFile) && self.matches_pid(pid) {
                ids.push(pid);
                if first_only {
                    break;
                }
            }
            found = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        unsafe { CloseHandle(snapshot) };
        Ok(ids)
    }

    fn matches_handle(&mut self, handle: windows_sys::Win32::Foundation::HANDLE) -> bool {
        use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;

        let mut length = self.buffer.len() as u32;
        let success =
            unsafe { QueryFullProcessImageNameW(handle, 0, self.buffer.as_mut_ptr(), &mut length) };
        success != 0 && self.matches_path(&self.buffer[..length as usize])
    }

    fn matches_path(&self, path: &[u16]) -> bool {
        wide_eq_ignore_case(path, &self.executable)
    }

    fn terminate_matching_process(&mut self, process_id: u32) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        };

        if !self.matches_pid(process_id) {
            return;
        }
        let handle = unsafe {
            OpenProcess(
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                process_id,
            )
        };
        if handle.is_null() {
            return;
        }
        if self.matches_handle(handle) {
            unsafe { TerminateProcess(handle, 1) };
        }
        unsafe { CloseHandle(handle) };
    }
}

impl ProcessTracker for ProcessMatcher {
    type Pid = u32;

    fn matching_pids(&mut self) -> Result<Vec<u32>, String> {
        self.matching_process_ids(false)
    }

    fn matches_pid(&mut self, process_id: u32) -> bool {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
        if handle.is_null() {
            return false;
        }
        let matched = self.matches_handle(handle);
        unsafe { CloseHandle(handle) };
        matched
    }
}

fn win32_path(path: &Path) -> Vec<u16> {
    path.as_os_str()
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

fn wide_eq_ignore_case(left: &[u16], right: &[u16]) -> bool {
    use windows_sys::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
    left.len() == right.len()
        && unsafe {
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
        // EnumWindows invokes this callback synchronously with our live request.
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

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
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
        let newer = package(root, "OpenAI.Codex_1.10_x64__pub", "app/Codex.exe");
        let claude = package(root, "Claude_5.0_x64__pub", "app/Claude.exe");
        let discovery = Discovery {
            packages: OnceLock::from(sorted_packages(vec![
                beta.clone(),
                older.clone(),
                newer.clone(),
                claude,
                ("OpenAI.Codex_2.0_x64__pub".into(), root.join("removed")),
            ])),
        };
        let current = find_target("codex", root, &discovery).unwrap();
        assert_eq!(current.executable, newer.1.join("app/Codex.exe"));
        assert_eq!(current.app_id.as_deref(), Some("OpenAI.Codex_pub!App"));
        assert!(is_current(&current));
        let other = discovery.appx_target(CLAUDE_PACKAGES).unwrap();
        assert!(ProcessMatcher::new(&other, "claude-desktop").is_some());
        assert!(ProcessMatcher::new(&other, "codex").is_none());

        fs::remove_file(&current.executable).unwrap();
        assert!(!is_current(&current));
        assert!(ensure_current(&current, "Codex").is_err());
        let fallback = discovery.appx_target(CODEX_PACKAGES).unwrap();
        assert_eq!(fallback.executable, older.1.join("Codex.exe"));
        fs::remove_file(&fallback.executable).unwrap();
        assert_eq!(
            discovery.appx_target(CODEX_PACKAGES).unwrap().executable,
            beta.1.join("app/Codex.exe")
        );
    }

    #[test]
    fn renamed_codex_image_is_only_valid_as_the_packaged_main_entry() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let executable = write_file(root, "app/ChatGPT.exe", "");
        write_file(
            root,
            "AppxManifest.xml",
            r#"<Package>
            <Identity Name="OpenAI.Codex" Version="26.1209.2770.0" />
            <Applications>
              <Application Id="CodexChromeNativeHost" Executable="app\resources\extension-host.exe" />
              <Application Id="App" Executable="app/ChatGPT.exe" EntryPoint="Windows.FullTrustApplication" />
              <Application Id="CodexCoreCommandRunner" Executable="app/resources/codex-command-runner.exe" />
            </Applications></Package>"#,
        );
        let package = AppxPackage::parse(CODEX_FULL_NAME, root.to_owned()).unwrap();
        let target = package.target().unwrap();
        assert_eq!(
            target.app_id.as_deref(),
            Some("OpenAI.Codex_2p2nqsd0c76g0!App")
        );
        assert_eq!(target.executable, executable);
        let matcher = ProcessMatcher::new(&target, "codex").unwrap();
        assert!(matcher.matches_image(&wide("CHATGPT.EXE\0")));
        assert!(!matcher.matches_image(&wide("codex.exe\0")));
        assert!(!matcher.matches_path(&wide(
            r"C:\WindowsApps\OpenAI.ChatGPT_1.0_x64__pub\app\ChatGPT.exe"
        )));
        assert!(ProcessMatcher::new(&Target::application(executable), "codex").is_none());
        assert!(AppxPackage::parse("OpenAI.ChatGPT_99.0_x64__pub", root.to_owned()).is_none());
        assert!(!is_desktop_entry(
            "OpenAI.Codex",
            "Helper",
            Path::new("app/ChatGPT.exe")
        ));
        assert!(!is_desktop_entry(
            "OpenAI.Codex",
            "App",
            Path::new("ChatGPT.exe")
        ));
        write_file(
            root,
            "AppxManifest.xml",
            r#"<Application Id="App" Executable="app/ChatGPT.exe" />"#,
        );
        assert!(package.target().is_none());
        for (name, version) in [
            ("OpenAI.ChatGPT", "26.1209.2770.0"),
            ("OpenAI.Codex", "26.1210.1.0"),
        ] {
            let manifest = format!(
                r#"<Identity Name="{name}" Version="{version}" />
                <Application Id="App" Executable="app/ChatGPT.exe" />"#
            );
            write_file(root, "AppxManifest.xml", &manifest);
            assert!(package.target().is_none());
        }
    }

    #[test]
    fn xml_attributes_require_a_complete_name() {
        let tag = r#"Application OtherId="wrong" Id = "OpenAI.Codex" Description='test'"#;
        assert_eq!(xml_attr(tag, "Id"), Some("OpenAI.Codex"));
        assert_eq!(xml_attr(r#"Application OtherId="wrong""#, "Id"), None);
        assert_eq!(xml_attr(r#"Application Identifier="wrong""#, "Id"), None);
        assert_eq!(
            xml_attr(r#"Application Description=' Id="wrong"'"#, "Id"),
            None
        );
    }

    #[test]
    fn manifest_pairs_the_desktop_id_and_path_and_never_falls_back_to_the_package_root() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let package = AppxPackage::parse(CODEX_FULL_NAME, root.to_owned()).unwrap();
        assert!(package.target().is_none());
        for relative in [
            "app/resources/codex.exe",
            "app/resources/codex-cli/bin/codex.exe",
            "bin/codex.exe",
        ] {
            write_file(root, relative, "");
        }
        let manifest = r#"<Identity Name="OpenAI.Codex" Version="26.1209.2770.0" />
            <Applications>
            <!-- <Application Id="Comment" Executable="app/Codex.exe"/> -->
            <Application Id="Cli" Executable="app/resources/codex.exe" />
            <Application Id="Missing" />
            <Application ResourceId="Wrong" Executable="app/Codex.exe" />
            <ns:Application Description=' Id="Wrong"' Id = 'Desktop' Executable="app\Codex.exe" />
        </Applications>"#;
        write_file(root, "AppxManifest.xml", manifest);
        assert!(package.target().is_none());
        let executable = write_file(root, "app/Codex.exe", "");
        let target = package.target().unwrap();
        assert_eq!(
            target.app_id.as_deref(),
            Some("OpenAI.Codex_2p2nqsd0c76g0!Desktop")
        );
        assert_eq!(target.executable, executable);
        let matcher = ProcessMatcher::new(&target, "codex").unwrap();
        assert!(matcher.matches_image(&wide("codex.exe\0")));
        assert!(matcher.matches_path(&win32_path(&executable)));
        for path in [
            r"app\resources\codex.exe",
            r"app\resources\bin\codex.exe",
            r"app\resources\codex-cli\bin\codex.exe",
            r"bin\codex.exe",
            r"..\Codex.exe",
            r"app\..\Codex.exe",
            r"C:\app\Codex.exe",
            r"\app\Codex.exe",
        ] {
            assert!(
                !is_desktop_entry("OpenAI.Codex", "App", Path::new(path)),
                "{path}"
            );
            let image = root.join(path);
            assert!(!matcher.matches_path(&win32_path(&image)), "{path}");
        }
    }

    #[test]
    fn traditional_codex_needs_desktop_resources_and_excludes_aliases_chatgpt_and_cli() {
        let root = tempfile::tempdir().unwrap();
        let local = root.path().join("AppData/Local");
        let programs = root.path().join("Program Files");
        for relative in [
            "Microsoft/WindowsApps/ChatGPT.exe",
            "Microsoft/WindowsApps/Codex.exe",
            "Programs/ChatGPT/ChatGPT.exe",
            "Programs/OpenAI/ChatGPT/ChatGPT.exe",
            "OpenAI/ChatGPT/ChatGPT.exe",
            "OpenAI/Codex/bin/1.2/codex.exe",
            "OpenAI/Codex/codex.exe",
        ] {
            write_file(&local, relative, "");
        }
        write_file(&programs, "OpenAI/ChatGPT/ChatGPT.exe", "");
        let find = || find_codex_executable_in_roots(&local, std::slice::from_ref(&programs));
        assert!(find().is_none());
        let application = write_file(&programs, "OpenAI/Codex/Codex.exe", "");
        let resources = write_file(&programs, "OpenAI/Codex/resources/app.asar", "");
        assert_eq!(find(), Some(application.clone()));
        let target = Target::application(application);
        assert!(is_current(&target));
        fs::remove_file(resources).unwrap();
        assert!(!is_current(&target));
    }

    #[test]
    fn snapshot_filter_is_exact_and_path_buffer_is_sized_for_one_image() {
        let target = Target::application(PathBuf::from("C:/Apps/Codex/Codex.exe"));
        let matcher = ProcessMatcher::new(&target, "codex").unwrap();
        assert!(matcher.matches_image(&wide("cOdEx.EXE\0trailing")));
        for image in [
            "Codex.exe",
            "Codex.exe.old\0",
            "ChatGPT.exe\0",
            "helper.exe\0",
            "\0",
        ] {
            assert!(!matcher.matches_image(&wide(image)), "{image}");
        }
        assert!(matcher.matches_path(&wide(r"c:\APPS\codex\CODEX.EXE")));
        for path in [
            r"C:\Apps\Codex\resources\codex.exe",
            r"C:\Apps\Codex\bin\codex.exe",
            r"C:\Apps\Codex.old\Codex.exe",
            r"C:\Apps\Other\Codex.exe",
        ] {
            assert!(!matcher.matches_path(&wide(path)), "{path}");
        }
        assert_eq!(matcher.buffer.len(), matcher.executable.len() + 1);
        let long_path = format!(r"C:\{}Codex.exe", "folder\\".repeat(60));
        let target = Target::application(PathBuf::from(&long_path));
        let matcher = ProcessMatcher::new(&target, "codex").unwrap();
        assert_eq!(matcher.buffer.len(), long_path.encode_utf16().count() + 1);
        assert!(matcher.matches_path(&wide(&long_path)));
    }

    #[test]
    fn opencode_requires_the_same_desktop_markers_as_cli_discovery() {
        let root = tempfile::tempdir().unwrap();
        let local = root.path().join("AppData/Local");
        let find = || find_opencode_application_in_roots(&local, &[]);
        write_file(&local, "Programs/OpenCode/OpenCode.exe", "");
        let desktop = local.join("Programs/@opencode-aidesktop");
        let application = write_file(&desktop, "OpenCode.exe", "");
        let target = Target::application(application.clone());
        assert_eq!(find(), None);
        assert!(!is_current(&target));
        for marker in [
            "opencode-cli.exe",
            "resources/opencode-cli.exe",
            "resources/app.asar",
        ] {
            let resource = write_file(&desktop, marker, "");
            assert_eq!(find(), Some(application.clone()));
            assert!(is_current(&target));
            fs::remove_file(resource).unwrap();
            assert!(!is_current(&target));
        }
    }
}
