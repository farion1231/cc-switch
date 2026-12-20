//! Package-manager discovery and tool install/update lifecycle execution.

#[allow(unused_imports)]
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallMethod {
    Curl,
    Homebrew,
    Powershell,
    Cmd,
    Npm,
    NpmLegacy,
    NpmModern,
    Pnpm,
    PnpmBuild,
    Yarn,
    Bun,
}

#[derive(serde::Deserialize)]
pub(crate) struct AppInstaller {
    pub(crate) platforms: Vec<String>,
    pub(crate) command: String,
}

pub(crate) type InstallCatalogue = HashMap<String, HashMap<String, AppInstaller>>;

pub(crate) static INSTALLERS: LazyLock<Result<InstallCatalogue, serde_json::Error>> =
    LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../../src/config/appInstallers.json"))
    });

pub(super) fn current_install_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

pub(super) fn app_has_direct_installer(tool: &str, method: &str, platform: &str) -> bool {
    INSTALLERS
        .as_ref()
        .ok()
        .and_then(|catalogue| catalogue.get(tool))
        .and_then(|channels| channels.get(method))
        .is_some_and(|installer| installer.platforms.iter().any(|target| target == platform))
}

/// Whether `tool` documents `channel` on `platform` in CC Switch's install catalog
/// (`appInstallers.json` + `installCommands.ts`). This only decides which directories to
/// search and whether a channel CC Switch cannot update itself gets the Update Guide.
/// Never use it to decide whether an installation can be updated: the catalog lists what
/// we recommend, so gating on it silently hides updates for every channel it omits.
/// `resolve_update_command` answers that.
pub(super) fn tool_documents_install_channel(tool: &str, channel: &str, platform: &str) -> bool {
    match channel {
        "npm" => ["npm", "npm-legacy", "npm-modern"]
            .into_iter()
            .any(|method| app_has_direct_installer(tool, method, platform)),
        "volta" | "nvm" | "fnm" => tool_documents_install_channel(tool, "npm", platform),
        "pnpm" => ["pnpm", "pnpm-build"]
            .into_iter()
            .any(|method| app_has_direct_installer(tool, method, platform)),
        "yarn" | "bun" | "curl" => app_has_direct_installer(tool, channel, platform),
        "homebrew" => {
            app_has_direct_installer(tool, "homebrew", platform)
                || (platform == "linux" && tool == "copilot")
        }
        "powershell" => {
            app_has_direct_installer(tool, "powershell", platform)
                || app_has_direct_installer(tool, "cmd", platform)
        }
        "scoop" => platform == "windows" && matches!(tool, "claude" | "codex" | "opencode"),
        "winget" => {
            platform == "windows"
                && matches!(tool, "claude" | "codex" | "grok" | "opencode" | "copilot")
        }
        "choco" => platform == "windows" && tool == "opencode",
        "vite" => tool == "opencode",
        "mise" => tool == "opencode" || (matches!(platform, "macos" | "linux") && tool == "omp"),
        "nix" => {
            matches!(platform, "macos" | "linux") && matches!(tool, "openclaw" | "hermes" | "omp")
        }
        "macports" => platform == "macos" && tool == "gemini",
        "msi" => platform == "windows" && tool == "copilot",
        _ => false,
    }
}

pub(crate) fn app_install_command(
    app: &str,
    method: InstallMethod,
    platform: &str,
) -> Result<&'static str, String> {
    let method = match method {
        InstallMethod::Curl => "curl",
        InstallMethod::Homebrew => "homebrew",
        InstallMethod::Powershell => "powershell",
        InstallMethod::Cmd => "cmd",
        InstallMethod::Npm => "npm",
        InstallMethod::NpmLegacy => "npm-legacy",
        InstallMethod::NpmModern => "npm-modern",
        InstallMethod::Pnpm => "pnpm",
        InstallMethod::PnpmBuild => "pnpm-build",
        InstallMethod::Yarn => "yarn",
        InstallMethod::Bun => "bun",
    };
    INSTALLERS
        .as_ref()
        .map_err(|_| "Invalid bundled installation catalogue".to_string())?
        .get(app)
        .and_then(|channels| channels.get(method))
        .filter(|installer| installer.platforms.iter().any(|target| target == platform))
        .map(|installer| installer.command.as_str())
        .ok_or_else(|| {
            "This install method is unavailable for the selected app and platform.".into()
        })
}

/// Bind a bundled command to the manager resolved by PATH-only preflight.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn bind_install_executable(
    command: &str,
    manager: &str,
    executable: &str,
) -> Result<String, String> {
    let arguments = command
        .strip_prefix(manager)
        .and_then(|tail| tail.strip_prefix(' '))
        .ok_or("The bundled command does not match the selected package manager.")?;
    Ok(format!("{executable} {arguments}"))
}

#[cfg(target_os = "windows")]
pub(crate) fn windows_manager_batch(
    command: &str,
    manager: &str,
    launcher: &Path,
) -> Result<String, String> {
    let launcher = windows_shell_compatible_path(launcher);
    // This is batch text, with no CALL reparse: percent needs one escaping pass.
    let executable = win_double_quote(&launcher.to_string_lossy().replace('%', "%%"));
    let bound = bind_install_executable(command, manager, &executable)?;
    // A .cmd manager tail-chains the batch; a native manager returns its exit
    // code at EOF. Neither needs CALL (which corrupts quoted caret paths).
    Ok(format!("@echo off\r\n@chcp 65001>nul\r\n{bound}\r\n"))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_terminal_method_allowed(
    method: InstallMethod,
    preferred_terminal: Option<&str>,
) -> bool {
    let terminal = preferred_terminal
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("cmd");
    match method {
        InstallMethod::Powershell => matches!(terminal, "powershell" | "wt"),
        InstallMethod::Cmd => matches!(terminal, "cmd" | "wt"),
        _ => true,
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn windows_system32_dir() -> PathBuf {
    PathBuf::from(
        std::env::var_os("SystemRoot").unwrap_or_else(|| std::ffi::OsString::from(r"C:\Windows")),
    )
    .join("System32")
}

#[cfg(target_os = "windows")]
pub(crate) fn windows_cmd_exe() -> PathBuf {
    windows_system32_dir().join("cmd.exe")
}

#[cfg(target_os = "windows")]
pub(crate) fn resolve_windows_powershell() -> Option<PathBuf> {
    if let Ok(Some(resolved)) = resolve_path_default_entry(
        "powershell",
        CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
    ) {
        return Some(resolved.launcher);
    }
    let system_powershell = windows_system32_dir()
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    if system_powershell.is_file() {
        return Some(system_powershell);
    }
    resolve_path_default_entry(
        "pwsh",
        CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
    )
    .ok()
    .flatten()
    .map(|resolved| resolved.launcher)
}

#[cfg(target_os = "windows")]
pub(crate) fn resolve_windows_curl() -> Option<PathBuf> {
    let path_curl = resolve_path_default_entry(
        "curl",
        CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
    )
    .ok()
    .flatten()
    .map(|resolved| resolved.launcher);
    if let Some(launcher) = path_curl.as_ref().filter(|path| {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }) {
        return Some(launcher.clone());
    }
    let system_curl = windows_system32_dir().join("curl.exe");
    if system_curl.is_file() {
        return Some(system_curl);
    }
    path_curl
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn extract_windows_powershell_installer_url(command: &str) -> Result<&str, String> {
    let trimmed = command.trim();
    let url = if let Some(url) = trimmed
        .strip_prefix("irm ")
        .and_then(|rest| rest.strip_suffix(" | iex"))
    {
        url
    } else if let Some(url) = trimmed
        .strip_prefix("iex (irm ")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        url
    } else {
        return Err("Unsupported Windows PowerShell installer command.".into());
    };
    if !url.starts_with("https://")
        || url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        || url.contains('\'')
        || url.contains('"')
        || url.contains('`')
        || url.contains('$')
        || url.contains(';')
        || url.contains('|')
        || url.contains('&')
    {
        return Err("Unsupported Windows PowerShell installer URL.".into());
    }
    Ok(url)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) const WINDOWS_POWERSHELL_PRELUDE: &str = concat!(
    r#"$env:PSModulePath = "$PSHOME\Modules;$env:PSModulePath"; "#,
    "$ProgressPreference = 'SilentlyContinue'; ",
    "$global:__cc_switch_read_host_counts = @{}; ",
    "$global:__cc_switch_read_host_total = 0; ",
    "function global:Read-Host { ",
    "param([Parameter(ValueFromRemainingArguments = $true)] $PromptArgs); ",
    "$global:__cc_switch_read_host_total++; ",
    "$key = [string]($PromptArgs -join ' '); ",
    "$count = if ($global:__cc_switch_read_host_counts.ContainsKey($key)) { $global:__cc_switch_read_host_counts[$key] + 1 } else { 1 }; ",
    "$global:__cc_switch_read_host_counts[$key] = $count; ",
    "if ($count -gt 3 -or $global:__cc_switch_read_host_total -gt 16) { ",
    "throw \"Non-interactive installer requires input: $key\" ",
    "}; ",
    "return '' ",
    "}; ",
);

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_powershell_non_interactive_script(body: &str) -> String {
    format!(
        "{WINDOWS_POWERSHELL_PRELUDE}try {{ {body} }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); $__cc_code = Get-Variable -Name LASTEXITCODE -ValueOnly -ErrorAction SilentlyContinue; if ($__cc_code -and $__cc_code -ne 0) {{ exit $__cc_code }} else {{ exit 1 }} }}"
    )
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_powershell_batch(command: &str, launcher: &Path) -> Result<String, String> {
    let url = extract_windows_powershell_installer_url(command)?;
    let launcher = windows_shell_compatible_path(launcher);
    let executable = win_double_quote(&launcher.to_string_lossy().replace('%', "%%"));
    // Scope ErrorAction Stop to the download so upstream install.ps1 non-terminating
    // errors keep their default behavior while network failures abort before iex.
    let script = windows_powershell_non_interactive_script(&format!(
        "$__cc_switch_script = Invoke-RestMethod -Uri '{url}' -ErrorAction Stop; Invoke-Expression $__cc_switch_script"
    ));
    let encoded = tool_lifecycle_command::powershell_encoded_command(&script);
    Ok(format!(
        "@echo off\r\n@chcp 65001>nul\r\n{executable} -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {encoded}\r\n"
    ))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn extract_windows_cmd_installer_url(command: &str) -> Result<&str, String> {
    let rest = command
        .trim()
        .strip_prefix("curl -fsSL ")
        .ok_or_else(|| "Unsupported Windows CMD installer command.".to_string())?;
    let (url, tail) = rest
        .split_once(" -o install.cmd && install.cmd")
        .ok_or_else(|| "Unsupported Windows CMD installer command.".to_string())?;
    if !matches!(tail, "" | " && del install.cmd")
        || !url.starts_with("https://")
        || url.chars().any(char::is_whitespace)
        || url.contains('"')
        || url.contains('%')
        || url.contains('&')
        || url.contains('|')
    {
        return Err("Unsupported Windows CMD installer URL.".into());
    }
    Ok(url)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_cmd_batch(command: &str, curl_launcher: &Path) -> Result<String, String> {
    let url = extract_windows_cmd_installer_url(command)?;
    let curl_launcher = windows_shell_compatible_path(curl_launcher);
    let is_batch_shim = curl_launcher
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
    // `call` runs a second percent-expansion pass on batch wrappers, so double again.
    let escaped_path = if is_batch_shim {
        curl_launcher.to_string_lossy().replace('%', "%%%%")
    } else {
        curl_launcher.to_string_lossy().replace('%', "%%")
    };
    let executable = win_double_quote(&escaped_path);
    let curl_invocation = if is_batch_shim {
        format!("call {executable}")
    } else {
        executable
    };
    // Run inside the auto-cleaned temp script directory (%~dp0) rather than
    // System32, and tail-chain install.cmd without CALL.
    Ok(format!(
        "@echo off\r\n@chcp 65001>nul\r\ncd /d \"%~dp0\" || exit /b %errorlevel%\r\n{curl_invocation} -fsSL \"{url}\" -o \"%~dp0install.cmd\"\r\nif errorlevel 1 exit /b %errorlevel%\r\n\"%~dp0install.cmd\"\r\n"
    ))
}

/// Check only known package managers in the same PATH used by the installer.
#[tauri::command]
pub async fn get_install_manager_availability(
    methods: Vec<InstallMethod>,
) -> Result<HashMap<String, bool>, String> {
    tokio::task::spawn_blocking(move || install_manager_availability(&methods, true))
        .await
        .map_err(|error| error.to_string())
}

pub(crate) fn install_manager_availability(
    methods: &[InstallMethod],
    passive: bool,
) -> HashMap<String, bool> {
    let managers = [
        ("npm", "npm"),
        ("pnpm", "pnpm"),
        ("yarn", "yarn"),
        ("bun", "bun"),
        ("node", "node"),
        ("curl", "curl"),
        ("homebrew", "brew"),
    ];
    #[cfg(not(target_os = "windows"))]
    let login_env = login_shell_env(CommandDeadline::from_timeout(Some(
        std::time::Duration::from_secs(10),
    )));
    #[cfg(not(target_os = "windows"))]
    let path = {
        let inherited = std::env::var("PATH").unwrap_or_default();
        login_env
            .as_ref()
            .and_then(|env| env.path.clone())
            .map_or_else(
                || inherited.clone(),
                |path| merge_path_segments(&path, &inherited),
            )
    };
    #[cfg(target_os = "windows")]
    let path = effective_path_string();
    #[cfg(not(target_os = "windows"))]
    let vars = login_env
        .as_ref()
        .map_or(&[][..], |env| env.vars.as_slice());
    #[cfg(target_os = "windows")]
    let vars = &[][..];
    let mut result: HashMap<String, bool> = managers
        .into_iter()
        .map(|(key, executable)| {
            #[cfg(not(target_os = "windows"))]
            let available = std::process::Command::new("/bin/sh")
                .args(["-c", &format!("command -v {executable}")])
                .env("PATH", &path)
                .output()
                .is_ok_and(|output| output.status.success());
            #[cfg(target_os = "windows")]
            let available = resolve_path_default_entry(
                executable,
                CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
            )
            .is_ok_and(|entry| entry.is_some());
            let available = available
                && (key != "yarn"
                    || !methods.contains(&InstallMethod::Yarn)
                    || manager_query(&path, vars, "yarn", passive)
                        .map_or(passive, |version| is_yarn_classic(&version)));
            let available = available
                && (key != "pnpm"
                    || !methods.iter().any(|method| {
                        matches!(method, InstallMethod::Pnpm | InstallMethod::PnpmBuild)
                    })
                    || manager_query(&path, vars, "pnpm", passive)
                        .map_or(passive, |output| Path::new(output.trim()).is_absolute()));
            (key.to_owned(), available)
        })
        .collect();
    if methods
        .iter()
        .any(|method| matches!(method, InstallMethod::NpmLegacy | InstallMethod::NpmModern))
    {
        let modern = if result.get("npm") == Some(&true) && result.get("node") == Some(&true) {
            manager_query(&path, vars, "npm", passive)
                .and_then(|version| npm_supports_script_allowlist(&version))
        } else {
            None
        };
        result.insert("npm-legacy".into(), modern == Some(false));
        result.insert("npm-modern".into(), modern == Some(true));
    }
    if methods.contains(&InstallMethod::PnpmBuild) {
        let available = result.get("pnpm") == Some(&true)
            && manager_query(&path, vars, "pnpm-version", passive)
                .map_or(passive, |version| pnpm_supports_allow_build(&version));
        result.insert("pnpm-build".into(), available);
    }
    if methods.contains(&InstallMethod::Powershell) {
        #[cfg(target_os = "windows")]
        let available = resolve_windows_powershell().is_some();
        #[cfg(not(target_os = "windows"))]
        let available = false;
        result.insert("powershell".into(), available);
    }
    if methods.contains(&InstallMethod::Cmd) {
        #[cfg(target_os = "windows")]
        let available = windows_cmd_exe().is_file() && resolve_windows_curl().is_some();
        #[cfg(not(target_os = "windows"))]
        let available = false;
        result.insert("cmd".into(), available);
    }
    result
}

pub(crate) fn manager_query(
    path: &str,
    vars: &[(String, String)],
    manager: &'static str,
    passive: bool,
) -> Option<String> {
    let (executable, args): (&str, &[&str]) = match manager {
        "npm" => ("npm", &["--version"]),
        "yarn" => ("yarn", &["--version"]),
        "pnpm" => ("pnpm", &["bin", "-g"]),
        "pnpm-version" => ("pnpm", &["--version"]),
        "npm-prefix" => ("npm", &["prefix", "-g"]),
        "bun-bin" => ("bun", &["pm", "bin", "-g"]),
        "yarn-bin" => ("yarn", &["global", "bin"]),
        "yarn-dir" => ("yarn", &["global", "dir"]),
        _ => return None,
    };
    use std::process::Stdio;
    #[cfg(not(target_os = "windows"))]
    let mut command = std::process::Command::new(executable);
    #[cfg(not(target_os = "windows"))]
    command.args(args);
    #[cfg(target_os = "windows")]
    let query_script_dir = tempfile::Builder::new()
        .prefix("cc_switch_manager_")
        .tempdir()
        .ok()?;
    #[cfg(target_os = "windows")]
    let mut command = {
        let resolved = resolve_path_default_entry(
            executable,
            CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
        )
        .ok()
        .flatten()?;
        let batch = query_script_dir.path().join("query.bat");
        let invocation = format!("{executable} {}", args.join(" "));
        std::fs::write(
            &batch,
            windows_manager_batch(&invocation, executable, &resolved.launcher).ok()?,
        )
        .ok()?;
        windows_lifecycle_command(&batch, path)
    };
    #[cfg(not(target_os = "windows"))]
    // Even read-only global queries may load project-local package-manager
    // plugins (for example .pnpmfile.cjs). Never inherit the launch project.
    command.current_dir(crate::config::get_home_dir());
    command
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(not(target_os = "windows"))]
    {
        apply_login_shell_vars(&mut command, vars);
        isolate_child_process_group(&mut command);
    }
    #[cfg(target_os = "windows")]
    let _ = vars;
    if passive {
        command.env("COREPACK_ENABLE_NETWORK", "0");
    }
    let child = command.spawn().ok()?;
    wait_child_output(
        child,
        CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
    )
    .ok()
    .filter(|output| output.status.success())
    .map(|output| decode_command_output(&output.stdout))
}

pub(crate) struct ManagerBinEntry {
    pub(crate) started: std::time::Instant,
    pub(crate) published: std::time::Instant,
    pub(crate) path: Option<PathBuf>,
}
pub(crate) type ManagerBinCache = HashMap<&'static str, ManagerBinEntry>;
pub(crate) static MANAGER_BIN_CACHE: LazyLock<std::sync::Mutex<ManagerBinCache>> =
    LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

pub(crate) fn manager_bin_queries(method: Option<InstallMethod>) -> &'static [&'static str] {
    match method {
        Some(InstallMethod::Npm | InstallMethod::NpmLegacy | InstallMethod::NpmModern) => {
            &["npm-prefix"]
        }
        Some(InstallMethod::Pnpm | InstallMethod::PnpmBuild) => &["pnpm"],
        Some(InstallMethod::Yarn) => &["yarn-bin", "yarn-dir"],
        Some(InstallMethod::Bun) => &["bun-bin"],
        Some(_) => &[],
        None => &["npm-prefix", "pnpm", "yarn-bin", "yarn-dir", "bun-bin"],
    }
}

pub(super) fn manager_bin_paths() -> Vec<PathBuf> {
    MANAGER_BIN_CACHE
        .lock()
        .ok()
        .map(|cache| {
            manager_bin_queries(None)
                .iter()
                .filter_map(|query| {
                    cache
                        .get(query)
                        .and_then(|entry| entry.path.clone())
                        .map(|path| {
                            if *query == "yarn-dir" {
                                path.join("node_modules/.bin")
                            } else {
                                path
                            }
                        })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn configured_yarn_global_dir() -> Option<PathBuf> {
    static QUERY_LOCK: LazyLock<std::sync::Mutex<()>> = LazyLock::new(|| std::sync::Mutex::new(()));
    let _guard = QUERY_LOCK.lock().ok()?;
    let fresh = MANAGER_BIN_CACHE
        .lock()
        .ok()?
        .get("yarn-dir")
        .is_some_and(|entry| entry.published.elapsed().as_secs() < 2);
    if !fresh {
        refresh_manager_bins(Some(InstallMethod::Yarn));
    }
    MANAGER_BIN_CACHE.lock().ok()?.get("yarn-dir")?.path.clone()
}

pub(crate) fn refresh_manager_bins(method: Option<InstallMethod>) {
    let queries = manager_bin_queries(method);
    let queries: Vec<_> = if method.is_none() {
        let Ok(cache) = MANAGER_BIN_CACHE.lock() else {
            return;
        };
        queries
            .iter()
            .copied()
            .filter(|query| {
                cache
                    .get(query)
                    .is_none_or(|entry| entry.published.elapsed().as_secs() >= 2)
            })
            .collect()
    } else {
        queries.to_vec()
    };
    if queries.is_empty() {
        return;
    }
    let checked = std::time::Instant::now();
    let paths = discover_manager_bins(&queries);
    if let Ok(mut cache) = MANAGER_BIN_CACHE.lock() {
        for (query, path) in paths {
            if cache
                .get(query)
                .is_none_or(|entry| entry.started <= checked)
            {
                let path = path.or_else(|| cache.get(query).and_then(|entry| entry.path.clone()));
                cache.insert(
                    query,
                    ManagerBinEntry {
                        started: checked,
                        published: std::time::Instant::now(),
                        path,
                    },
                );
            }
        }
    }
}

pub(crate) fn discover_manager_bins(
    queries: &[&'static str],
) -> Vec<(&'static str, Option<PathBuf>)> {
    #[cfg(not(target_os = "windows"))]
    let env = login_shell_env(CommandDeadline::from_timeout(Some(
        std::time::Duration::from_secs(10),
    )));
    #[cfg(not(target_os = "windows"))]
    let path = env
        .as_ref()
        .and_then(|env| env.path.as_deref())
        .map_or_else(
            || std::env::var("PATH").unwrap_or_default(),
            |path| merge_path_segments(path, &std::env::var("PATH").unwrap_or_default()),
        );
    #[cfg(target_os = "windows")]
    let path = effective_path_string();
    #[cfg(not(target_os = "windows"))]
    let vars = env.as_ref().map_or(&[][..], |env| env.vars.as_slice());
    #[cfg(target_os = "windows")]
    let vars = &[][..];
    std::thread::scope(|scope| {
        let handles: Vec<_> = queries
            .iter()
            .map(|&query| {
                let path = &path;
                scope.spawn(move || {
                    let directory = manager_query(path, vars, query, true)
                        .map(|output| PathBuf::from(output.trim()))
                        .filter(|directory| directory.is_absolute());
                    #[cfg(not(target_os = "windows"))]
                    let directory = directory.map(|directory| {
                        if query == "npm-prefix" {
                            directory.join("bin")
                        } else {
                            directory
                        }
                    });
                    (query, directory)
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    })
}

pub(crate) fn npm_supports_script_allowlist(version: &str) -> Option<bool> {
    let mut parts = version.trim().split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let _patch = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor) >= (11, 16))
}

pub(crate) fn pnpm_supports_allow_build(version: &str) -> bool {
    let mut parts = version.trim().split('.');
    let parsed = parts
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .zip(parts.next().and_then(|minor| minor.parse::<u32>().ok()));
    parsed.is_some_and(|version| version >= (10, 4))
}

pub(crate) fn is_yarn_classic(version: &str) -> bool {
    let mut parts = version.trim().split('.');
    parts.next() == Some("1")
        && parts.next().is_some_and(|part| part.parse::<u32>().is_ok())
        && parts.next().is_some_and(|part| part.parse::<u32>().is_ok())
        && parts.next().is_none()
}

// Keep Tauri's optional IPC arguments compatible with existing callers.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn run_tool_lifecycle_action(
    app: AppHandle,
    tools: Vec<String>,
    action: String,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
    uninstall_plan: Option<ToolUninstallPlan>,
    update_plan: Option<ToolUpdatePlan>,
    confirmed_update: Option<String>,
    install_method: Option<InstallMethod>,
) -> Result<(), String> {
    if let Some(method) = install_method {
        if action != "install"
            || tools.len() != 1
            || confirmed_update.is_some()
            || update_plan.is_some()
            || uninstall_plan.is_some()
        {
            return Err("Select one app and one installation method.".into());
        }
        let app_id = if tools[0] == "claude-desktop" {
            "claude-desktop"
        } else {
            normalize_requested_tools(&tools)
                .into_iter()
                .next()
                .ok_or("Unsupported installation target.")?
        };
        if cfg!(all(target_os = "windows", target_arch = "aarch64"))
            && matches!(app_id, "qoder" | "qodercn")
        {
            return Err("Qoder CLI does not support native Windows ARM64.".into());
        }
        let command = app_install_command(app_id, method, std::env::consts::OS)?.to_owned();
        #[cfg(target_os = "windows")]
        if !windows_terminal_method_allowed(
            method,
            crate::settings::get_preferred_terminal().as_deref(),
        ) {
            return Err("This terminal installation method is disabled because it does not match your preferred terminal.".into());
        }
        let requested = vec![app_id];
        let progress = ToolLifecycleProgress::from_app(app, &requested);
        let queued = progress.clone();
        return TOOL_LIFECYCLE
            .run_with_queue_notice(
                requested,
                move || queued.queued(),
                move |_| {
                    progress.running();
                    let available = install_manager_availability(&[method], false);
                    let manager = match method {
                        InstallMethod::Npm
                        | InstallMethod::NpmLegacy
                        | InstallMethod::NpmModern => "npm",
                        InstallMethod::Pnpm | InstallMethod::PnpmBuild => "pnpm",
                        InstallMethod::Yarn => "yarn",
                        InstallMethod::Bun => "bun",
                        InstallMethod::Curl => "curl",
                        InstallMethod::Homebrew => "homebrew",
                        InstallMethod::Powershell => "powershell",
                        InstallMethod::Cmd => "cmd",
                    };
                    if !available.get(manager).copied().unwrap_or(false) {
                        return Err(if manager == "yarn" {
                            "Yarn Classic (1.x) is required for global installs.".into()
                        } else if manager == "pnpm" {
                            "pnpm global bin directory is unavailable. Run pnpm setup in your terminal and restart CC Switch.".into()
                        } else if manager == "powershell" {
                            "PowerShell is not available.".into()
                        } else if manager == "cmd" {
                            "Command Prompt (CMD) or curl is not available in PATH.".into()
                        } else {
                            format!("{manager} is not available in PATH.")
                        });
                    }
                    if matches!(method, InstallMethod::NpmLegacy | InstallMethod::NpmModern) {
                        let key = if method == InstallMethod::NpmLegacy { "npm-legacy" } else { "npm-modern" };
                        if available.get(key) != Some(&true) {
                            return Err("The selected installation command does not match the detected npm version.".into());
                        }
                    }
                    if manager == "npm" && !available.get("node").copied().unwrap_or(false) {
                        return Err("Node.js is not available in PATH.".into());
                    }
                    if method == InstallMethod::PnpmBuild && available.get("pnpm-build") != Some(&true) {
                        return Err("This installation requires pnpm 10.4 or newer.".into());
                    }
                    #[cfg(target_os = "windows")]
                    let command = match method {
                        InstallMethod::Powershell => {
                            let launcher = resolve_windows_powershell()
                                .ok_or_else(|| "PowerShell is no longer available.".to_string())?;
                            windows_powershell_batch(&command, &launcher)?
                        }
                        InstallMethod::Cmd => {
                            let launcher = resolve_windows_curl()
                                .ok_or_else(|| "curl is no longer available in PATH.".to_string())?;
                            windows_cmd_batch(&command, &launcher)?
                        }
                        _ => {
                            let resolved = resolve_path_default_entry(
                                manager,
                                CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
                            )?
                            .ok_or_else(|| format!("{manager} is no longer available in PATH."))?;
                            windows_manager_batch(&command, manager, &resolved.launcher)?
                        }
                    };
                    run_tool_lifecycle_silently(&command, "tool_install", &progress)
                },
            )
            .await;
    }
    let requested = normalize_requested_tools(&tools);
    if requested.is_empty() {
        return Err("No supported tools selected".to_string());
    }

    if action == "uninstall" {
        if update_plan.is_some() || confirmed_update.is_some() {
            return Err("Uninstall requires only an uninstall plan.".into());
        }
        let plan = uninstall_plan.ok_or("Preview the uninstall plan before confirming.")?;
        if requested.len() != 1 || requested[0] != plan.tool {
            return Err("The uninstall plan does not match the selected tool.".into());
        }
        let progress = ToolLifecycleProgress::from_app(app, &requested);
        let queued = progress.clone();
        return TOOL_LIFECYCLE
            .run_with_queue_notice(
                requested,
                move || queued.queued(),
                move |tools| {
                    progress.running();
                    for tool in tools {
                        let pref = wsl_shell_by_tool
                            .as_ref()
                            .and_then(|prefs| prefs.get(*tool));
                        let removed_preference = plan
                            .wsl_distro
                            .is_none()
                            .then(|| {
                                let launcher = Path::new(&plan.path);
                                let verified_real = launcher
                                    .canonicalize()
                                    .ok()
                                    .filter(|real| real == Path::new(&plan.real_path));
                                crate::settings::cli_installation_policy(tool)
                                    .0
                                    .filter(|saved| {
                                        crate::settings::matches_cli_installation(
                                            saved,
                                            launcher,
                                            verified_real.as_deref(),
                                        )
                                    })
                            })
                            .flatten();
                        tool_uninstall::uninstall(tool, pref, &plan, &progress)?;
                        if let Some(saved) = removed_preference {
                            if let Err(err) =
                                crate::settings::clear_cli_preference_if_unchanged(tool, &saved)
                            {
                                log::warn!("Could not clear CLI preference for {tool}: {err}");
                            }
                        }
                    }
                    Ok(())
                },
            )
            .await;
    }
    let action = ToolLifecycleAction::from_str(&action)?;
    if let Some(plan) = &update_plan {
        if !matches!(action, ToolLifecycleAction::Update)
            || requested.as_slice() != [plan.tool.as_str()]
        {
            return Err("The update plan does not match the selected tool.".into());
        }
        tool_node_requirement::ensure_selected_update_node(plan).await?;
    } else if matches!(action, ToolLifecycleAction::Update) {
        for tool in &requested {
            tool_node_requirement::ensure_update_node(tool).await?;
        }
    }

    if confirmed_update.is_some()
        && (update_plan.is_some()
            || requested.len() != 1
            || !matches!(action, ToolLifecycleAction::Update))
    {
        return Err("Update confirmation must match one requested update.".into());
    }
    let label = match action {
        ToolLifecycleAction::Install => "tool_install",
        ToolLifecycleAction::Update => "tool_update",
    };

    // 排队结束后再探测安装目标，与执行一起持锁，避免读到另一升级的中间状态。
    let progress = ToolLifecycleProgress::from_app(app, &requested);
    let queued = progress.clone();
    let codex = requested.contains(&"codex");
    let result = TOOL_LIFECYCLE
        .run_with_queue_notice(
            requested,
            move || queued.queued(),
            move |tools| {
                progress.running();
                #[cfg(target_os = "windows")]
                let opencode_wsl =
                    if matches!(action, ToolLifecycleAction::Update) && tools == ["opencode"] {
                        wsl_distro_for_tool("opencode")
                    } else {
                        None
                    };
                #[cfg(target_os = "windows")]
                if let Some(distro) = opencode_wsl {
                    if confirmed_update.is_some() || update_plan.is_some() {
                        return Err(
                            "The installation environment changed. Confirm the update again."
                                .into(),
                        );
                    }
                    let pref = wsl_shell_by_tool
                        .as_ref()
                        .and_then(|prefs| prefs.get("opencode"));
                    let process = tool_uninstall::wsl_opencode_update_process(&distro, pref)?;
                    let output = tool_lifecycle_progress::run_with_progress(process, &progress)
                        .map_err(|e| format!("Cannot start the OpenCode WSL update: {e}"))?;
                    return finish_lifecycle_output(&output);
                }
                let command_line = if let Some(plan) = update_plan.as_ref() {
                    checked_tool_update_command(tools[0], plan)?
                } else {
                    build_tool_lifecycle_command(
                        tools,
                        action,
                        wsl_shell_by_tool.as_ref(),
                        confirmed_update.as_deref(),
                    )?
                };
                #[cfg(target_os = "windows")]
                if let Some(plan) = update_plan
                    .as_ref()
                    .filter(|plan| plan.tool == "omp" && plan.source == "curl")
                {
                    // checked_tool_update_command has just revalidated the exact copy.
                    // Direct argv avoids cmd's 8191-character limit and path expansion.
                    let process = omp_native_update_process(
                        Path::new(&plan.path),
                        &crate::config::get_home_dir(),
                        &effective_path_os().unwrap_or_default(),
                    )
                    .ok_or("Cannot construct the selected Oh My Pi update process.")?;
                    let output = tool_lifecycle_progress::run_with_progress(process, &progress)
                        .map_err(|error| format!("Cannot start the Oh My Pi update: {error}"))?;
                    return finish_lifecycle_output(&output);
                }
                run_tool_lifecycle_silently(&command_line, label, &progress)
            },
        )
        .await;
    if codex && result.is_ok() {
        // 模型目录里的 GPT 行按 Codex 自带的列表写：升级后重读一次。
        crate::services::provider::codex_official_models::recheck_bundled_after_upgrade();
    }
    result
}

/// 静默执行工具安装/更新脚本：直接捕获子进程输出并阻塞到命令真正结束，
/// 不再弹出可见终端窗口（与 `launch_terminal_running` 的"开窗即返回"形成对比，
/// 后者仍保留给 provider 切换等需要交互式终端的场景）。
/// 失败时回传 stderr/stdout 末尾若干行，供前端 toast 提示。
/// 不开终端窗口，但每行输出会经 `progress` 推给界面显示。
#[cfg(not(target_os = "windows"))]
pub(crate) fn run_tool_lifecycle_silently(
    command_line: &str,
    _label: &str,
    progress: &ToolLifecycleProgress,
) -> Result<(), String> {
    use std::process::Command;
    // command_line 是 bash 风格脚本（含 `set -e` 与多行命令）；强制用 bash 执行，
    // 避免用户默认 shell 为 fish/zsh 时 `set -e` 等语义不一致。
    let mut cmd = Command::new("bash");
    cmd.arg("-c")
        .arg(command_line)
        // Install/update is a user-global operation. Do not load project-local
        // Yarn delegation or package-manager configuration from an inherited CWD.
        .current_dir(crate::config::get_home_dir());
    // GUI 启动时，安装脚本的 node/npm 子进程也需要登录 shell 的 PATH 和 Vite+ 目录。
    if let Some(login_env) = login_shell_env(None) {
        if let Some(login_path) = login_env.path.as_deref() {
            let inherited = std::env::var("PATH").unwrap_or_default();
            cmd.env("PATH", merge_path_segments(login_path, &inherited));
        }
        apply_login_shell_vars(&mut cmd, &login_env.vars);
    }
    // npm / 官方安装脚本只认 HTTPS_PROXY 这类变量，不读设置里的全局代理。
    crate::services::claude_account::login::apply_global_proxy_env(&mut cmd);
    let output = tool_lifecycle_progress::run_with_progress(cmd, progress)
        .map_err(|e| format!("启动安装进程失败: {e}"))?;
    finish_lifecycle_output(&output)
}
