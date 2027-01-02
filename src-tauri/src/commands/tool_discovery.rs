use super::*;

fn push_unique_path(paths: &mut IndexSet<std::path::PathBuf>, path: std::path::PathBuf) {
    if path.as_os_str().is_empty() {
        return;
    }

    paths.insert(path);
}

fn push_env_single_dir(
    paths: &mut IndexSet<std::path::PathBuf>,
    value: Option<std::ffi::OsString>,
) {
    if let Some(raw) = value {
        push_unique_path(paths, std::path::PathBuf::from(raw));
    }
}

fn extend_from_path_list(
    paths: &mut IndexSet<std::path::PathBuf>,
    value: Option<std::ffi::OsString>,
    suffix: Option<&str>,
) {
    if let Some(raw) = value {
        for p in std::env::split_paths(&raw) {
            let dir = match suffix {
                Some(s) => p.join(s),
                None => p,
            };
            push_unique_path(paths, dir);
        }
    }
}

fn extend_from_cli_path_env(
    paths: &mut IndexSet<std::path::PathBuf>,
    value: Option<std::ffi::OsString>,
) {
    if let Some(raw) = value {
        for p in std::env::split_paths(&raw) {
            if should_skip_cli_path_env_dir(&p) {
                continue;
            }
            push_unique_path(paths, p);
        }
    }
}

fn should_skip_cli_path_env_dir(path: &Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        is_windows_app_execution_alias_dir(path)
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        false
    }
}

#[cfg(target_os = "windows")]
fn is_windows_app_execution_alias_dir(path: &Path) -> bool {
    let normalized = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    normalized
        .trim_end_matches('\\')
        .ends_with("\\microsoft\\windowsapps")
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn push_env_child_dir(
    paths: &mut IndexSet<std::path::PathBuf>,
    value: Option<std::ffi::OsString>,
    child: &str,
) {
    if let Some(raw) = value {
        push_unique_path(paths, std::path::PathBuf::from(raw).join(child));
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn extend_existing_child_search_paths(
    paths: &mut IndexSet<std::path::PathBuf>,
    base: &Path,
    suffix: Option<&str>,
) {
    if !base.exists() {
        return;
    }

    if let Ok(entries) = std::fs::read_dir(base) {
        for entry in entries.flatten() {
            let path = match suffix {
                Some(suffix) => entry.path().join(suffix),
                None => entry.path(),
            };
            if path.exists() {
                push_unique_path(paths, path);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn extend_windows_cli_manager_search_paths(paths: &mut IndexSet<std::path::PathBuf>, home: &Path) {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let user_env = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Environment")
        .ok();
    let machine_env = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment")
        .ok();
    let env_var_os = |name: &str| -> Option<std::ffi::OsString> {
        if let Some(value) = std::env::var_os(name).filter(|value| {
            !value.is_empty() && value.to_str().is_none_or(|s| !s.trim().is_empty())
        }) {
            return Some(value);
        }
        user_env
            .as_ref()
            .and_then(|key| key.get_value::<String, _>(name).ok())
            .or_else(|| {
                machine_env
                    .as_ref()
                    .and_then(|key| key.get_value::<String, _>(name).ok())
            })
            .map(|raw| expand_env_chars(&raw))
            .filter(|value| !value.trim().is_empty())
            .map(std::ffi::OsString::from)
    };

    if let Some(pnpm_home) = env_var_os("PNPM_HOME") {
        let pnpm_home = std::path::PathBuf::from(pnpm_home);
        push_unique_path(paths, pnpm_home.join("bin"));
        push_unique_path(paths, pnpm_home);
    }
    push_env_child_dir(paths, env_var_os("VOLTA_HOME"), "bin");
    push_env_single_dir(paths, env_var_os("NVM_SYMLINK"));
    push_env_child_dir(paths, env_var_os("SCOOP"), "shims");
    push_env_child_dir(paths, env_var_os("SCOOP_GLOBAL"), "shims");

    if let Some(nvm_home) = env_var_os("NVM_HOME") {
        let nvm_home = std::path::PathBuf::from(nvm_home);
        push_unique_path(paths, nvm_home.join(".nodejs"));
        push_unique_path(paths, nvm_home.join(".shim"));
        push_unique_path(paths, nvm_home.clone());
        extend_existing_child_search_paths(paths, &nvm_home, None);
    }

    if let Some(appdata) = dirs::data_dir() {
        let nvm_home = appdata.join("nvm");
        push_unique_path(paths, nvm_home.clone());
        extend_existing_child_search_paths(paths, &nvm_home, None);
    }

    if !home.as_os_str().is_empty() {
        push_unique_path(paths, home.join("scoop").join("shims"));
    }

    if let Some(local_data) = dirs::data_local_dir() {
        let author_nvm = local_data.join("Author Software").join("nvm");
        push_unique_path(paths, author_nvm.join(".nodejs"));
        push_unique_path(paths, author_nvm.join(".shim"));
        let local_pnpm = local_data.join("pnpm");
        push_unique_path(paths, local_pnpm.join("bin"));
        push_unique_path(paths, local_pnpm);
        push_unique_path(paths, local_data.join("Volta").join("bin"));
        push_unique_path(paths, local_data.join("Yarn").join("bin"));
    }

    let program_data = env_var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("C:\\ProgramData"));
    push_unique_path(paths, program_data.join("scoop").join("shims"));
}

const OPENCODE_DESKTOP_GUI_EXES: &[&str] =
    &["opencode-desktop.exe", "opencode.exe", "OpenCode.exe"];

#[cfg(target_os = "windows")]
fn windows_local_data_dirs() -> Vec<PathBuf> {
    let mut dirs_set = IndexSet::new();
    if let Some(local_app_data) =
        manager_directory_env("LOCALAPPDATA").filter(|path| !path.as_os_str().is_empty())
    {
        push_unique_path(&mut dirs_set, local_app_data);
    }
    if let Some(local_data) = dirs::data_local_dir() {
        push_unique_path(&mut dirs_set, local_data);
    }
    dirs_set.into_iter().collect()
}

#[cfg(any(target_os = "windows", test))]
fn opencode_desktop_sidecar_in_dir(dir: &Path) -> Option<PathBuf> {
    let sidecar = dir.join("opencode-cli.exe");
    if sidecar.is_file() {
        return Some(sidecar);
    }
    let bundled_sidecar = dir.join("resources").join("opencode-cli.exe");
    if bundled_sidecar.is_file() {
        return Some(bundled_sidecar);
    }
    None
}

#[cfg(any(target_os = "windows", test))]
fn opencode_desktop_dir_has_sidecar(dir: &Path) -> bool {
    opencode_desktop_sidecar_in_dir(dir).is_some()
}

#[cfg(any(target_os = "windows", test))]
fn opencode_windows_desktop_search_paths(
    local_data_dirs: &[PathBuf],
    program_files: Option<std::ffi::OsString>,
    detected_exe: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut paths = IndexSet::new();
    let program_files = program_files
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    for dir_name in crate::opencode_config::WINDOWS_DESKTOP_DIRS {
        for local_data in local_data_dirs {
            push_unique_path(&mut paths, local_data.join("Programs").join(dir_name));
        }
        if let Some(program_files) = &program_files {
            push_unique_path(&mut paths, program_files.join(dir_name));
        }
    }
    if let Some(dir) = detected_exe
        .as_deref()
        .and_then(Path::parent)
        .filter(|dir| has_opencode_gui_exe(dir) && opencode_desktop_dir_has_sidecar(dir))
    {
        push_unique_path(&mut paths, dir.to_path_buf());
    }
    paths.into_iter().collect()
}

/// OpenCode install.sh 路径优先级（见 https://github.com/anomalyco/opencode README）:
///   $OPENCODE_INSTALL_DIR > $XDG_BIN_DIR > $HOME/bin > $HOME/.opencode/bin
/// 额外扫描 Bun 默认全局安装路径（~/.bun/bin）
/// 和 Go 安装路径（~/go/bin、$GOPATH/*/bin）。
fn extend_opencode_search_paths(paths: &mut ToolSearchPaths, home: &Path) {
    if let Some(dir) = std::env::var_os("OPENCODE_INSTALL_DIR") {
        paths.add_dedicated(dir.into());
    }
    push_env_single_dir(&mut paths.dirs, std::env::var_os("XDG_BIN_DIR"));

    if !home.as_os_str().is_empty() {
        push_unique_path(&mut paths.dirs, home.join("bin"));
        paths.add_dedicated(home.join(".opencode").join("bin"));
        push_unique_path(&mut paths.dirs, home.join(".bun").join("bin"));
        push_unique_path(&mut paths.dirs, home.join("go").join("bin"));
    }

    extend_from_path_list(&mut paths.dirs, std::env::var_os("GOPATH"), Some("bin"));
}

/// Grok's official installer writes the launcher to `$GROK_BIN_DIR` or, by
/// default, `~/.grok/bin`. Keep these ahead of generic npm/Node locations so
/// version probing and anchored updates can see the native distribution even
/// when the GUI process inherited a stale PATH.
fn grok_extra_search_paths(
    home: &Path,
    grok_bin_dir: Option<std::ffi::OsString>,
) -> Vec<std::path::PathBuf> {
    let mut paths = IndexSet::new();
    push_env_single_dir(&mut paths, grok_bin_dir);
    if !home.as_os_str().is_empty() {
        push_unique_path(&mut paths, home.join(".grok").join("bin"));
    }
    paths.into_iter().collect()
}

/// MiniMax Code 官方 installer 的入口：POSIX 在 `<root>/bin/mcode`，Windows 的
/// `mcode.cmd` / `mcode.ps1` 直接放在 `<root>` 下（不在 `bin`）。root 默认
/// `~/.minimax-code`，可由 `MCODE_INSTALL_DIR` 改。installer 只改 shell rc / 用户 PATH，
/// GUI 进程继承的旧 PATH 看不到，所以同 Grok 一样显式排在通用 npm/Node 目录前面。
fn mcode_extra_search_paths(
    home: &Path,
    mcode_install_dir: Option<std::ffi::OsString>,
) -> Vec<std::path::PathBuf> {
    let launcher_dir = |root: std::path::PathBuf| {
        if cfg!(target_os = "windows") {
            root
        } else {
            root.join("bin")
        }
    };
    let mut paths = IndexSet::new();
    if let Some(root) = mcode_install_dir.filter(|value| !value.is_empty()) {
        push_unique_path(&mut paths, launcher_dir(std::path::PathBuf::from(root)));
    }
    if !home.as_os_str().is_empty() {
        push_unique_path(&mut paths, launcher_dir(home.join(".minimax-code")));
    }
    paths.into_iter().collect()
}

/// Step Code 官方 installer 默认目录 `~/.stepcode/bin`（`STEP_INSTALL_DIR` 可覆盖）。
fn step_extra_search_paths(
    home: &Path,
    step_install_dir: Option<std::ffi::OsString>,
) -> Vec<std::path::PathBuf> {
    let mut paths = IndexSet::new();
    push_env_single_dir(&mut paths, step_install_dir);
    if !home.as_os_str().is_empty() {
        push_unique_path(&mut paths, home.join(".stepcode").join("bin"));
    }
    paths.into_iter().collect()
}

/// PATHEXT 里 `.CMD` 是否排在 `.EXE` 之前。未设置或两者都不在时按 Windows 默认
/// （`.EXE` 在前）处理。
#[cfg(any(target_os = "windows", test))]
fn pathext_prefers_cmd_over_exe(pathext: Option<&str>) -> bool {
    let Some(pathext) = pathext else {
        return false;
    };
    let position = |ext: &str| {
        pathext
            .split(';')
            .map(str::trim)
            .position(|entry| entry.eq_ignore_ascii_case(ext))
    };
    match (position(".cmd"), position(".exe")) {
        (Some(cmd), Some(exe)) => cmd < exe,
        (Some(_), None) => true,
        _ => false,
    }
}

/// 同一目录里 `<tool>.cmd` 和 `<tool>.exe` 并存时，命令行敲 `<tool>` 只会按 PATHEXT
/// 顺序命中其中一个，另一个被遮住。返回遮住 `path` 的那个同目录兄弟（没有则 `None`）。
#[cfg(any(target_os = "windows", test))]
fn pathext_shadowing_sibling(path: &Path, pathext: Option<&str>) -> Option<std::path::PathBuf> {
    let ext = path.extension().and_then(|ext| ext.to_str())?;
    let cmd_first = pathext_prefers_cmd_over_exe(pathext);
    let shadowing_ext = if ext.eq_ignore_ascii_case("cmd") && !cmd_first {
        "exe"
    } else if ext.eq_ignore_ascii_case("exe") && cmd_first {
        "cmd"
    } else {
        return None;
    };
    Some(path.with_extension(shadowing_ext)).filter(|sibling| sibling.is_file())
}

/// `path` 是否被同目录的 PATHEXT 兄弟遮住。调用方只对已知是同一处安装多出来的入口用它
/// （Hermes 的 bin 目录里 `hermes.cmd` 与 `hermes.exe` 并存，#8839 / #9931）。
#[cfg(any(target_os = "windows", test))]
fn shadowed_by_pathext_sibling(path: &Path, pathext: Option<&str>) -> bool {
    pathext_shadowing_sibling(path, pathext).is_some()
}

pub(super) fn tool_executable_candidates(tool: &str, dir: &Path) -> Vec<std::path::PathBuf> {
    let tool = super::tool_executable(tool);
    #[cfg(target_os = "windows")]
    {
        let extensionless = dir.join(tool);
        if tool == "omp" && is_tern_owned_omp(&extensionless) {
            return Vec::new();
        }
        let exe = dir.join(format!("{tool}.exe"));
        if tool == "agy" {
            return windows_preferred_tool_executable(tool, &exe)
                .into_iter()
                .collect();
        }
        let mut candidates = vec![dir.join(format!("{tool}.cmd"))];
        if let Some(exe) = windows_preferred_tool_executable(tool, &exe) {
            candidates.push(exe);
        }
        if windows_runnable_sibling_for_extensionless_tool(&extensionless).is_none() {
            candidates.push(extensionless);
        }
        candidates
    }

    #[cfg(not(target_os = "windows"))]
    {
        let candidate = dir.join(tool);
        if is_vscode_copilot_shim_launcher(tool, &candidate)
            || is_foreign_smallstep_formula(tool, &candidate)
        {
            return Vec::new();
        }
        #[cfg(target_os = "linux")]
        if is_linux_opencode_desktop_gui(tool, &candidate, &candidate) {
            return Vec::new();
        }
        vec![candidate]
    }
}

fn extend_mise_node_search_paths(paths: &mut IndexSet<std::path::PathBuf>, home: &Path) {
    if home.as_os_str().is_empty() {
        return;
    }

    let mise_base = home.join(".local").join("share").join("mise");
    push_unique_path(paths, mise_base.join("shims"));

    let node_installs = mise_base.join("installs").join("node");
    if node_installs.exists() {
        if let Ok(entries) = std::fs::read_dir(&node_installs) {
            for entry in entries.flatten() {
                let bin_path = entry.path().join("bin");
                if bin_path.exists() {
                    push_unique_path(paths, bin_path);
                }
            }
        }
    }
}
/// fnm only puts Node on PATH through `fnm env`, which prepends a per-shell
/// `%LOCALAPPDATA%\fnm_multishells\<id>` link to that shell's PATH. Nothing is
/// written to the registry PATH, so a GUI-launched CC Switch sees neither node,
/// npm nor the npm global CLIs (#8484, #6991). `<fnm dir>\aliases\default` is a
/// stable link to the default Node installation; on Windows node.exe, npm.cmd
/// and npm global commands live directly in that directory (no `bin`).
///
/// Mirrors fnm's own base-dir lookup: `FNM_DIR`, then the legacy `~\.fnm`, then
/// `%APPDATA%\fnm`. Callers keep only the directories that exist.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(super) fn fnm_default_alias_dir_candidates(
    fnm_dir: Option<std::ffi::OsString>,
    home: &Path,
    data_dir: Option<std::path::PathBuf>,
) -> Vec<std::path::PathBuf> {
    let mut bases = IndexSet::new();
    if let Some(dir) = fnm_dir.filter(|value| !value.is_empty()) {
        push_unique_path(&mut bases, std::path::PathBuf::from(dir));
    }
    if !home.as_os_str().is_empty() {
        push_unique_path(&mut bases, home.join(".fnm"));
    }
    if let Some(data_dir) = data_dir {
        push_unique_path(&mut bases, data_dir.join("fnm"));
    }
    bases
        .into_iter()
        .map(|base| base.join("aliases").join("default"))
        .collect()
}

/// `extend_from_cli_path_env` consumes an `OsString` via `split_paths`. On
/// Windows this is derived from `effective_path_string`; on other platforms the
/// raw process value is returned unchanged (zero behaviour change).
#[cfg(target_os = "windows")]
pub(super) fn effective_path_os() -> Option<std::ffi::OsString> {
    Some(std::ffi::OsString::from(effective_path_string()))
}

#[cfg(not(target_os = "windows"))]
pub(super) fn effective_path_os() -> Option<std::ffi::OsString> {
    std::env::var_os("PATH")
}

/// Prepend a candidate directory without converting the existing PATH to
/// UTF-8. Unix permits arbitrary non-NUL bytes in environment values; keeping
/// this as an `OsString` ensures one non-Unicode segment cannot discard or
/// corrupt every other interpreter directory needed by an npm/python shim.
#[cfg(not(target_os = "windows"))]
pub(super) fn prepend_search_dir_to_path(
    dir: &Path,
    current_path: &std::ffi::OsStr,
) -> std::ffi::OsString {
    let mut path = dir.as_os_str().to_os_string();
    if !current_path.is_empty() {
        path.push(":");
        path.push(current_path);
    }
    path
}

/// Expand `%VAR%` environment-variable references. The registry `Path` value is
/// `REG_EXPAND_SZ`, and the `String` returned by `winreg` is not auto-expanded.
/// MSI launches can also lose user-defined variables such as `%PNPM_HOME%`.
/// Prefer process overrides, then the user and machine registry values. Registry
/// values may reference other variables; unknown/cyclic references stay literal.
#[cfg(target_os = "windows")]
pub(super) fn expand_env_chars(raw: &str) -> String {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let user = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Environment")
        .ok();
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment")
        .ok();
    expand_env_chars_with_lookup(
        raw,
        &|name| std::env::var(name).ok(),
        &|name| {
            user.as_ref()
                .and_then(|key| key.get_value::<String, _>(name).ok())
                .or_else(|| {
                    machine
                        .as_ref()
                        .and_then(|key| key.get_value::<String, _>(name).ok())
                })
        },
        &mut Vec::new(),
    )
}

#[cfg(target_os = "windows")]
fn expand_env_chars_with_lookup(
    raw: &str,
    process: &impl Fn(&str) -> Option<String>,
    registry: &impl Fn(&str) -> Option<String>,
    expanding: &mut Vec<String>,
) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open) = rest.find('%') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('%') {
            None => {
                out.push('%');
                out.push_str(after);
                rest = "";
                break;
            }
            Some(close) => {
                let name = &after[..close];
                let is_ident =
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                let value = if is_ident {
                    process(name).or_else(|| {
                        // Bound nesting even for an unusually long registry chain.
                        if expanding.len() >= 32
                            || expanding.iter().any(|var| var.eq_ignore_ascii_case(name))
                        {
                            return None;
                        }
                        let raw = registry(name)?;
                        expanding.push(name.to_owned());
                        let value =
                            expand_env_chars_with_lookup(&raw, process, registry, expanding);
                        expanding.pop();
                        Some(value)
                    })
                } else {
                    None
                };
                match value {
                    Some(value) => out.push_str(&value),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[close + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}
/// 构建某工具的候选搜索目录（原生安装优先，PATH 兜底）。
/// 单探兜底 (`scan_cli_version`) 与全量枚举 (`enumerate_tool_installations`) 共用，
/// 确保两条路径看到的是同一组安装位置。
/// 在终端里启动 CLI 时用的可执行文件：按工具搜索路径找，跳过版本管理器的 shim 目录
/// （mise/asdf/scoop 的 shim 可能已失效，例如 `mise ERROR codebuddy is not a valid shim`），
/// 找不到真实安装时再退回 shim。都没有就返回 `None`，由调用方用裸命令名兜底。
pub(crate) fn locate_cli_for_terminal(tool: &str) -> Option<std::path::PathBuf> {
    if tool == "step" {
        return locate_verified_step_binary();
    }
    let mut shim = None;
    for dir in build_tool_search_paths(tool) {
        let in_shims = dir.file_name().is_some_and(|name| name == "shims");
        for candidate in tool_executable_candidates(tool, &dir) {
            if !is_launchable_file(&candidate) {
                continue;
            }
            if !in_shims {
                return Some(candidate);
            }
            shim.get_or_insert(candidate);
        }
    }
    shim
}

/// Step Code prints only a version number. Check its help before trusting a
/// same-named executable for resume, update or removal.
fn is_step_code_binary(path: &Path) -> bool {
    #[cfg(not(target_os = "windows"))]
    if is_foreign_smallstep_formula("step", path) {
        return false;
    }
    if !is_launchable_file(path) {
        return false;
    }
    let dir = path.parent().unwrap_or(Path::new(""));
    let env = host_env_snapshot();
    #[cfg(target_os = "windows")]
    let new_path = {
        let dir = windows_shell_compatible_path(dir);
        merge_path_segments_win(&[&dir.to_string_lossy(), &env.effective_path])
    };
    #[cfg(not(target_os = "windows"))]
    let new_path = prepend_search_dir_to_path(dir, &env.merged_path);
    let Ok(out) = run_probe_command(
        path,
        "--help",
        &new_path,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    ) else {
        return false;
    };
    let help = decode_command_output(&out.stdout);
    out.status.success() && help.contains("step config") && help.contains("--session")
}

fn resolve_verified_step_binary_in(
    search_paths: &[std::path::PathBuf],
) -> Option<std::path::PathBuf> {
    let mut seen = std::collections::HashSet::new();
    for dir in search_paths {
        for candidate in tool_executable_candidates("step", dir) {
            if !is_launchable_file(&candidate) {
                continue;
            }
            let real = std::fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
            if seen.insert(real) && is_step_code_binary(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub(super) fn locate_verified_step_binary() -> Option<std::path::PathBuf> {
    resolve_verified_step_binary_in(&build_tool_search_paths("step"))
}

#[cfg(unix)]
fn is_launchable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    path.metadata()
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_launchable_file(path: &Path) -> bool {
    path.is_file()
}

/// Preserve search order and remember which directories belong to this tool.
/// A shared PATH or package-manager directory can be inaccessible for every CLI.
#[derive(Default)]
pub(super) struct ToolSearchPaths {
    dirs: IndexSet<PathBuf>,
    dedicated: IndexSet<PathBuf>,
}

impl ToolSearchPaths {
    #[cfg(test)]
    pub(super) fn shared(dirs: &[PathBuf]) -> Self {
        Self {
            dirs: dirs.iter().cloned().collect(),
            ..Self::default()
        }
    }

    fn add_dedicated(&mut self, dir: PathBuf) {
        if !dir.as_os_str().is_empty() {
            self.dedicated.insert(dir.clone());
            self.dirs.insert(dir);
        }
    }
}

fn tool_search_paths(tool: &str) -> ToolSearchPaths {
    let mut paths = tool_install_search_paths(tool);
    #[cfg(target_os = "windows")]
    let env = host_env_snapshot();
    #[cfg(target_os = "windows")]
    extend_from_cli_path_env(
        &mut paths.dirs,
        Some(std::ffi::OsString::from(&env.effective_path)),
    );
    #[cfg(not(target_os = "windows"))]
    extend_from_cli_path_env(&mut paths.dirs, effective_path_os());
    for path in super::manager_bin_paths() {
        push_unique_path(&mut paths.dirs, path);
    }
    // `npm prefix -g` 可能没查到（超时、失败），nvm 2.x 的启用版本从它自己的设置里补上。
    #[cfg(target_os = "windows")]
    if let Some(dir) = env.nvm_active_version_dir.as_ref() {
        push_unique_path(&mut paths.dirs, dir.clone());
    }
    paths
}

pub(super) fn build_tool_search_paths(tool: &str) -> Vec<PathBuf> {
    tool_search_paths(tool).dirs.into_iter().collect()
}

/// Paths added by discovery itself, before the user's PATH and manager cache.
fn tool_install_search_paths(tool: &str) -> ToolSearchPaths {
    let home = crate::config::get_home_dir();
    let platform = current_install_platform();

    // 常见的安装路径（原生安装优先）
    // Preserve search priority without scanning all previous paths for every insertion.
    let mut paths = ToolSearchPaths::default();
    if tool == "kimi" {
        if let Some(root) = kimi_install_dir(Some(&home)) {
            paths.add_dedicated(root.join("bin"));
        }
    }
    #[cfg(not(target_os = "windows"))]
    if tool_documents_install_channel(tool, "nix", platform) && !home.as_os_str().is_empty() {
        push_unique_path(&mut paths.dirs, home.join(".nix-profile").join("bin"));
    }
    if tool == "grok" {
        let extra_paths = grok_extra_search_paths(&home, std::env::var_os("GROK_BIN_DIR"));
        for path in extra_paths {
            paths.add_dedicated(path);
        }
    }
    if tool == "mcode" {
        let extra_paths = mcode_extra_search_paths(&home, std::env::var_os("MCODE_INSTALL_DIR"));
        for path in extra_paths {
            paths.add_dedicated(path);
        }
    }
    if tool == "step" {
        for path in step_extra_search_paths(&home, std::env::var_os("STEP_INSTALL_DIR")) {
            paths.add_dedicated(path);
        }
    }
    if matches!(tool, "qoder" | "qodercn") {
        // 官方 installer 把 CLI 放在各版本数据目录的 bin 下，GUI 进程的 PATH 里通常没有
        let edition = if tool == "qodercn" {
            crate::qoder_config::QoderEdition::Cn
        } else {
            crate::qoder_config::QoderEdition::Global
        };
        paths.add_dedicated(crate::qoder_config::data_dir(edition).join("bin"));
    }
    if tool_documents_install_channel(tool, "bun", platform) {
        if let Some(bun_install) =
            manager_directory_env("BUN_INSTALL").filter(|path| path.is_absolute())
        {
            push_unique_path(&mut paths.dirs, bun_install.join("bin"));
        }
        if !home.as_os_str().is_empty() {
            push_unique_path(&mut paths.dirs, home.join(".bun").join("bin"));
        }
    }
    if tool_documents_install_channel(tool, "vite", platform) {
        if let Some(vp_home) = manager_directory_env("VP_HOME").filter(|path| path.is_absolute()) {
            push_unique_path(&mut paths.dirs, vp_home.join("bin"));
        }
        if !home.as_os_str().is_empty() {
            push_unique_path(&mut paths.dirs, home.join(".vite-plus").join("bin"));
        }
    }
    if tool == "pi" {
        if let Some(agent_dir) = std::env::var_os("PI_CODING_AGENT_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
        {
            paths.add_dedicated(agent_dir.join("bin"));
        }
        if !home.as_os_str().is_empty() {
            paths.add_dedicated(home.join(".pi").join("agent").join("bin"));
        }
    }
    if !home.as_os_str().is_empty() {
        // One segment per join: on Windows `join(".local/bin")` keeps the `/`
        // and the Apps page shows `C:\Users\me\.local/bin\claude.exe` (#10454).
        push_unique_path(&mut paths.dirs, home.join(".local").join("bin"));
        push_unique_path(&mut paths.dirs, home.join(".npm-global").join("bin"));
        push_unique_path(&mut paths.dirs, home.join(".yarn").join("bin"));
        let yarn_global = yarn_global_dir();
        if yarn_global.is_absolute() {
            push_unique_path(
                &mut paths.dirs,
                yarn_global.join("node_modules").join(".bin"),
            );
        }
        #[cfg(target_os = "windows")]
        if let Some(local) = manager_directory_env("LOCALAPPDATA") {
            push_unique_path(&mut paths.dirs, local.join("Yarn").join("bin"));
        }
        if let Some(prefix) = manager_directory_env("YARN_PREFIX").filter(|path| path.is_absolute())
        {
            push_unique_path(&mut paths.dirs, prefix.join("bin"));
        }
        push_unique_path(&mut paths.dirs, home.join("n").join("bin"));
        push_unique_path(&mut paths.dirs, home.join(".volta").join("bin"));
        extend_mise_node_search_paths(&mut paths.dirs, &home);
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(pnpm_home) = std::env::var_os("PNPM_HOME").filter(|value| !value.is_empty()) {
            let pnpm_home = std::path::PathBuf::from(pnpm_home);
            push_unique_path(&mut paths.dirs, pnpm_home.join("bin"));
            push_unique_path(&mut paths.dirs, pnpm_home);
        }
    }

    #[cfg(target_os = "macos")]
    {
        if !home.as_os_str().is_empty() {
            let pnpm_home = home.join("Library").join("pnpm");
            push_unique_path(&mut paths.dirs, pnpm_home.join("bin"));
            push_unique_path(&mut paths.dirs, pnpm_home);
        }
        push_unique_path(
            &mut paths.dirs,
            std::path::PathBuf::from("/opt/homebrew/bin"),
        );
        push_unique_path(&mut paths.dirs, std::path::PathBuf::from("/usr/local/bin"));
        if tool == "hermes" {
            let python_base = home.join("Library").join("Python");
            if python_base.exists() {
                if let Ok(entries) = std::fs::read_dir(&python_base) {
                    for entry in entries.flatten() {
                        let bin_path = entry.path().join("bin");
                        if bin_path.exists() {
                            push_unique_path(&mut paths.dirs, bin_path);
                        }
                    }
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        if !home.as_os_str().is_empty() {
            let pnpm_home = home.join(".local/share/pnpm");
            push_unique_path(&mut paths.dirs, pnpm_home.join("bin"));
            push_unique_path(&mut paths.dirs, pnpm_home);
        }
        push_unique_path(&mut paths.dirs, std::path::PathBuf::from("/usr/local/bin"));
        push_unique_path(&mut paths.dirs, std::path::PathBuf::from("/usr/bin"));
    }

    #[cfg(not(target_os = "windows"))]
    if tool == "agy" && !home.as_os_str().is_empty() {
        // The Antigravity desktop app ships `agy` here without adding it to
        // PATH (#10162; the Windows counterpart is #10105).
        paths.add_dedicated(home.join(".gemini").join("bin"));
    }

    #[cfg(target_os = "windows")]
    {
        // Official standalone (non-npm) installer locations — belt-and-suspenders
        // alongside the registry-PATH merge in `effective_path_os`. These
        // installers normally register themselves on the user PATH, but some
        // per-user MSI/MSIX installs do not, and an in-app-update relaunch can
        // drop the user PATH (#6061), so add them explicitly here. Placed ahead
        // of the npm directory so a native install wins over a stale npm shim
        // (#4701).
        let local_data_dirs = windows_local_data_dirs();
        for local_data in &local_data_dirs {
            if tool == "codex" {
                // OpenAI Codex Installer.exe / .msi standalone install location
                // (#6061, #6047).
                paths.add_dedicated(
                    local_data
                        .join("Programs")
                        .join("OpenAI")
                        .join("Codex")
                        .join("bin"),
                );
            }
            if tool == "claude" {
                // `winget install Anthropic.ClaudeCode` / official native
                // installer location (#6278).
                paths.add_dedicated(local_data.join("Programs").join("claude"));
            }
            if tool == "agy" {
                // Antigravity CLI official install.ps1 location.
                paths.add_dedicated(local_data.join("agy").join("bin"));
            }
            if tool == "codebuddy" {
                // CodeBuddy CLI official install.ps1 location.
                paths.add_dedicated(local_data.join("codebuddy").join("bin"));
            }
            if tool == "copilot" {
                // GitHub Copilot CLI official per-user MSI install location (also used by VS Code copilot-shim).
                paths.add_dedicated(local_data.join("GitHubCopilotCLI"));
            }
        }
        if tool == "agy" && !home.as_os_str().is_empty() {
            // The Antigravity desktop installer ships `agy.exe` here without
            // adding it to PATH (#10105).
            paths.add_dedicated(home.join(".gemini").join("bin"));
        }
        if let Some(appdata) = dirs::data_dir() {
            push_unique_path(&mut paths.dirs, appdata.join("npm"));
            if tool == "hermes" {
                let python_base = appdata.join("Python");
                if python_base.exists() {
                    if let Ok(entries) = std::fs::read_dir(&python_base) {
                        for entry in entries.flatten() {
                            let scripts_path = entry.path().join("Scripts");
                            if scripts_path.exists() {
                                push_unique_path(&mut paths.dirs, scripts_path);
                            }
                        }
                    }
                }
            }
        }
        if tool == "hermes" {
            for local_data in &local_data_dirs {
                let programs_python = local_data.join("Programs").join("Python");
                if programs_python.exists() {
                    if let Ok(entries) = std::fs::read_dir(&programs_python) {
                        for entry in entries.flatten() {
                            let scripts_path = entry.path().join("Scripts");
                            if scripts_path.exists() {
                                push_unique_path(&mut paths.dirs, scripts_path);
                            }
                        }
                    }
                }
            }
        }
        push_unique_path(
            &mut paths.dirs,
            std::path::PathBuf::from("C:\\Program Files\\nodejs"),
        );
        extend_windows_cli_manager_search_paths(&mut paths.dirs, &home);
        if tool_documents_install_channel(tool, "winget", "windows") {
            for local_data in &local_data_dirs {
                push_unique_path(
                    &mut paths.dirs,
                    local_data.join("Microsoft").join("WinGet").join("Links"),
                );
            }
        }
        if tool_documents_install_channel(tool, "choco", "windows") {
            push_env_child_dir(
                &mut paths.dirs,
                std::env::var_os("ChocolateyInstall"),
                "bin",
            );
            let program_data = std::env::var_os("ProgramData")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from("C:\\ProgramData"));
            push_unique_path(&mut paths.dirs, program_data.join("chocolatey").join("bin"));
        }
    }

    let fnm_base = home.join(".local").join("state").join("fnm_multishells");
    if fnm_base.exists() {
        if let Ok(entries) = std::fs::read_dir(&fnm_base) {
            for entry in entries.flatten() {
                let bin_path = entry.path().join("bin");
                if bin_path.exists() {
                    push_unique_path(&mut paths.dirs, bin_path);
                }
            }
        }
    }

    let nvm_base = home.join(".nvm").join("versions").join("node");
    if nvm_base.exists() {
        if let Ok(entries) = std::fs::read_dir(&nvm_base) {
            for entry in entries.flatten() {
                let bin_path = entry.path().join("bin");
                if bin_path.exists() {
                    push_unique_path(&mut paths.dirs, bin_path);
                }
            }
        }
    }

    if tool == "opencode" {
        extend_opencode_search_paths(&mut paths, &home);

        #[cfg(target_os = "windows")]
        {
            let detected_exe = crate::opencode_config::detect_windows_desktop().map(|(exe, _)| exe);
            for path in opencode_windows_desktop_search_paths(
                &windows_local_data_dirs(),
                std::env::var_os("ProgramFiles"),
                detected_exe,
            ) {
                paths.add_dedicated(path);
            }
        }
    }

    paths
}

#[cfg(target_os = "windows")]
fn is_windows_command_script(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
        .unwrap_or(false)
}
#[cfg(target_os = "windows")]
fn windows_runnable_sibling_for_extensionless_tool(path: &Path) -> Option<std::path::PathBuf> {
    if path.extension().is_some() {
        return None;
    }

    ["cmd", "exe"]
        .iter()
        .map(|ext| path.with_extension(ext))
        .find(|candidate| candidate.is_file())
}

/// Pi ships via npm and its managed installer (both using `.cmd`/script launchers on Windows),
/// while PyPI has an unrelated Python 2 package also named `pi` whose console script lands in
/// a Python `Scripts` dir as `pi.exe`. That file is never the Pi coding agent: probing it
/// reports a Python traceback as "installed but broken", and uninstall would target it (#9267).
/// Only pip's own layout is matched (`<tool>.exe` directly inside a `Scripts` dir); npm writes
/// `.cmd` shims, so a custom npm prefix under some `Scripts` folder is left alone.
#[cfg(any(target_os = "windows", test))]
fn is_foreign_pip_launcher(tool: &str, path: &Path) -> bool {
    tool == "pi"
        && path
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase()
            .ends_with(&format!("/scripts/{tool}.exe"))
}

/// VS Code's `bin\copilot-shim\copilot.exe` is a placeholder that only prints
/// "GitHub Copilot CLI was not found" when the real CLI is missing. It sits on PATH under
/// the tool's own name but is never the CLI, so probing it reports "installed but broken"
/// instead of "not installed". Matched by its directory, which covers `.exe` and `.cmd`.
fn is_vscode_copilot_shim(tool: &str, path: &Path) -> bool {
    tool == "copilot"
        && path
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase()
            .contains("/copilot-shim/")
}

/// On Linux the VS Code package links `/usr/bin/copilot` to its
/// `bin/copilot-shim/copilot` placeholder (#10228), so the launcher path alone does not
/// show it: follow the link and match the target as well.
#[cfg(not(target_os = "windows"))]
fn is_vscode_copilot_shim_launcher(tool: &str, path: &Path) -> bool {
    tool == "copilot"
        && (is_vscode_copilot_shim(tool, path)
            || std::fs::canonicalize(path).is_ok_and(|real| is_vscode_copilot_shim(tool, &real)))
}

/// Tern owns its managed OMP executable; it is not a standalone installation for CC Switch.
/// The managed installer writes `<root>/manager.json` and places OMP under `<root>/bin`.
/// Bundled OMP is recognized only inside a Tern app bundle, not a shared `bin`/`shims` folder.
#[cfg(windows)]
fn is_tern_owned_omp(path: &Path) -> bool {
    let compatible = windows_shell_compatible_path(path);
    let is_under = |root: &Path| {
        let root = windows_shell_compatible_path(root);
        compatible
            .ancestors()
            .any(|parent| parent.as_os_str().eq_ignore_ascii_case(root.as_os_str()))
    };

    [dirs::data_local_dir(), dirs::data_dir()]
        .into_iter()
        .flatten()
        .any(|data| is_under(&data.join("Tern")))
        || compatible.ancestors().skip(1).any(|root| {
            std::fs::read(root.join("manager.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .and_then(|manifest| manifest.get("manager")?.as_str().map(str::to_owned))
                .is_some_and(|manager| manager.eq_ignore_ascii_case("tern"))
        })
        || compatible.ancestors().skip(1).any(|root| {
            root.join("tern.exe").is_file()
                && root.join("tern.com").is_file()
                && root.join("resources").join("app.asar").is_file()
        })
}

/// Homebrew's `step` formula is Smallstep CLI (`smallstep/cli`), not Step Code.
#[cfg(not(target_os = "windows"))]
fn is_foreign_smallstep_formula(tool: &str, path: &Path) -> bool {
    let is_cellar = |p: &Path| {
        p.to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase()
            .contains("/cellar/step/")
    };
    tool == "step" && (is_cellar(path) || std::fs::canonicalize(path).is_ok_and(|r| is_cellar(&r)))
}

/// OpenCode Desktop has shipped both root-level and Electron `resources/` CLI sidecars.
/// Some Electron releases omitted the sidecar; `resources/app.asar` still identifies the
/// Desktop bundle, so skip its GUI instead of probing `opencode.exe` with `--version`.
/// A standalone OpenCode CLI install remains valid when no Desktop marker is present.
/// Also skips launchers that only share the tool's name (`is_foreign_pip_launcher`).
#[cfg(target_os = "windows")]
fn windows_preferred_tool_executable(tool: &str, path: &Path) -> Option<std::path::PathBuf> {
    if tool == "agy"
        && path
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    if is_foreign_pip_launcher(tool, path)
        || is_vscode_copilot_shim(tool, path)
        || (tool == "omp" && is_tern_owned_omp(path))
    {
        return None;
    }
    if tool == "opencode" {
        let file_name = path.file_name().and_then(|name| name.to_str());
        let is_legacy_gui_name =
            file_name.is_some_and(|name| name.eq_ignore_ascii_case("opencode.exe"));
        let is_v26_gui_name =
            file_name.is_some_and(|name| name.eq_ignore_ascii_case("opencode-desktop.exe"));
        if is_legacy_gui_name || is_v26_gui_name {
            if let Some(parent) = path.parent() {
                if has_opencode_gui_exe(parent) {
                    if let Some(sidecar) = opencode_desktop_sidecar_in_dir(parent) {
                        return Some(sidecar);
                    }
                }
                if is_v26_gui_name || parent.join("resources").join("app.asar").is_file() {
                    return None;
                }
            }
        }
    }

    Some(
        windows_runnable_sibling_for_extensionless_tool(path).unwrap_or_else(|| path.to_path_buf()),
    )
}

/// `where` 在同一目录里按文件名顺序列出（`hermes.cmd` 排在 `hermes.exe` 前），不按
/// PATHEXT；命令行实际执行的是 PATHEXT 靠前的那个，所以先换成遮住它的同目录兄弟，
/// 兄弟不可探测时再退回 `where` 给的这一行（#9931）。
#[cfg(all(target_os = "windows", test))]
fn windows_preferred_path_default(
    tool: &str,
    raw: &str,
    pathext: Option<&str>,
) -> Option<std::path::PathBuf> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            !is_windows_app_execution_alias_dir(Path::new(line).parent().unwrap_or(Path::new("")))
        })
        .find_map(|line| {
            let path = Path::new(line);
            pathext_shadowing_sibling(path, pathext)
                .and_then(|sibling| windows_preferred_tool_executable(tool, &sibling))
                .or_else(|| windows_preferred_tool_executable(tool, path))
        })
}

#[cfg(target_os = "windows")]
fn path_contains_node_exe(path_str: &str) -> bool {
    std::env::split_paths(path_str).any(|dir| dir.join("node.exe").is_file())
}

#[cfg(target_os = "windows")]
fn log_windows_version_probe_failure(
    tool: &str,
    tool_path: &Path,
    status: Option<std::process::ExitStatus>,
    probe_path: &str,
    detail: &str,
) {
    let has_node = path_contains_node_exe(probe_path);
    let rg = crate::windows_launch_guard::is_redirection_trust_enforced();
    let code = status.and_then(|s| s.code());
    log::warn!(
        "[tool-probe] Windows version probe failed: tool={tool}, path={}, exit_code={code:?}, node_on_path={has_node}, redirection_guard={rg}, detail={detail}",
        windows_shell_compatible_path(tool_path).display()
    );
}

#[cfg(target_os = "windows")]
pub(super) fn build_windows_tool_command(
    tool_path: &Path,
    args: &[&str],
    new_path: &str,
) -> std::process::Command {
    use std::process::Command;

    if is_windows_command_script(tool_path) {
        // `resolve_path_default` returns a canonical path so callers can
        // compare installation identities. Canonical Windows paths carry a
        // `\\?\` prefix, which `cmd /C call` rejects for batch files. Normalize
        // only at this shell boundary and keep the canonical identity intact
        // everywhere else.
        let shell_path = windows_shell_compatible_path(tool_path);
        let path = shell_path.to_string_lossy();
        let args = args
            .iter()
            .map(|arg| windows_cmd_double_quote_arg(arg))
            .collect::<Vec<_>>()
            .join(" ");
        let command = format!(
            "call {}{}",
            win_quote_path_for_batch(&path),
            if args.is_empty() {
                String::new()
            } else {
                format!(" {args}")
            }
        );
        let system_dir = PathBuf::from(
            std::env::var_os("SystemRoot")
                .unwrap_or_else(|| std::ffi::OsString::from(r"C:\Windows")),
        )
        .join("System32");
        let mut cmd = Command::new(system_dir.join("cmd.exe"));
        cmd.args(["/D", "/S", "/C"])
            .raw_arg(&command)
            .env("PATH", new_path)
            .creation_flags(CREATE_NO_WINDOW);
        return cmd;
    }

    let mut cmd = Command::new(tool_path);
    cmd.args(args)
        .env("PATH", new_path)
        .creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(all(target_os = "windows", test))]
fn run_windows_tool_version_command(
    tool_path: &Path,
    new_path: &str,
) -> std::io::Result<std::process::Output> {
    build_windows_tool_command(tool_path, &["--version"], new_path).output()
}

fn format_probe_launch_error(path: &Path, error: String) -> String {
    if error.starts_with("Command timed out") {
        error
    } else {
        format!("failed to launch {}: {error}", path.display())
    }
}

/// Probe the version of the PATH-default entry on Windows. Uses
/// `resolve_path_default` (which merges the registry PATH and filters out
/// App Execution Aliases) to get the executable the user actually runs, then
/// runs `--version` on it. Consumed by `get_single_tool_version_impl` before
/// the directory scan, so the displayed version matches what `tool` resolves
/// to in a terminal (#4701).
///
/// Returns `NotFound` when no entry is resolved on PATH, or the resolved entry
/// fails to launch (the caller falls back to `scan_cli_version` over the
/// hardcoded/registry dirs, which still reports it as broken when nothing else
/// runs); `FoundButFailed` when an entry ran but no version came out of it —
/// it exited non-zero or printed nothing (installed but not runnable).
/// That is reported as-is without falling back, so an old
/// install elsewhere cannot mask a broken default.
#[cfg(target_os = "windows")]
pub(super) fn probe_path_default_version_with_location(
    tool: &str,
) -> (ShellProbe, Option<ResolvedPathDefault>) {
    let entry = match resolve_path_default_entry(
        tool,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    ) {
        Ok(Some(entry)) => entry,
        Ok(None) => return (ShellProbe::NotFound(NOT_INSTALLED.to_string()), None),
        Err(error) => return (ShellProbe::Failed(error), None),
    };
    let current_path = host_env_snapshot().effective_path.clone();
    let dir = windows_shell_compatible_path(entry.real.parent().unwrap_or(Path::new("")));
    let probe_path = merge_path_segments_win(&[&dir.to_string_lossy(), &current_path]);
    match run_probe_version_command(
        &entry.real,
        &probe_path,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    ) {
        Ok(out) => {
            let stdout = decode_command_output(&out.stdout).trim().to_string();
            let stderr = decode_command_output(&out.stderr).trim().to_string();
            if out.status.success() {
                let raw = if stdout.is_empty() { &stderr } else { &stdout };
                if raw.is_empty() {
                    let detail = silent_version_probe_detail(out.status);
                    log_windows_version_probe_failure(
                        tool,
                        &entry.real,
                        Some(out.status),
                        &current_path,
                        &detail,
                    );
                    (ShellProbe::FoundButFailed(detail), Some(entry))
                } else if is_foreign_tool_version_output(tool, raw) {
                    (ShellProbe::NotFound(NOT_INSTALLED.to_string()), None)
                } else {
                    match parse_tool_version_output(tool, &stdout, &stderr) {
                        Some(version) => (ShellProbe::Found(version), Some(entry)),
                        None => {
                            let detail = "Cannot verify the reported OpenCode version.".to_string();
                            log_windows_version_probe_failure(
                                tool,
                                &entry.real,
                                Some(out.status),
                                &current_path,
                                &detail,
                            );
                            (ShellProbe::FoundButFailed(detail), Some(entry))
                        }
                    }
                }
            } else {
                let err = if stderr.is_empty() { stdout } else { stderr };
                if is_foreign_tool_version_output(tool, &err) {
                    return (ShellProbe::NotFound(NOT_INSTALLED.to_string()), None);
                }
                let detail = if err.is_empty() {
                    silent_version_probe_detail(out.status)
                } else {
                    version_probe_error(&err)
                };
                log_windows_version_probe_failure(
                    tool,
                    &entry.real,
                    Some(out.status),
                    &current_path,
                    &detail,
                );
                (ShellProbe::FoundButFailed(detail), Some(entry))
            }
        }
        // 超时说明默认入口已找到但挂死，直接按 FoundButFailed 上报，避免回退到目录扫描
        // 再对同一挂死程序白等 10s；其它启动失败（如无扩展名 sh shim 排在最前）仍交给
        // 目录扫描判断。
        Err(error) if error.starts_with("Command timed out") => {
            log_windows_version_probe_failure(tool, &entry.real, None, &current_path, &error);
            (ShellProbe::FoundButFailed(error), Some(entry))
        }
        Err(error) => (
            ShellProbe::Failed(format_probe_launch_error(&entry.real, error)),
            None,
        ),
    }
}

// A failed metadata lookup is not evidence that a tool is absent (#8362).
// In particular, Windows error 448 can reject a parent junction before the
// executable is opened. Keep the path and OS error for the UI and native log.
fn tool_path_is_file(path: &Path) -> Result<bool, String> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if path_is_missing(&error) => Ok(false),
        Err(error) => Err(format!("Failed to inspect {}: {error}", path.display())),
    }
}

fn path_is_missing(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

fn log_tool_discovery_error(tool: &str, error: &str) {
    log::warn!(
        "[tool-discovery] pid={} tool={tool}: {error}",
        std::process::id()
    );
}

/// 扫描常见路径查找 CLI（PATH 主命令未命中时的兜底单探），同时返回命中的入口位置。
pub(super) fn scan_cli_version_with_location(
    tool: &str,
) -> (ShellProbe, Option<ResolvedPathDefault>) {
    scan_cli_version_in_with_location(tool, &tool_search_paths(tool))
}

#[cfg(test)]
pub(super) fn scan_cli_version_in(tool: &str, search_paths: &ToolSearchPaths) -> ShellProbe {
    scan_cli_version_in_with_location(tool, search_paths).0
}

pub(super) fn scan_cli_version_in_with_location(
    tool: &str,
    search_paths: &ToolSearchPaths,
) -> (ShellProbe, Option<ResolvedPathDefault>) {
    let env = host_env_snapshot();
    #[cfg(target_os = "windows")]
    let current_path = env.effective_path.clone();
    #[cfg(not(target_os = "windows"))]
    let current_path = env.merged_path.clone();

    // 记录"可执行文件存在、但 `--version` 非零退出"时的首个诊断信息。
    // 典型场景：工具已安装但当前环境跑不起来（如 openclaw 要求 Node v22.19+）。
    // 这类信息比笼统的 "not installed" 有用得多，循环结束未探到版本时回传。
    let mut exec_diagnostic: Option<(String, ResolvedPathDefault)> = None;
    // 文件在、却启动失败或没有任何输出时的首个诊断。没有更具体的报错时才用它：
    // 文件在就不算没装（安装位置列表也会列出它）。
    let mut silent_diagnostic: Option<(String, ResolvedPathDefault)> = None;
    let mut discovery_error = None;
    let deadline = CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT));

    for path in &search_paths.dirs {
        #[cfg(target_os = "windows")]
        let new_path = {
            let dir = windows_shell_compatible_path(path);
            merge_path_segments_win(&[&dir.to_string_lossy(), &current_path])
        };

        #[cfg(not(target_os = "windows"))]
        let new_path = prepend_search_dir_to_path(path, &current_path);

        for tool_path in tool_executable_candidates(tool, path) {
            // 只认文件：与工具同名的目录不是安装，否则启动失败会被当成「装了跑不起来」
            match tool_path_is_file(&tool_path) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    if search_paths.dedicated.contains(path) {
                        discovery_error.get_or_insert(error);
                    }
                    continue;
                }
            }
            if tool == "step" && !is_step_code_binary(&tool_path) {
                continue;
            }

            let resolved_entry = || ResolvedPathDefault {
                launcher: tool_path.clone(),
                real: std::fs::canonicalize(&tool_path).unwrap_or_else(|_| tool_path.clone()),
            };

            let out = match run_probe_version_command(&tool_path, &new_path, deadline) {
                Ok(out) => out,
                Err(e) => {
                    silent_diagnostic.get_or_insert_with(|| {
                        (format_probe_launch_error(&tool_path, e), resolved_entry())
                    });
                    continue;
                }
            };
            let stdout = decode_command_output(&out.stdout).trim().to_string();
            let stderr = decode_command_output(&out.stderr).trim().to_string();
            if out.status.success() {
                let raw = if stdout.is_empty() { &stderr } else { &stdout };
                if !raw.is_empty() {
                    if is_foreign_tool_version_output(tool, raw) {
                        continue;
                    }
                    let probe = parse_tool_version_output(tool, &stdout, &stderr)
                        .map(ShellProbe::Found)
                        .unwrap_or_else(|| {
                            ShellProbe::FoundButFailed(
                                "Cannot verify the reported OpenCode version.".into(),
                            )
                        });
                    return (probe, Some(resolved_entry()));
                }
                silent_diagnostic.get_or_insert_with(|| {
                    (silent_version_probe_detail(out.status), resolved_entry())
                });
            } else {
                let detail = if stderr.is_empty() { stdout } else { stderr };
                let detail = detail.trim();
                if is_foreign_tool_version_output(tool, detail) {
                    continue;
                }
                if detail.is_empty() {
                    silent_diagnostic.get_or_insert_with(|| {
                        (silent_version_probe_detail(out.status), resolved_entry())
                    });
                } else if exec_diagnostic.is_none() {
                    exec_diagnostic = Some((version_probe_error(detail), resolved_entry()));
                }
            }
        }
    }

    // 执行诊断说明文件存在但跑不起来；路径访问失败则仍未知，不能视作未安装。
    match exec_diagnostic.or(silent_diagnostic) {
        Some((detail, entry)) => (ShellProbe::FoundButFailed(detail), Some(entry)),
        None => match discovery_error {
            Some(error) => {
                log_tool_discovery_error(tool, &error);
                (ShellProbe::Failed(error), None)
            }
            None => (ShellProbe::NotFound(NOT_INSTALLED.to_string()), None),
        },
    }
}

/// 单个工具在系统中的一处安装，用于"多处安装互相打架"的冲突诊断。
/// 字段保持 snake_case（与 `ToolVersion` 一致），前端按同名字段读取。
#[derive(Debug, serde::Serialize)]
pub struct ToolInstallation {
    /// 候选入口路径（用户实际在 PATH 里看到/输入的那个，未解析软链）。
    pub(super) path: String,
    /// `--version` 成功时解析出的版本号。
    pub(super) version: Option<String>,
    /// `--version` 是否 exit 0（装了且能在当前环境跑起来）。
    pub(super) runnable: bool,
    /// 跑不起来时的诊断信息末尾若干行。
    pub(super) error: Option<String>,
    /// `--version` 真的跑完并以非 0 退出（命令自己报错）。超时被击杀、启动失败都不算：
    /// 那只说明这次没探到，不能证明装坏了。Codex 的卸载重装自愈只认这个信号——误判
    /// 健康的一处为损坏、重装又失败时，旧版已被卸掉，用户看到「未安装」。
    #[serde(skip)]
    pub(super) exited_with_error: bool,
    /// 由路径前缀推断的安装来源（nvm/homebrew/...），驱动 UI 徽章。
    pub(super) source: String,
    /// 是否为 PATH 解析到的那处（= 命令行默认，也是升级会作用的目标）。
    pub(super) is_path_default: bool,
    /// canonicalize 解析后的真身路径(brew 形如 `Cellar/<formula>/...`、claude 原生形如
    /// `~/.local/share/claude/versions/...`),用于 `anchored_command_from_paths` 的真身
    /// 判定。`enumerate_tool_installations` 已经为去重算过一次,这里复用避免上游
    /// `installs_anchored_command` 再 canonicalize 一遍——消除冗余 syscall + 闭合
    /// "enumerate 与 anchor 看到同一真身"的一致性边界(否则两次 canonicalize 之间
    /// symlink 被换会让锚定指向不同真身)。前端用它将解析到的别名匹配到同一安装。
    #[serde(rename = "real_path", serialize_with = "serialize_installation_path")]
    pub(super) real: std::path::PathBuf,
}

fn serialize_installation_path<S>(path: &Path, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(&path.to_string_lossy())
}

/// 由可执行文件路径前缀推断安装来源。纯字符串匹配、无副作用。
/// 顺序敏感：Homebrew 的 Cellar / Caskroom 真身要先于通用规则命中。
/// Verify the selected launcher is Volta's shim, including copied Windows
/// shims. A sibling manager or directory name alone does not establish ownership.
pub(super) fn verified_volta_manager(launcher: &Path) -> Option<PathBuf> {
    let bin = launcher.parent()?;
    if !bin.file_name()?.to_str()?.eq_ignore_ascii_case("bin") {
        return None;
    }
    #[cfg(target_os = "windows")]
    let names = ("volta.exe", "volta-shim.exe");
    #[cfg(not(target_os = "windows"))]
    let names = ("volta", "volta-shim");
    if !launcher.is_file() {
        return None;
    }
    let real = std::fs::canonicalize(launcher).ok()?;
    let mut manager_dirs = vec![bin.to_path_buf()];
    if real.file_name()?.to_str()?.eq_ignore_ascii_case(names.1) {
        manager_dirs.push(real.parent()?.to_path_buf());
    }
    // Windows installs the manager/shim template separately from the user shims.
    #[cfg(target_os = "windows")]
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        manager_dirs.push(PathBuf::from(program_files).join("Volta"));
    }
    let matching_manager = |dir: PathBuf| {
        let manager = dir.join(names.0);
        let shim = dir.join(names.1);
        if !manager.is_file() || !shim.is_file() {
            return None;
        }
        let same_target = std::fs::canonicalize(&shim).ok().as_ref() == Some(&real);
        (same_target || same_bounded_shim_contents(launcher, &shim)).then_some(manager)
    };
    if let Some(manager) = manager_dirs.into_iter().find_map(&matching_manager) {
        return Some(manager);
    }
    if let Some(path) = effective_path_os() {
        if let Some(manager) = std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .find_map(&matching_manager)
        {
            return Some(manager);
        }
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(path) = cached_login_shell_path() {
        return std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .find_map(matching_manager);
    }
    None
}

/// Match the process/login-shell configuration used by version probes. Pin it
/// in update commands so a later shell-config edit cannot change the store.
pub(super) fn effective_volta_home() -> Option<PathBuf> {
    let absolute = |value: std::ffi::OsString| {
        let path = PathBuf::from(value);
        path.is_absolute().then_some(path)
    };
    if let Some(value) = std::env::var_os("VOLTA_HOME") {
        return absolute(value);
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(value) = host_env_snapshot()
            .login_shell
            .as_ref()
            .and_then(|env| env.volta_home.as_ref())
        {
            return absolute(value.clone());
        }
        let root = dirs::home_dir()?.join(".volta");
        root.is_absolute().then_some(root)
    }
    #[cfg(target_os = "windows")]
    {
        let root = std::env::var_os("LOCALAPPDATA")
            .and_then(absolute)
            .or_else(dirs::data_local_dir)?
            .join("Volta");
        root.is_absolute().then_some(root)
    }
}

fn same_bounded_shim_contents(launcher: &Path, shim: &Path) -> bool {
    use std::io::Read;
    const LIMIT: u64 = 32 * 1024 * 1024;
    let compare = || -> Option<bool> {
        let mut a = std::fs::File::open(launcher).ok()?;
        let mut b = std::fs::File::open(shim).ok()?;
        let size = a.metadata().ok()?.len();
        if size == 0 || size > LIMIT || b.metadata().ok()?.len() != size {
            return Some(false);
        }
        let mut left = [0u8; 8192];
        let mut right = [0u8; 8192];
        let mut remaining = size;
        while remaining > 0 {
            let count = remaining.min(left.len() as u64) as usize;
            a.read_exact(&mut left[..count]).ok()?;
            b.read_exact(&mut right[..count]).ok()?;
            if left[..count] != right[..count] {
                return Some(false);
            }
            remaining -= count as u64;
        }
        Some(true)
    };
    compare().unwrap_or(false)
}

fn has_nvm_version_segment(path: &str) -> bool {
    path.match_indices("/nvm/v")
        .any(|(idx, _)| path.as_bytes().get(idx + 6).is_some_and(u8::is_ascii_digit))
}

pub(super) fn infer_install_source(path: &Path) -> &'static str {
    let s = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if s.contains("/.nvm/") || s.contains("/appdata/roaming/nvm/") || has_nvm_version_segment(&s) {
        "nvm"
    } else if s.contains("/homebrew/") || s.contains("/cellar/") || s.contains("/caskroom/") {
        "homebrew"
    // `.volta` 是 macOS/Linux 默认安装(`~/.volta/bin`),`/volta/` 兜底覆盖
    // Windows 的 `%LOCALAPPDATA%\Volta\bin` / `%VOLTA_HOME%\bin`(无前导点)。
    } else if s.contains("/.volta/") || s.contains("/volta/") {
        "volta"
    } else if s.contains("fnm_multishells") {
        "fnm"
    } else if s.contains("/mise/") {
        "mise"
    } else if s.contains("/.bun/") {
        "bun"
    // pnpm 全局包目录: macOS 一般 `~/.local/share/pnpm`(已 normalize 到 `/pnpm/`)
    // 与 Windows `%LOCALAPPDATA%\pnpm` / `%PNPM_HOME%` 都命中 `/pnpm/`。
    } else if s.contains("/pnpm/") {
        "pnpm"
    } else if s.contains("/scoop/") {
        "scoop"
    } else if s.contains("/microsoft/winget/packages/") || s.contains("/microsoft/winget/links/") {
        "winget"
    } else if s.contains("/chocolatey/bin/") || s.contains("/chocolatey/lib/") {
        "choco"
    } else if s.contains("/nix/store/") || s.contains("/.nix-profile/") {
        "nix"
    } else if s.contains("/library/python")
        || s.contains("/scripts/")
        || s.contains("/site-packages/")
    {
        "pip"
    } else {
        "system"
    }
}

/// mise keeps one directory per tool version. Its npm backend fills that directory with
/// a regular npm global layout (`mise/installs/npm-deepseek-ai-dsh/0.3.0/lib/node_modules`),
/// but mise owns it: npm would swap the files of a version mise still lists as installed
/// (#11194). Only Node's own directory holds packages the user installed with npm.
pub(super) fn is_mise_tool_dir(path: &str) -> bool {
    let path = path.replace('\\', "/").to_ascii_lowercase();
    path.split_once("/mise/installs/")
        .and_then(|(_, rest)| rest.split_once('/'))
        .is_some_and(|(tool, _)| tool != "node" && !tool.starts_with("node-"))
}

pub(super) fn npm_package_candidates(tool: &str) -> impl Iterator<Item = &'static str> {
    tool_spec(tool)
        .npm_package
        .into_iter()
        .chain((tool == "opencode").then_some(OPENCODE_V2_NPM_PACKAGE))
        .chain((tool == "kimi").then_some(KIMI_V2_NPM_PACKAGE))
}

/// Verify global npm ownership against the expected package manifest and target.
pub(super) fn npm_global_package(
    tool: &str,
    launcher: &Path,
    real: &Path,
    windows: bool,
) -> Option<(PathBuf, serde_json::Value)> {
    let bin = launcher.parent()?;
    // A local node_modules/.bin entry is never a global npm launcher. Pi's
    // managed releases use precisely that layout, even though they contain npm metadata.
    let prefix = if windows {
        if bin.file_name().is_some_and(|name| name == ".bin") {
            return None;
        }
        bin
    } else {
        if bin.file_name()? != "bin" {
            return None;
        }
        bin.parent()?
    };
    let modules = prefix.join(if windows {
        "node_modules"
    } else {
        "lib/node_modules"
    });
    let shim = (windows
        && std::fs::metadata(launcher).is_ok_and(|file| file.is_file() && file.len() <= 32 * 1024)
        && !is_native_executable(launcher))
    .then(|| std::fs::read_to_string(launcher).ok())
    .flatten()
    .map(|script| script.replace('\\', "/").to_ascii_lowercase());
    let mut owners = npm_package_candidates(tool).filter_map(|package| {
        let package_dir = std::fs::canonicalize(modules.join(package)).ok()?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(package_dir.join("package.json")).ok()?).ok()?;
        let pkg_lower = package.to_ascii_lowercase();
        let owns_launcher = real.starts_with(&package_dir)
            || shim
                .as_ref()
                .is_some_and(|script| script.contains(&format!("node_modules/{pkg_lower}/")));
        (owns_launcher && manifest.get("name")?.as_str() == Some(package)).then_some(manifest)
    });
    let manifest = owners.next()?;
    owners
        .next()
        .is_none()
        .then(|| (prefix.to_path_buf(), manifest))
}

pub(super) fn global_node_package_manifest(
    tool: &str,
    launcher: &Path,
    real: &Path,
) -> Option<serde_json::Value> {
    npm_global_package(tool, launcher, real, cfg!(target_os = "windows"))
        .map(|(_, manifest)| manifest)
        .or_else(|| alternate_global_manifest(tool, launcher, real).map(|(_, manifest)| manifest))
}

pub(super) fn global_node_package_version(
    tool: &str,
    launcher: &Path,
    real: &Path,
) -> Option<String> {
    let manifest = global_node_package_manifest(tool, launcher, real)?;
    let version = manifest.get("version")?.as_str()?;
    (!version.is_empty()).then(|| version.to_owned())
}

pub(super) fn desktop_managed_codex_cli(tool: &str, real: &Path) -> bool {
    if tool != "codex" {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        crate::codex_config::codex_macos_desktop_for_cli(real).is_some()
    }
    #[cfg(target_os = "windows")]
    {
        // The desktop app lays out bundled CLI binaries by version in this directory.
        let Some(root) = std::env::var_os("LOCALAPPDATA") else {
            return false;
        };
        let directory = PathBuf::from(root).join("OpenAI").join("Codex").join("bin");
        let directory = std::fs::canonicalize(&directory).unwrap_or(directory);
        real.strip_prefix(directory).is_ok_and(|relative| {
            relative.components().count() == 2
                && relative
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("codex.exe"))
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = real;
        false
    }
}

pub(super) fn desktop_managed_agy_cli(tool: &str, launcher: &Path, real: &Path) -> bool {
    if tool != "agy" {
        return false;
    }
    let bin_name = if cfg!(target_os = "windows") {
        "agy.exe"
    } else {
        "agy"
    };
    let expected = crate::config::get_home_dir()
        .join(".gemini")
        .join("bin")
        .join(bin_name);
    let expected_real = std::fs::canonicalize(&expected).unwrap_or_else(|_| expected.clone());
    launcher == expected || real == expected_real || real == expected
}

/// DeepSeek Harness 桌面版自带的命令行，由桌面应用自己更新：macOS 是
/// `<App>.app/Contents/Resources/runtime/cli/bin/dsh`（经 `/usr/local/bin/dsh` 软链暴露），
/// Windows 是 `<install>/resources/runtime/cli/bin/dsh.cmd`。同级要有它的
/// `command-manager.js`，免得把目录名碰巧相同的普通安装算进来。
fn is_dsh_desktop_cli(tool: &str, real: &Path) -> bool {
    let path = real
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    tool == "dsh"
        && ["/dsh", "/dsh.cmd"]
            .iter()
            .any(|name| path.ends_with(&format!("/resources/runtime/cli/bin{name}")))
        && real
            .ancestors()
            .nth(2)
            .is_some_and(|cli| cli.join("command-manager.js").is_file())
}

/// Read installer metadata without letting a damaged receipt allocate arbitrary memory.
fn install_json(path: &Path) -> Option<serde_json::Value> {
    use std::io::Read;
    const LIMIT: u64 = 128 * 1024;
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= LIMIT as usize)
        .then(|| serde_json::from_slice(&bytes).ok())
        .flatten()
}

fn read_bounded_launcher_text(launcher: &Path) -> Option<String> {
    use std::io::Read;
    const LIMIT: u64 = 32 * 1024;
    if !std::fs::metadata(launcher).is_ok_and(|meta| meta.is_file() && meta.len() <= LIMIT)
        || is_native_executable(launcher)
    {
        return None;
    }
    let mut bytes = Vec::new();
    if std::fs::File::open(launcher)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .is_err()
        || bytes.len() > LIMIT as usize
    {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn manifest_declares_tool_bin(tool: &str, package: &str, manifest: &serde_json::Value) -> bool {
    match manifest.get("bin") {
        Some(serde_json::Value::Object(map)) => {
            map.get(tool).and_then(|value| value.as_str()).is_some()
        }
        Some(serde_json::Value::String(_)) => package.rsplit('/').next().unwrap_or(package) == tool,
        _ => false,
    }
}

fn collect_pnpm_layout_dirs(root: &Path, include_root: bool) -> Vec<(PathBuf, PathBuf)> {
    let mut dirs = Vec::new();
    if include_root {
        dirs.push((root.to_path_buf(), root.to_path_buf()));
    }
    if let Ok(entries) = std::fs::read_dir(root.join("global")) {
        for entry in entries.take(16).flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let version_dir = entry.path();
            dirs.push((root.to_path_buf(), version_dir.clone()));
            if let Ok(sub_entries) = std::fs::read_dir(&version_dir) {
                for sub in sub_entries.take(128).flatten() {
                    // pnpm 11+ 的启动脚本经哈希符号链接指向真实目录
                    if sub.path().is_dir() {
                        dirs.push((root.to_path_buf(), sub.path()));
                    }
                }
            }
        }
    }
    dirs
}

pub(super) fn pnpm_global_package(
    tool: &str,
    launcher: &Path,
    real: &Path,
) -> Option<(PathBuf, &'static str, serde_json::Value)> {
    let bin = launcher.parent()?;
    let mut layout_dirs = Vec::new();
    if bin
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
    {
        if let Some(parent) = bin.parent() {
            layout_dirs.extend(collect_pnpm_layout_dirs(parent, false));
        }
    }
    layout_dirs.extend(collect_pnpm_layout_dirs(bin, true));
    let launcher_text = read_bounded_launcher_text(launcher)
        .map(|script| script.replace('\\', "/").to_ascii_lowercase());
    let owners = layout_dirs.into_iter().flat_map(|(root, layout_dir)| {
        let project = install_json(&layout_dir.join("package.json"))?;
        let modules = layout_dir.join("node_modules");
        let rel_prefix = layout_dir
            .strip_prefix(&root)
            .ok()
            .filter(|rel| !rel.as_os_str().is_empty())
            .map(|rel| {
                let mut s = rel
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                if !s.ends_with('/') {
                    s.push('/');
                }
                s
            })
            .unwrap_or_default();
        let found = npm_package_candidates(tool)
            .filter_map(|package| {
                project.get("dependencies")?.get(package)?;
                let directory = modules.join(package).canonicalize().ok()?;
                let manifest = install_json(&directory.join("package.json"))?;
                if manifest.get("name")?.as_str()? != package {
                    return None;
                }
                let pkg_lower = package.to_ascii_lowercase();
                let pkg_plus = pkg_lower.replace('/', "+");
                let owns = real.starts_with(&directory)
                    || launcher_text.as_ref().is_some_and(|text| {
                        text.contains(&format!("{rel_prefix}node_modules/{pkg_lower}/"))
                            || text.contains(&format!("{rel_prefix}node_modules/.pnpm/{pkg_plus}@"))
                            || text.contains(&format!("{rel_prefix}.pnpm/{pkg_plus}@"))
                    });
                owns.then_some((root.clone(), package, directory, manifest))
            })
            .collect::<Vec<_>>();
        Some(found)
    });
    let mut seen = std::collections::HashSet::new();
    let mut unique_owners = Vec::new();
    for (root, package, directory, manifest) in owners.flatten() {
        if seen.insert((root.clone(), package, directory)) {
            unique_owners.push((root, package, manifest));
        }
    }
    let mut flat = unique_owners.into_iter();
    let (root, package, manifest) = flat.next()?;
    flat.next().is_none().then_some((root, package, manifest))
}

pub(super) fn bun_global_package(
    tool: &str,
    launcher: &Path,
    real: &Path,
) -> Option<(PathBuf, &'static str, serde_json::Value)> {
    let bin = launcher.parent()?;
    if !bin
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
    {
        return None;
    }
    let bun_root = bin.parent()?;
    let global_dir = bun_root.join("install").join("global");
    let project = install_json(&global_dir.join("package.json"))?;
    let modules = global_dir.join("node_modules");
    let windows_bun_shim = bin.join("bun.exe").is_file()
        && launcher
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    let mut owners = npm_package_candidates(tool).filter_map(|package| {
        project.get("dependencies")?.get(package)?;
        let directory = modules.join(package).canonicalize().ok()?;
        let manifest = install_json(&directory.join("package.json"))?;
        if manifest.get("name")?.as_str()? != package {
            return None;
        }
        let owns = real.starts_with(&directory)
            || (windows_bun_shim && manifest_declares_tool_bin(tool, package, &manifest));
        owns.then_some((package, manifest))
    });
    let (package, manifest) = owners.next()?;
    owners
        .next()
        .is_none()
        .then(|| (bun_root.to_path_buf(), package, manifest))
}

/// A Yarn lockfile alone also exists in projects. Require the configured global
/// root, its dependency declaration, and the expected package owning the target.
fn yarn_global_manifest_with_package(
    tool: &str,
    launcher: &Path,
    real: &Path,
    global: &Path,
) -> Option<(&'static str, serde_json::Value)> {
    if !global.is_absolute() || !global.join("yarn.lock").is_file() {
        return None;
    }
    let project = install_json(&global.join("package.json"))?;
    let mut owners = npm_package_candidates(tool).filter_map(|package| {
        project.get("dependencies")?.get(package)?;
        let directory = global
            .join("node_modules")
            .join(package)
            .canonicalize()
            .ok()?;
        let manifest = install_json(&directory.join("package.json"))?;
        if manifest.get("name")?.as_str()? != package {
            return None;
        }
        let owns = real.starts_with(&directory)
            || yarn_cmd_points_to_package(tool, launcher, &directory, &manifest);
        owns.then_some((package, manifest))
    });
    let found = owners.next()?;
    owners.next().is_none().then_some(found)
}

#[cfg(test)]
fn yarn_global_manifest(
    tool: &str,
    launcher: &Path,
    real: &Path,
    global: &Path,
) -> Option<serde_json::Value> {
    yarn_global_manifest_with_package(tool, launcher, real, global).map(|(_, manifest)| manifest)
}

/// Yarn Classic's cmd-shim embeds a quoted path relative to %~dp0. Verify
/// the declared bin target, not merely the appearance of a package name.
fn yarn_cmd_points_to_package(
    tool: &str,
    launcher: &Path,
    package: &Path,
    manifest: &serde_json::Value,
) -> bool {
    if !launcher
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
    {
        return false;
    }
    let Some(bin) = manifest.get("bin").and_then(|bins| {
        bins.get(tool)
            .and_then(|bin| bin.as_str())
            .or_else(|| bins.as_str())
    }) else {
        return false;
    };
    let Some(target) = package
        .join(bin)
        .canonicalize()
        .ok()
        .filter(|target| target.starts_with(package))
    else {
        return false;
    };
    let Some(parent) = launcher.parent() else {
        return false;
    };
    let Some(text) = read_bounded_launcher_text(launcher) else {
        return false;
    };
    let script = text.replace('\\', "/");
    script.split('"').skip(1).step_by(2).any(|quoted| {
        let quoted = quoted.replace('\\', "/");
        let relative = quoted
            .strip_prefix("%~dp0/")
            .or_else(|| quoted.strip_prefix("%dp0%/"));
        relative
            .filter(|relative| !relative.contains('%'))
            .is_some_and(|relative| {
                parent.join(relative).canonicalize().ok().as_ref() == Some(&target)
            })
    })
}

/// Vite+ shims all resolve to `vp`, not the installed CLI. Match the bin receipt
/// and package manifest; never interpret an arbitrary vp symlink as an installed app.
fn vite_global_dirs(launcher: &Path) -> Option<(PathBuf, PathBuf)> {
    let home = crate::config::get_home_dir();
    if let Some(root) = manager_directory_env("VP_HOME").filter(|root| root.is_absolute()) {
        Some((root.join("bin"), root))
    } else if std::fs::symlink_metadata(home.join(".vite-plus/current")).is_ok() {
        let root = home.join(".vite-plus");
        Some((root.join("bin"), root))
    } else if let (Some(bin), Some(data), Some(cache)) = (
        manager_directory_env("VP_BIN_DIR"),
        manager_directory_env("VP_DATA_DIR"),
        manager_directory_env("VP_CACHE_DIR"),
    ) {
        if !bin.is_absolute() || !data.is_absolute() || !cache.is_absolute() {
            return None;
        }
        Some((bin, data))
    } else {
        let bin = launcher.parent()?;
        let root = bin.parent()?;
        if root.join(".vp-owned").exists() {
            Some((bin.to_path_buf(), root.to_path_buf()))
        } else {
            let data = manager_directory_env("XDG_DATA_HOME")
                .filter(|path| path.is_absolute())
                .unwrap_or_else(|| home.join(".local/share"))
                .join("vite-plus");
            Some((data.join("bin"), data))
        }
    }
}

fn vite_global_manifest_with_package_at(
    tool: &str,
    launcher: &Path,
    real: &Path,
    bin: &Path,
    data: &Path,
) -> Option<(&'static str, serde_json::Value)> {
    if launcher.parent()?.canonicalize().ok()? != bin.canonicalize().ok()?
        || !["vp", "vp.exe"]
            .iter()
            .any(|name| bin.join(name).canonicalize().ok().as_deref() == Some(real))
    {
        return None;
    }
    let receipt = install_json(&data.join("bins").join(format!("{tool}.json")))?;
    let package_name = receipt.get("package")?.as_str()?;
    if receipt.get("name")?.as_str()? != tool || receipt.get("source")?.as_str()? != "vp" {
        return None;
    }
    let package = npm_package_candidates(tool).find(|expected| *expected == package_name)?;
    let version = receipt.get("version")?.as_str()?;
    // Release directories have opaque IDs. Bound the scan and do not follow
    // package-directory symlinks outside this manager's store.
    let store = data.join("packages").join(package).canonicalize().ok()?;
    for entry in std::fs::read_dir(&store).ok()?.take(64).flatten() {
        if !entry.file_type().ok()?.is_dir() {
            continue;
        }
        let directory = entry
            .path()
            .join("lib/node_modules")
            .join(package)
            .canonicalize()
            .ok();
        let Some(directory) = directory.filter(|directory| directory.starts_with(&store)) else {
            continue;
        };
        let Some(manifest) = install_json(&directory.join("package.json")) else {
            continue;
        };
        if manifest.get("name").and_then(|value| value.as_str()) == Some(package)
            && manifest.get("version").and_then(|value| value.as_str()) == Some(version)
        {
            return Some((package, manifest));
        }
    }
    None
}

#[cfg(all(test, unix))]
fn vite_global_manifest_at(
    tool: &str,
    launcher: &Path,
    real: &Path,
    bin: &Path,
    data: &Path,
) -> Option<serde_json::Value> {
    vite_global_manifest_with_package_at(tool, launcher, real, bin, data)
        .map(|(_, manifest)| manifest)
}

pub(super) fn vite_global_package(
    tool: &str,
    launcher: &Path,
    real: &Path,
) -> Option<(PathBuf, PathBuf, &'static str, serde_json::Value)> {
    let (bin, data) = vite_global_dirs(launcher)?;
    let (package, manifest) =
        vite_global_manifest_with_package_at(tool, launcher, real, &bin, &data)?;
    Some((bin, data, package, manifest))
}

fn manager_directory_env(key: &str) -> Option<PathBuf> {
    if let Some(value) = std::env::var_os(key) {
        return Some(PathBuf::from(value));
    }
    #[cfg(not(target_os = "windows"))]
    {
        host_env_snapshot()
            .login_shell
            .as_ref()?
            .vars
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| PathBuf::from(value))
    }
    #[cfg(target_os = "windows")]
    {
        None
    }
}

fn yarn_default_global_dir(
    home: &Path,
    windows: bool,
    local_data: Option<PathBuf>,
    xdg_data: Option<PathBuf>,
) -> PathBuf {
    if windows {
        local_data
            .map(|root| root.join("Yarn").join("Data").join("global"))
            .unwrap_or_else(|| home.join(".config").join("yarn").join("global"))
    } else {
        xdg_data
            .map(|root| root.join("yarn").join("global"))
            .unwrap_or_else(|| home.join(".config").join("yarn").join("global"))
    }
}

fn yarn_global_dir() -> PathBuf {
    manager_directory_env("YARN_GLOBAL_FOLDER").unwrap_or_else(|| {
        yarn_default_global_dir(
            &crate::config::get_home_dir(),
            cfg!(target_os = "windows"),
            manager_directory_env("LOCALAPPDATA"),
            manager_directory_env("XDG_DATA_HOME"),
        )
    })
}

pub(super) fn yarn_global_package(
    tool: &str,
    launcher: &Path,
    real: &Path,
) -> Option<(PathBuf, &'static str, serde_json::Value)> {
    let global = yarn_global_dir();
    if let Some((package, manifest)) =
        yarn_global_manifest_with_package(tool, launcher, real, &global)
    {
        return Some((global, package, manifest));
    }
    // Ask Yarn itself for .yarnrc-derived global-folder settings. The shared
    // bounded cache avoids spawning one manager process for every app.
    let could_be_yarn = real
        .components()
        .any(|part| part.as_os_str() == "node_modules")
        || launcher
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"));
    if let Some(configured) = could_be_yarn
        .then(super::configured_yarn_global_dir)
        .flatten()
        .filter(|path| path != &global)
    {
        return yarn_global_manifest_with_package(tool, launcher, real, &configured)
            .map(|(package, manifest)| (configured, package, manifest));
    }
    None
}

pub(super) fn alternate_global_manifest(
    tool: &str,
    launcher: &Path,
    real: &Path,
) -> Option<(&'static str, serde_json::Value)> {
    if let Some((_, _, manifest)) = pnpm_global_package(tool, launcher, real) {
        return Some(("pnpm", manifest));
    }
    if let Some((_, _, manifest)) = bun_global_package(tool, launcher, real) {
        return Some(("bun", manifest));
    }
    if let Some((_, _, manifest)) = yarn_global_package(tool, launcher, real) {
        return Some(("yarn", manifest));
    }
    if let Some((_, _, _, manifest)) = vite_global_package(tool, launcher, real) {
        return Some(("vite", manifest));
    }
    None
}

fn is_versioned_codebuddy(root: PathBuf, real: &Path, allow_exe: bool) -> bool {
    root.canonicalize()
        .ok()
        .and_then(|canon| real.strip_prefix(canon).ok().map(Path::to_path_buf))
        .is_some_and(|relative| {
            relative.components().count() == 2
                && relative
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name == "codebuddy"
                            || (allow_exe && name.eq_ignore_ascii_case("codebuddy.exe"))
                    })
        })
}

fn is_codebuddy_script_install(real: &Path, home: &Path, local_data: Option<&Path>) -> bool {
    if is_versioned_codebuddy(
        home.join(".local")
            .join("share")
            .join("codebuddy")
            .join("versions"),
        real,
        cfg!(target_os = "windows"),
    ) {
        return true;
    }
    let Some(local_data) = local_data else {
        return false;
    };
    is_versioned_codebuddy(
        local_data.join("codebuddy").join("Data").join("versions"),
        real,
        true,
    ) || local_data
        .join("codebuddy")
        .join("bin")
        .join("codebuddy.exe")
        .canonicalize()
        .ok()
        .as_deref()
        == Some(real)
}

/// Step Code 官方 installer（`install.sh` / `install.ps1`）把独立原生二进制装到
/// `~/.stepcode/bin/step`（Windows 为 `step.exe`），`STEP_INSTALL_DIR` 可覆盖目录。
/// 只认这个文件名 + 目录组合，其他位置的手工副本仍归入未分类的 `system`。
fn is_step_script_install(real: &Path, home: &Path) -> bool {
    let is_step_binary = real
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("step") || name.eq_ignore_ascii_case("step.exe")
        });
    if !is_step_binary {
        return false;
    }
    let real = std::fs::canonicalize(real).unwrap_or_else(|_| real.to_path_buf());
    let Some(parent) = real.parent() else {
        return false;
    };
    let same_dir = |dir: &Path| {
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        parent == dir
    };
    if !home.as_os_str().is_empty() && same_dir(&home.join(".stepcode").join("bin")) {
        return true;
    }
    std::env::var_os("STEP_INSTALL_DIR")
        .filter(|dir| !dir.is_empty())
        .is_some_and(|dir| same_dir(Path::new(&dir)))
}

pub(super) fn additional_script_install(tool: &str, launcher: &Path, real: &Path) -> bool {
    additional_script_install_at(tool, launcher, real, &crate::config::get_home_dir())
}

fn additional_script_install_at(tool: &str, launcher: &Path, real: &Path, home: &Path) -> bool {
    if tool == "mcode" {
        return mcode_receipt_install_root(&launcher.to_string_lossy(), McodeLayout::NATIVE)
            .is_some()
            || mcode_script_install_root(
                &launcher.to_string_lossy(),
                &real.to_string_lossy(),
                McodeLayout::NATIVE,
            )
            .is_some();
    }
    if tool == "pi" {
        return is_pi_managed_install(&launcher.to_string_lossy());
    }
    if tool == "hermes" {
        let in_hermes_home = |text: &str| {
            let text = text.replace('\\', "/").to_ascii_lowercase();
            text.contains("/.hermes/") || text.contains("/appdata/local/hermes/")
        };
        // The installer writes a small launcher script that execs the checkout.
        return in_hermes_home(&launcher.to_string_lossy())
            || in_hermes_home(&real.to_string_lossy())
            || (!is_native_executable(real)
                && std::fs::metadata(real).is_ok_and(|meta| meta.len() < 4096)
                && std::fs::read_to_string(real).is_ok_and(|body| in_hermes_home(&body)));
    }
    if tool == "openclaw" {
        return real
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase()
            .contains("/.openclaw/");
    }
    if !is_native_executable(real) {
        return false;
    }
    match tool {
        "grok" => {
            #[cfg(not(target_os = "windows"))]
            {
                let under_grok_dir = home
                    .join(".grok/downloads")
                    .canonicalize()
                    .ok()
                    .is_some_and(|root| real.starts_with(root));
                launcher.file_name().is_some_and(|name| name == "grok")
                    && launcher.canonicalize().ok().as_deref() == Some(real)
                    && under_grok_dir
                    && is_grok_native_install(&launcher.to_string_lossy(), &real.to_string_lossy())
            }
            #[cfg(target_os = "windows")]
            {
                let _ = home;
                launcher
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("grok.exe"))
                    && is_grok_native_install(&launcher.to_string_lossy(), &real.to_string_lossy())
            }
        }
        "codebuddy" => {
            #[cfg(target_os = "windows")]
            {
                is_codebuddy_script_install(real, home, dirs::data_local_dir().as_deref())
            }
            #[cfg(not(target_os = "windows"))]
            {
                is_codebuddy_script_install(real, home, None)
            }
        }
        "omp" => is_omp_standalone_install(launcher, real),
        "agy" => {
            #[cfg(target_os = "macos")]
            {
                home.join(".local/bin/agy").canonicalize().ok().as_deref() == Some(real)
                    && crate::config::macos_has_developer_signature(real, "cli", "EQHXZ8M8AV")
            }
            #[cfg(target_os = "windows")]
            {
                let _ = home;
                dirs::data_local_dir()
                    .map(|dir| dir.join("agy").join("bin").join("agy.exe"))
                    .and_then(|path| path.canonicalize().ok())
                    .as_deref()
                    == Some(real)
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                false
            }
        }
        "copilot" => {
            #[cfg(target_os = "macos")]
            {
                home.join(".local/bin/copilot")
                    .canonicalize()
                    .ok()
                    .as_deref()
                    == Some(real)
                    && crate::config::macos_has_developer_signature(real, "copilot", "VEKTX9H2N7")
            }
            #[cfg(not(target_os = "macos"))]
            {
                false
            } // No receipt distinguishes a downloaded Linux binary from a local copy.
        }
        "step" => is_step_script_install(real, home),
        _ => false,
    }
}

#[cfg(target_os = "windows")]
pub(super) fn is_copilot_windows_msi_install(launcher: &Path, real: &Path) -> bool {
    let Some(local_data) = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::data_local_dir)
    else {
        return false;
    };
    is_copilot_windows_msi_install_at(launcher, real, &local_data)
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn is_copilot_windows_msi_install_at(
    _launcher: &Path,
    real: &Path,
    local_data: &Path,
) -> bool {
    if !is_native_executable(real) {
        return false;
    }
    let expected = local_data.join("GitHubCopilotCLI").join("copilot.exe");
    if !std::fs::symlink_metadata(&expected).is_ok_and(|meta| meta.file_type().is_file()) {
        return false;
    }
    let normalize = |path: &Path| {
        let s = path.to_string_lossy().replace('\\', "/");
        s.strip_prefix("//?/").unwrap_or(&s).to_ascii_lowercase()
    };
    let expected_real = std::fs::canonicalize(&expected).unwrap_or(expected);
    let real_resolved = std::fs::canonicalize(real).unwrap_or_else(|_| real.to_path_buf());
    normalize(&real_resolved) == normalize(&expected_real)
}

/// Resolved files establish bundle and Homebrew ownership. Keep the launcher
/// path for version manager shims such as nvm, Volta, and fnm.
pub(super) fn infer_install_source_for_install(
    tool: &str,
    launcher: &Path,
    real: &Path,
) -> &'static str {
    let real_s = real
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let script_source = if cfg!(target_os = "windows") {
        "powershell"
    } else {
        "curl"
    };
    if is_desktop_managed_cli(tool, launcher, real) {
        return "desktop";
    }
    // A Homebrew-installed Volta template owns the shim, not its npm app.
    if verified_volta_manager(launcher).is_some() {
        return "volta";
    }
    if let Some((source, _)) = alternate_global_manifest(tool, launcher, real) {
        return source;
    }
    if real_s.contains("/cellar/") || real_s.contains("/caskroom/") {
        return "homebrew";
    }
    #[cfg(target_os = "windows")]
    if scoop_shim_app(&launcher.to_string_lossy()).is_some() {
        return "scoop";
    }
    #[cfg(target_os = "macos")]
    if (launcher.starts_with("/opt/local/") || real.starts_with("/opt/local/"))
        && Path::new("/opt/local/bin/port").is_file()
    {
        return "macports";
    }
    #[cfg(not(target_os = "windows"))]
    if real.starts_with("/nix/store")
        || launcher.to_string_lossy().contains("/.nix-profile/")
        || (tool == "hermes"
            && dirs::home_dir()
                .is_some_and(|home| launcher == home.join(".nix-profile/bin/hermes")))
    {
        return "nix";
    }
    if super::tool_uninstall::qoder_native_bin_dir(tool, real).is_some()
        && is_native_executable(real)
    {
        return script_source;
    }
    if tool == "codex" && is_standalone_codex(launcher, real) {
        return script_source;
    }
    if is_standard_curl_install(tool, real) {
        return script_source;
    }
    if tool == "mcode"
        && mcode_receipt_install_root(&launcher.to_string_lossy(), McodeLayout::NATIVE).is_some()
    {
        return script_source;
    }
    #[cfg(target_os = "windows")]
    if tool == "copilot" && is_copilot_windows_msi_install(launcher, real) {
        return "msi";
    }
    // npm can own a prefix inside `~/.openclaw`; its package evidence wins.
    if additional_script_install(tool, launcher, real)
        && !(tool == "openclaw"
            && npm_global_package(tool, launcher, real, cfg!(target_os = "windows")).is_some())
    {
        return script_source;
    }
    if tool == "kimi"
        && kimi_install_dir(Some(&crate::config::get_home_dir()))
            .is_some_and(|root| is_kimi_script_install(launcher, real, &root))
    {
        return script_source;
    }
    let launcher_source = infer_install_source(launcher);
    if !matches!(launcher_source, "winget" | "choco" | "pnpm" | "bun")
        && !is_mise_tool_dir(&launcher.to_string_lossy())
        && npm_global_package(tool, launcher, real, cfg!(target_os = "windows")).is_some()
    {
        return "npm";
    }
    // A Homebrew prefix can also contain unrelated launchers. The resolved
    // Cellar/Caskroom path above is the evidence that Homebrew owns this copy.
    if launcher_source == "homebrew" {
        "system"
    } else {
        launcher_source
    }
}

fn is_desktop_managed_cli(tool: &str, launcher: &Path, real: &Path) -> bool {
    desktop_managed_codex_cli(tool, real)
        || desktop_managed_agy_cli(tool, launcher, real)
        || desktop_managed_opencode_cli(tool, launcher, real)
        || is_dsh_desktop_cli(tool, real)
}

fn has_opencode_gui_exe(dir: &Path) -> bool {
    OPENCODE_DESKTOP_GUI_EXES
        .iter()
        .any(|name| dir.join(name).is_file())
}

fn is_windows_opencode_desktop_sidecar(path: &Path) -> bool {
    if !path.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .eq_ignore_ascii_case("opencode-cli.exe")
    }) {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    if has_opencode_gui_exe(parent) {
        return true;
    }
    parent
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("resources"))
        && parent.parent().is_some_and(has_opencode_gui_exe)
}

fn is_macos_opencode_desktop_sidecar(path: &Path) -> bool {
    if path.file_name().and_then(|name| name.to_str()) != Some("opencode-cli") {
        return false;
    }
    let Some(resources) = path.parent() else {
        return false;
    };
    let Some(contents) = resources.parent() else {
        return false;
    };
    let Some(bundle) = contents.parent() else {
        return false;
    };
    if resources.file_name().and_then(|name| name.to_str()) != Some("Resources")
        || contents.file_name().and_then(|name| name.to_str()) != Some("Contents")
        || !bundle
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        return false;
    }
    let plist_path = contents.join("Info.plist");
    if !plist_path.is_file() || bundle.join("Contents/Resources/app/product.json").is_file() {
        return false;
    }
    let name_matches = bundle
        .file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().starts_with("opencode"));
    if name_matches {
        return true;
    }
    std::fs::read_to_string(&plist_path)
        .ok()
        .is_some_and(|xml| xml.contains("ai.opencode.desktop"))
}

fn is_linux_opencode_desktop_sidecar(path: &Path) -> bool {
    if path.file_name().and_then(|name| name.to_str()) != Some("opencode-cli") {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    if parent.file_name().and_then(|name| name.to_str()) == Some("opencode")
        && parent
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            == Some("share")
    {
        if let Some(prefix) = parent.parent().and_then(Path::parent) {
            if prefix.join("bin/opencode").is_file()
                || prefix.join("share/opencode/apparmor-profile").is_file()
                || prefix
                    .join("share/applications/ai.opencode.desktop.desktop")
                    .is_file()
            {
                return true;
            }
        }
    }
    let root = if parent
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("resources"))
    {
        parent.parent()
    } else {
        Some(parent)
    };
    root.is_some_and(|root| {
        root.join("resources/app.asar").is_file()
            || root.join("ai.opencode").is_file()
            || root.join("opencode-desktop").is_file()
    })
}

/// OpenCode Desktop 自带的命令行由 Desktop 应用自己更新：
/// - Windows：`opencode-cli.exe`（在 GUI 的 `opencode-desktop.exe` / `opencode.exe` / `OpenCode.exe` 同目录或其 `resources/` 下）
/// - macOS：`<OpenCode>.app/Contents/Resources/opencode-cli`（含 `Install CLI…` 软链到 `/usr/local/bin/opencode` 或 `~/.opencode/bin/opencode` 的情形）
/// - Linux：`<prefix>/share/opencode/opencode-cli` 或旧版 Electron `<root>/{resources/,}opencode-cli`
///
/// 不和 GUI 布局在一起的 `opencode-cli` / `opencode-cli.exe` 不算。
fn is_opencode_desktop_sidecar(path: &Path) -> bool {
    is_windows_opencode_desktop_sidecar(path)
        || is_macos_opencode_desktop_sidecar(path)
        || is_linux_opencode_desktop_sidecar(path)
}

pub(super) fn desktop_managed_opencode_cli(tool: &str, launcher: &Path, real: &Path) -> bool {
    tool == "opencode"
        && (is_opencode_desktop_sidecar(launcher) || is_opencode_desktop_sidecar(real))
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn is_linux_opencode_desktop_gui(tool: &str, launcher: &Path, real: &Path) -> bool {
    tool == "opencode"
        && (crate::opencode_config::is_linux_desktop_gui_binary(launcher)
            || crate::opencode_config::is_linux_desktop_gui_binary(real))
}

/// 从 shell 输出里挑出第一个绝对路径行（trim 后以 `/` 开头），跳过交互式登录 shell
/// （`-lic`）里 .zshrc 打印的欢迎语/提示符等噪音。canonicalize 由调用方做（碰 FS）。
#[cfg(not(target_os = "windows"))]
fn first_abs_path_line(raw: &str) -> Option<&str> {
    raw.lines().map(str::trim).find(|l| l.starts_with('/'))
}

#[cfg(not(target_os = "windows"))]
const LOGIN_ENV_MARKER: &str = "\0__CC_SWITCH_ENV__\0";

#[cfg(not(target_os = "windows"))]
#[derive(Default)]
pub(super) struct LoginShellEnv {
    pub(super) path: Option<String>,
    pub(super) vars: Vec<(String, String)>,
    pub(super) volta_home: Option<std::ffi::OsString>,
}

#[cfg(not(target_os = "windows"))]
fn parse_login_shell_env_output(raw: &[u8]) -> Option<LoginShellEnv> {
    use std::os::unix::ffi::OsStringExt;
    let marker = LOGIN_ENV_MARKER.as_bytes();
    let start = raw
        .windows(marker.len())
        .position(|window| window == marker)?
        + marker.len();
    let mut env = LoginShellEnv::default();
    for entry in raw[start..].split(|byte| *byte == 0) {
        let Some(separator) = entry.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let key = &entry[..separator];
        let value = &entry[separator + 1..];
        if !value.starts_with(b"/") {
            continue;
        }
        if key == b"VOLTA_HOME" {
            env.volta_home = Some(std::ffi::OsString::from_vec(value.to_vec()));
        }
        if key == b"PATH" {
            // Retain the prior PATH decoding behavior: one non-Unicode entry
            // must not discard usable login-only Node/manager directories.
            env.path = Some(String::from_utf8_lossy(value).into_owned());
            continue;
        }
        let Ok(value) = std::str::from_utf8(value) else {
            continue;
        };
        match key {
            b"YARN_GLOBAL_FOLDER"
            | b"YARN_PREFIX"
            | b"BUN_INSTALL"
            | b"npm_config_prefix"
            | b"NPM_CONFIG_PREFIX"
            | b"VP_HOME"
            | b"VP_BIN_DIR"
            | b"VP_DATA_DIR"
            | b"VP_CACHE_DIR"
            | b"PNPM_HOME"
            | b"VOLTA_HOME"
            | b"XDG_DATA_HOME"
            | b"XDG_CONFIG_HOME"
            | b"XDG_CACHE_HOME"
            | b"XDG_STATE_HOME" => env
                .vars
                .push((String::from_utf8_lossy(key).into_owned(), value.to_owned())),
            _ => {}
        }
    }
    Some(env)
}

/// 只补齐当前进程环境里缺失的登录 shell 变量，避免覆盖终端启动（如 `pnpm dev`）或测试里
/// 显式设置的会话覆盖；调用方再通过 `apply_extra_env` 覆盖应用配置目录等强约束变量。
#[cfg(not(target_os = "windows"))]
pub(super) fn apply_login_shell_vars(cmd: &mut std::process::Command, vars: &[(String, String)]) {
    // npm 对 npm_config_* 大小写不敏感；进程环境已设任意一种写法时，跳过登录 shell 的另一种写法。
    let has_process_npm_prefix = std::env::var_os("npm_config_prefix").is_some()
        || std::env::var_os("NPM_CONFIG_PREFIX").is_some();
    for (key, value) in vars {
        if has_process_npm_prefix
            && matches!(key.as_str(), "npm_config_prefix" | "NPM_CONFIG_PREFIX")
        {
            continue;
        }
        if std::env::var_os(key).is_none() {
            cmd.env(key, value);
        }
    }
}

/// 合并两段 PATH：`primary` 全部保留在前，`extra` 中未出现过的段按序追加。
/// 空段直接丢弃（`a::b` 里的空段在 POSIX 下语义是"当前目录"，注入时不该带上）。
#[cfg(not(target_os = "windows"))]
pub(crate) fn merge_path_segments(primary: &str, extra: &str) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut merged: Vec<&str> = Vec::new();
    for segment in primary.split(':').chain(extra.split(':')) {
        if segment.is_empty() || !seen.insert(segment) {
            continue;
        }
        merged.push(segment);
    }
    merged.join(":")
}

/// 从登录 shell 读取 PATH 和 Vite+ 的目录配置，供 GUI 启动的 CLI 子进程使用。
/// Homebrew 安装的 Vite+ shim 缺少这些目录时，可能把 `pi list` 当成 `vp list`（#9960）。
#[cfg(not(target_os = "windows"))]
pub(super) fn login_shell_env(deadline: Option<CommandDeadline>) -> Option<LoginShellEnv> {
    use std::process::{Command, Stdio};
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| is_valid_shell(s))
        .unwrap_or_else(|| "sh".to_string());
    let flag = default_flag_for_shell(&shell);
    let mut cmd = Command::new(shell);
    cmd.arg(flag)
        // ENVIRON includes exported variables and preserves fish's colon-separated PATH.
        // NUL separates records even on macOS versions without env -0.
        .arg(
            r#"exec /usr/bin/env awk 'BEGIN {
            printf "%c__CC_SWITCH_ENV__%c", 0, 0
            for (key in ENVIRON) printf "%s=%s%c", key, ENVIRON[key], 0
        }'"#,
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    isolate_child_process_group(&mut cmd);
    let child = cmd.spawn().ok()?;
    let out = wait_child_output(child, deadline).ok()?;
    if !out.status.success() {
        return None;
    }
    parse_login_shell_env_output(&out.stdout)
}

/// 宿主环境快照的短 TTL：成功捕获后也定期过期，避免应用长期开启时认不出新装的
/// Node / 包管理器；弹窗查可用性与执行安装前还会走 [`refresh_host_env_snapshot`] 强刷。
#[cfg(not(target_os = "windows"))]
const HOST_ENV_TTL: std::time::Duration = std::time::Duration::from_secs(30);
/// Unix 首次捕获若登录 shell 超时或偶发失败（`login_shell: None`），仅做短 TTL 负缓存，
/// 避免单次抖动永久毒化当前进程里的所有工具探测。
#[cfg(not(target_os = "windows"))]
const HOST_ENV_NEGATIVE_TTL: std::time::Duration = std::time::Duration::from_secs(30);
/// Windows 只是读注册表，用短 TTL 合并页面打开时的并发探测即可，不长期缓存。
#[cfg(target_os = "windows")]
const HOST_ENV_WINDOWS_TTL: std::time::Duration = std::time::Duration::from_secs(30);

/// 进程级可刷新的宿主环境快照：把登录 shell 环境（Unix）和注册表 PATH / PATHEXT /
/// NVM 启用目录（Windows）收敛成一份全进程共享的单飞快照。短 TTL 内复用同一份捕获，
/// 避免并发探测重复起登录 shell 或读注册表；安装弹窗/执行安装前调用
/// [`refresh_host_env_snapshot`]，工具变更完成或手动强刷时调用 [`invalidate_host_env_snapshot`]。
pub(super) struct HostEnvSnapshot {
    pub(super) generation: u64,
    #[cfg(not(target_os = "windows"))]
    pub(super) login_shell: Option<LoginShellEnv>,
    #[cfg(not(target_os = "windows"))]
    pub(super) merged_path: std::ffi::OsString,
    #[cfg(not(target_os = "windows"))]
    inherited_path: std::ffi::OsString,
    #[cfg(not(target_os = "windows"))]
    inherited_shell: Option<std::ffi::OsString>,
    #[cfg(target_os = "windows")]
    pub(super) effective_path: String,
    #[cfg(target_os = "windows")]
    pub(super) pathext: Option<String>,
    #[cfg(target_os = "windows")]
    pub(super) nvm_active_version_dir: Option<PathBuf>,
    #[cfg(target_os = "windows")]
    inherited_path: std::ffi::OsString,
    captured_at: std::time::Instant,
}

impl HostEnvSnapshot {
    fn is_usable(&self) -> bool {
        #[cfg(not(target_os = "windows"))]
        {
            let ttl = if self.login_shell.is_some() {
                HOST_ENV_TTL
            } else {
                HOST_ENV_NEGATIVE_TTL
            };
            self.captured_at.elapsed() < ttl
                && self.inherited_path == std::env::var_os("PATH").unwrap_or_default()
                && self.inherited_shell == std::env::var_os("SHELL")
        }
        #[cfg(target_os = "windows")]
        {
            self.captured_at.elapsed() < HOST_ENV_WINDOWS_TTL
                && self.inherited_path == std::env::var_os("PATH").unwrap_or_default()
                && self.pathext == std::env::var("PATHEXT").ok()
        }
    }

    fn capture(generation: u64) -> Self {
        #[cfg(not(target_os = "windows"))]
        {
            let login_shell = login_shell_env(CommandDeadline::from_timeout(Some(
                std::time::Duration::from_secs(10),
            )));
            let inherited = std::env::var_os("PATH").unwrap_or_default();
            let merged_path = merge_path_segments_os(
                login_shell.as_ref().and_then(|env| env.path.as_deref()),
                &inherited,
            );
            Self {
                generation,
                login_shell,
                merged_path,
                inherited_path: inherited,
                inherited_shell: std::env::var_os("SHELL"),
                captured_at: std::time::Instant::now(),
            }
        }
        #[cfg(target_os = "windows")]
        {
            Self {
                generation,
                effective_path: effective_path_string(),
                pathext: std::env::var("PATHEXT").ok(),
                nvm_active_version_dir: nvm_windows_active_version_dir(),
                inherited_path: std::env::var_os("PATH").unwrap_or_default(),
                captured_at: std::time::Instant::now(),
            }
        }
    }
}

struct HostEnvCacheState {
    generation: u64,
    snapshot: Option<Arc<HostEnvSnapshot>>,
}

static HOST_ENV_CACHE: std::sync::RwLock<HostEnvCacheState> =
    std::sync::RwLock::new(HostEnvCacheState {
        generation: 0,
        snapshot: None,
    });
static HOST_ENV_INIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn host_env_snapshot_inner(force: bool) -> Arc<HostEnvSnapshot> {
    if !force {
        if let Some(snapshot) = HOST_ENV_CACHE
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .clone()
            .filter(|snapshot| snapshot.is_usable())
        {
            return snapshot;
        }
    }
    let _init = HOST_ENV_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let observed_gen = {
        let mut state = HOST_ENV_CACHE.write().unwrap_or_else(|e| e.into_inner());
        if !force {
            if let Some(snapshot) = state
                .snapshot
                .clone()
                .filter(|snapshot| snapshot.is_usable())
            {
                return snapshot;
            }
        }
        if force || state.snapshot.is_some() {
            state.generation = state.generation.wrapping_add(1);
            state.snapshot = None;
        }
        state.generation
    };
    let snapshot = Arc::new(HostEnvSnapshot::capture(observed_gen));
    {
        let mut state = HOST_ENV_CACHE.write().unwrap_or_else(|e| e.into_inner());
        if state.generation == observed_gen {
            state.snapshot = Some(Arc::clone(&snapshot));
        }
    }
    snapshot
}

/// 获取当前宿主环境快照（单飞懒加载，跨并发调用共享同一次捕获）。
/// 首次调用、过期后或失效后的第一次调用可能阻塞（Unix 需跑 1 次登录 shell，限时 10s），
/// 异步代码里放进 `spawn_blocking`。
pub(super) fn host_env_snapshot() -> Arc<HostEnvSnapshot> {
    host_env_snapshot_inner(false)
}

/// 强制重新捕获宿主环境快照并推进代数（用于打开安装弹窗、执行安装前等必须看到
/// 最新 PATH 的时机），同时避免并发请求重复起登录 shell。
pub(super) fn refresh_host_env_snapshot() -> Arc<HostEnvSnapshot> {
    host_env_snapshot_inner(true)
}

/// 返回当前 [`HOST_ENV_CACHE`] 的代数，供探测缓存将条目绑定到所属宿主环境快照。
pub(super) fn host_env_generation() -> u64 {
    HOST_ENV_CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .generation
}

/// 使当前 [`HostEnvSnapshot`] 失效，下次探测会重新捕获登录 shell / 注册表环境。
pub(super) fn invalidate_host_env_snapshot() {
    let mut state = HOST_ENV_CACHE.write().unwrap_or_else(|e| e.into_inner());
    state.generation = state.generation.wrapping_add(1);
    state.snapshot = None;
}

/// 使宿主环境快照以及所有依赖它的进程内探测缓存（版本探测、`step --help`、`mise which`）失效。
pub(super) fn invalidate_tool_probe_caches() {
    invalidate_host_env_snapshot();
    clear_tool_probe_caches();
}

/// 本地 CLI 子进程探测并发上限：与网络拉取最新版本号解耦，避免十几个 Node/Python CLI
/// 同时冷启动把 CPU 打满，同时保留按工具渐进渲染的体验。
pub(super) fn local_probe_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::LazyLock<tokio::sync::Semaphore> = std::sync::LazyLock::new(|| {
        let permits = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(2, 4);
        tokio::sync::Semaphore::new(permits)
    });
    &SEM
}

/// Windows 下 `wsl.exe` 探测独立限流（1~2），避免并发拉起多个分发版进程拖慢宿主。
pub(super) fn wsl_probe_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::LazyLock<tokio::sync::Semaphore> = std::sync::LazyLock::new(|| {
        let permits = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(1, 2);
        tokio::sync::Semaphore::new(permits)
    });
    &SEM
}

/// 合并登录 shell `PATH`（在前）与继承 `PATH`（在后），按原始字节去重并丢弃空段，
/// 避免非 UTF-8 PATH 段在合并途中被有损转换破坏。
#[cfg(not(target_os = "windows"))]
pub(super) fn merge_path_segments_os(
    primary: Option<&str>,
    inherited: &std::ffi::OsStr,
) -> std::ffi::OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let mut seen: std::collections::HashSet<&[u8]> = std::collections::HashSet::new();
    let mut out: Vec<u8> = Vec::new();
    let primary_bytes = primary.unwrap_or("").as_bytes();
    for segment in primary_bytes
        .split(|&b| b == b':')
        .chain(inherited.as_bytes().split(|&b| b == b':'))
    {
        if segment.is_empty() || !seen.insert(segment) {
            continue;
        }
        if !out.is_empty() {
            out.push(b':');
        }
        out.extend_from_slice(segment);
    }
    std::ffi::OsString::from_vec(out)
}

/// [`login_shell_env`] 的 PATH 视图（MCP 连通性检测、Codex 模型目录探测复用）。
#[cfg(not(target_os = "windows"))]
pub(crate) fn cached_login_shell_path() -> Option<String> {
    host_env_snapshot()
        .login_shell
        .as_ref()
        .and_then(|env| env.path.clone())
}

/// 在给定 Unix `PATH` 里用纯 Rust 顺序查找第一个绝对目录下的可执行普通文件。
/// 空段与相对段直接忽略（POSIX 下空段代表 cwd，GUI 进程绝不能从 cwd 捞可执行文件）。
#[cfg(not(target_os = "windows"))]
pub(super) fn find_launchable_in_path(
    executable: &str,
    path: &std::ffi::OsStr,
) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    for segment in path.as_bytes().split(|&b| b == b':') {
        if segment.is_empty() {
            continue;
        }
        let dir = std::path::PathBuf::from(std::ffi::OsString::from_vec(segment.to_vec()));
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(executable);
        if is_launchable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// PATH 命中的默认入口：同时保留原始入口路径（执行时维持软链/multicall shim 的
/// `argv[0]` 身份）和 `canonicalize` 后的真身路径（去重与身份比对用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResolvedPathDefault {
    pub(super) launcher: std::path::PathBuf,
    pub(super) real: std::path::PathBuf,
}

#[cfg(not(target_os = "windows"))]
pub(super) fn resolve_path_default_raw_entry(
    tool: &str,
    _deadline: Option<CommandDeadline>,
) -> Result<Option<ResolvedPathDefault>, String> {
    let tool = super::tool_executable(tool);
    let env = host_env_snapshot();
    let Some(launcher) = find_launchable_in_path(tool, &env.merged_path) else {
        return Ok(None);
    };
    let Some(real) = std::fs::canonicalize(&launcher).ok() else {
        return Ok(None);
    };
    if is_vscode_copilot_shim(tool, &launcher)
        || is_vscode_copilot_shim(tool, &real)
        || (tool == "step" && !is_step_code_binary(&launcher))
    {
        return Ok(None);
    }
    Ok(Some(ResolvedPathDefault { launcher, real }))
}

/// 用缓存的宿主环境快照纯 Rust 解析 PATH 默认命中的可执行文件路径，
/// 同时返回原始入口与 canonicalize 后的真身。
#[cfg(not(target_os = "windows"))]
pub(super) fn resolve_path_default_entry(
    tool: &str,
    deadline: Option<CommandDeadline>,
) -> Result<Option<ResolvedPathDefault>, String> {
    let entry = resolve_path_default_raw_entry(tool, deadline)?;
    #[cfg(target_os = "linux")]
    if let Some(ref found) = entry {
        if is_linux_opencode_desktop_gui(tool, &found.launcher, &found.real) {
            return Ok(None);
        }
    }
    Ok(entry)
}

/// 用缓存的宿主环境快照纯 Rust 解析 PATH 默认命中的可执行文件路径，
/// canonicalize 后作为"命令行默认 / 升级目标"的锚点（与升级会作用的那处对齐）。
#[cfg(not(target_os = "windows"))]
pub(super) fn resolve_path_default(
    tool: &str,
    deadline: Option<CommandDeadline>,
) -> Result<Option<std::path::PathBuf>, String> {
    Ok(resolve_path_default_entry(tool, deadline)?.map(|entry| entry.real))
}

#[cfg(target_os = "windows")]
fn windows_pathext_list(pathext: Option<&str>) -> Vec<String> {
    let raw = pathext
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(".com;.exe;.bat;.cmd");
    let mut exts: Vec<String> = Vec::new();
    for entry in raw.split(';') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let normalized = if lower.starts_with('.') {
            lower
        } else {
            format!(".{lower}")
        };
        if !exts.contains(&normalized) {
            exts.push(normalized);
        }
    }
    if exts.is_empty() {
        vec![
            ".com".to_string(),
            ".exe".to_string(),
            ".bat".to_string(),
            ".cmd".to_string(),
        ]
    } else {
        exts
    }
}

/// 纯 Rust 按 `effective_path` × `PATHEXT` 顺序扫描 Windows PATH 默认入口。
/// 忽略空段与相对目录（绝不搜当前工作目录，保持 #6061 安全语义），跳过 App Execution
/// Alias、Desktop GUI 与不可访问的共享 PATH 目录（按 #10466 约定，只有工具专属目录
/// 读不了才视为「不确定」，由后续目录扫描负责报告），不再为每次探测起 `where.exe`。
#[cfg(target_os = "windows")]
pub(super) fn windows_find_path_default_checked_in(
    tool: &str,
    effective_path: &str,
    pathext: Option<&str>,
) -> Result<Option<std::path::PathBuf>, String> {
    let exts = windows_pathext_list(pathext);
    for dir in std::env::split_paths(effective_path) {
        if !dir.is_absolute() || is_windows_app_execution_alias_dir(&dir) {
            continue;
        }
        let mut dir_unreadable = false;
        for ext in &exts {
            let candidate = dir.join(format!("{tool}{ext}"));
            match tool_path_is_file(&candidate) {
                Ok(true) => {
                    if let Some(preferred) = windows_preferred_tool_executable(tool, &candidate) {
                        return Ok(Some(preferred));
                    }
                }
                Ok(false) => {}
                Err(_) => {
                    dir_unreadable = true;
                    break;
                }
            }
        }
        if dir_unreadable {
            continue;
        }
        let exact = dir.join(tool);
        if matches!(tool_path_is_file(&exact), Ok(true)) {
            if let Some(preferred) = windows_preferred_tool_executable(tool, &exact) {
                return Ok(Some(preferred));
            }
        }
    }
    Ok(None)
}

#[cfg(target_os = "windows")]
pub(super) fn windows_find_path_default_in(
    tool: &str,
    effective_path: &str,
    pathext: Option<&str>,
) -> Option<std::path::PathBuf> {
    windows_find_path_default_checked_in(tool, effective_path, pathext)
        .ok()
        .flatten()
}

#[cfg(target_os = "windows")]
pub(super) fn resolve_path_default_entry(
    tool: &str,
    _deadline: Option<CommandDeadline>,
) -> Result<Option<ResolvedPathDefault>, String> {
    let tool = super::tool_executable(tool);
    let env = host_env_snapshot();
    let Some(preferred) =
        windows_find_path_default_checked_in(tool, &env.effective_path, env.pathext.as_deref())?
    else {
        return Ok(None);
    };
    let real = match std::fs::canonicalize(&preferred) {
        Ok(real) => real,
        Err(error) if path_is_missing(&error) => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Failed to resolve {}: {error}",
                preferred.display()
            ));
        }
    };
    if tool == "step" && !is_step_code_binary(&preferred) {
        return Ok(None);
    }
    Ok(Some(ResolvedPathDefault {
        launcher: preferred,
        real,
    }))
}

#[cfg(target_os = "windows")]
pub(super) fn resolve_path_default(
    tool: &str,
    deadline: Option<CommandDeadline>,
) -> Result<Option<std::path::PathBuf>, String> {
    Ok(resolve_path_default_entry(tool, deadline)?.map(|entry| entry.real))
}

/// 升级预检/冲突诊断的单条子进程探测预算。枚举会对每个工具开一次登录 shell、对每处
/// 安装跑一次 `--version`，任何一条挂死（.zshrc 阻塞、nvm shim 指向已删除的 node 等）
/// 都会卡住整个"全部升级"预检——到点整组击杀，该条按探测失败降级，预检继续。
pub(super) const INSTALL_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// 安装枚举 `--version` 探测的基础 PATH（候选目录再前置在它前面）：登录 shell 的 PATH 在前、
/// 继承的 PATH 垫底。Finder 启动时继承的是 launchd 的窄 PATH，`#!/usr/bin/env node` 的 npm
/// 启动器只要所在目录里没有 node 就 exit 127，健康的安装被标成「无法运行」（#9810）；运行时
/// 命令（#8653）、Codex 模型目录探测（#9764）早已这样补。解析不到登录 shell 时沿用继承的 PATH。
/// 拼接用 `OsString`，继承 PATH 里的非 UTF-8 段原样保留。
#[cfg(all(test, not(target_os = "windows")))]
fn install_probe_base_path(
    login_path: Option<&str>,
    inherited: &std::ffi::OsStr,
) -> std::ffi::OsString {
    let Some(login_path) = login_path.filter(|path| !path.is_empty()) else {
        return inherited.to_os_string();
    };
    let mut path = std::ffi::OsString::from(login_path);
    if !inherited.is_empty() {
        path.push(":");
        path.push(inherited);
    }
    path
}

const TOOL_PROBE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(30);
const TOOL_PROBE_CACHE_MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ToolProbeKey {
    env_gen: u64,
    real_path: PathBuf,
    launcher_name: Option<std::ffi::OsString>,
    mtime_nanos: Option<u128>,
    len: u64,
    arg: &'static str,
    new_path: std::ffi::OsString,
}

#[derive(Clone)]
struct ToolProbeEntry {
    checked_at: std::time::Instant,
    output: std::process::Output,
}

type ToolProbeFlightSlot = Arc<(
    std::sync::Mutex<Option<Result<std::process::Output, String>>>,
    std::sync::Condvar,
)>;

struct ToolProbeCacheState {
    entries: std::collections::HashMap<ToolProbeKey, ToolProbeEntry>,
    in_flight: std::collections::HashMap<ToolProbeKey, ToolProbeFlightSlot>,
}

static TOOL_PROBE_CACHE: std::sync::LazyLock<std::sync::Mutex<ToolProbeCacheState>> =
    std::sync::LazyLock::new(|| {
        std::sync::Mutex::new(ToolProbeCacheState {
            entries: std::collections::HashMap::new(),
            in_flight: std::collections::HashMap::new(),
        })
    });

#[cfg(not(target_os = "windows"))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MiseShimCacheKey {
    env_gen: u64,
    tool: String,
    real_path: PathBuf,
    mtime_nanos: Option<u128>,
    len: u64,
}

#[cfg(not(target_os = "windows"))]
struct MiseShimCacheEntry {
    checked_at: std::time::Instant,
    target: Option<PathBuf>,
}

#[cfg(not(target_os = "windows"))]
type MiseShimFlightSlot = Arc<(
    std::sync::Mutex<Option<Option<PathBuf>>>,
    std::sync::Condvar,
)>;

#[cfg(not(target_os = "windows"))]
struct MiseShimCacheState {
    entries: std::collections::HashMap<MiseShimCacheKey, MiseShimCacheEntry>,
    in_flight: std::collections::HashMap<MiseShimCacheKey, MiseShimFlightSlot>,
}

#[cfg(not(target_os = "windows"))]
static MISE_SHIM_CACHE: std::sync::LazyLock<std::sync::Mutex<MiseShimCacheState>> =
    std::sync::LazyLock::new(|| {
        std::sync::Mutex::new(MiseShimCacheState {
            entries: std::collections::HashMap::new(),
            in_flight: std::collections::HashMap::new(),
        })
    });

fn clear_tool_probe_caches() {
    let mut cache = TOOL_PROBE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.entries.clear();
    drop(cache);
    #[cfg(not(target_os = "windows"))]
    {
        let mut mise = MISE_SHIM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        mise.entries.clear();
    }
}

fn file_mtime_nanos_and_len(path: &Path) -> Option<(Option<u128>, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    let mtime_nanos = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    Some((mtime_nanos, metadata.len()))
}

fn tool_probe_key(
    env_gen: u64,
    tool_path: &Path,
    arg: &'static str,
    new_path: &std::ffi::OsStr,
) -> Option<ToolProbeKey> {
    let real_path = std::fs::canonicalize(tool_path).ok()?;
    let (mtime_nanos, len) = file_mtime_nanos_and_len(&real_path)?;
    Some(ToolProbeKey {
        env_gen,
        real_path,
        launcher_name: tool_path.file_name().map(std::ffi::OsStr::to_os_string),
        mtime_nanos,
        len,
        arg,
        new_path: new_path.to_os_string(),
    })
}

struct ToolProbeFlightGuard {
    key: ToolProbeKey,
    slot: ToolProbeFlightSlot,
    completed: bool,
}

impl ToolProbeFlightGuard {
    fn finish(mut self, result: &Result<std::process::Output, String>) {
        self.completed = true;
        {
            let mut cache = TOOL_PROBE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.in_flight.remove(&self.key);
            // 仅缓存零退出码成功结果；非零退出可能是冷启动争抢或瞬态失败，不写入缓存以免架空前端 2 秒补查。
            if let Some(output) = result.as_ref().ok().filter(|out| out.status.success()) {
                if host_env_generation() == self.key.env_gen {
                    if cache.entries.len() >= TOOL_PROBE_CACHE_MAX_ENTRIES {
                        cache
                            .entries
                            .retain(|_, entry| entry.checked_at.elapsed() < TOOL_PROBE_CACHE_TTL);
                    }
                    if cache.entries.len() >= TOOL_PROBE_CACHE_MAX_ENTRIES {
                        cache.entries.clear();
                    }
                    cache.entries.insert(
                        self.key.clone(),
                        ToolProbeEntry {
                            checked_at: std::time::Instant::now(),
                            output: output.clone(),
                        },
                    );
                }
            }
        }
        let (lock, cvar) = &*self.slot;
        let mut slot_result = lock.lock().unwrap_or_else(|e| e.into_inner());
        *slot_result = Some(result.clone());
        cvar.notify_all();
    }
}

impl Drop for ToolProbeFlightGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        {
            let mut cache = TOOL_PROBE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.in_flight.remove(&self.key);
        }
        let (lock, cvar) = &*self.slot;
        let mut slot_result = lock.lock().unwrap_or_else(|e| e.into_inner());
        if slot_result.is_none() {
            *slot_result = Some(Err("probe task panicked".to_string()));
        }
        cvar.notify_all();
    }
}

fn run_probe_command_cached(
    env_gen: u64,
    tool_path: &Path,
    arg: &'static str,
    new_path: &std::ffi::OsStr,
    deadline: Option<CommandDeadline>,
    run: impl FnOnce() -> Result<std::process::Output, String>,
) -> Result<std::process::Output, String> {
    let Some(key) = tool_probe_key(env_gen, tool_path, arg, new_path) else {
        return run();
    };
    enum Lookup {
        Hit(std::process::Output),
        Wait(ToolProbeFlightSlot),
        Lead(ToolProbeFlightGuard),
    }
    let lookup = {
        let mut cache = TOOL_PROBE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.entries.get(&key) {
            if entry.checked_at.elapsed() < TOOL_PROBE_CACHE_TTL {
                Lookup::Hit(entry.output.clone())
            } else {
                cache.entries.remove(&key);
                let slot = Arc::new((std::sync::Mutex::new(None), std::sync::Condvar::new()));
                cache.in_flight.insert(key.clone(), Arc::clone(&slot));
                Lookup::Lead(ToolProbeFlightGuard {
                    key,
                    slot,
                    completed: false,
                })
            }
        } else if let Some(slot) = cache.in_flight.get(&key) {
            Lookup::Wait(Arc::clone(slot))
        } else {
            let slot = Arc::new((std::sync::Mutex::new(None), std::sync::Condvar::new()));
            cache.in_flight.insert(key.clone(), Arc::clone(&slot));
            Lookup::Lead(ToolProbeFlightGuard {
                key,
                slot,
                completed: false,
            })
        }
    };
    match lookup {
        Lookup::Hit(output) => Ok(output),
        Lookup::Wait(slot) => {
            let (lock, cvar) = &*slot;
            let mut result = lock.lock().unwrap_or_else(|e| e.into_inner());
            while result.is_none() {
                match deadline {
                    Some(d) => {
                        let remaining = d.remaining()?;
                        let (guard, timeout) = cvar
                            .wait_timeout(result, remaining)
                            .unwrap_or_else(|e| e.into_inner());
                        result = guard;
                        if result.is_none() && timeout.timed_out() {
                            return Err(d.timeout_error());
                        }
                    }
                    None => {
                        result = cvar.wait(result).unwrap_or_else(|e| e.into_inner());
                    }
                }
            }
            result
                .clone()
                .unwrap_or_else(|| Err("probe task ended without result".to_string()))
        }
        Lookup::Lead(guard) => {
            let result = run();
            guard.finish(&result);
            result
        }
    }
}

pub(super) fn run_probe_version_command(
    tool_path: &Path,
    #[cfg(windows)] new_path: &str,
    #[cfg(not(windows))] new_path: &std::ffi::OsStr,
    deadline: Option<CommandDeadline>,
) -> Result<std::process::Output, String> {
    run_probe_command(tool_path, "--version", new_path, deadline)
}

/// 带超时的 CLI 探测（非 Windows），自动走进程内 TTL + 单飞缓存。
/// 与 `scan_cli_version` 的裸 `output()` 不同：stdin 显式置 null、经
/// `isolate_child_process_group` 进独立会话，超时可整组击杀。
/// `new_path` 取 `&OsStr` 而非 `&str`：与 `prepend_search_dir_to_path` 同一约定，
/// 非 UTF-8 的 PATH 段不能在传递途中被有损转换丢弃。
#[cfg(not(target_os = "windows"))]
fn run_probe_command(
    tool_path: &Path,
    arg: &'static str,
    new_path: &std::ffi::OsStr,
    deadline: Option<CommandDeadline>,
) -> Result<std::process::Output, String> {
    // 使用 snapshot 自带的 generation，避免与并发失效之间的 TOCTOU 竞态。
    let env = host_env_snapshot();
    run_probe_command_cached(env.generation, tool_path, arg, new_path, deadline, || {
        use std::process::{Command, Stdio};

        let mut cmd = Command::new(tool_path);
        cmd.arg(arg)
            .env("PATH", new_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(login_env) = env.login_shell.as_ref() {
            apply_login_shell_vars(&mut cmd, &login_env.vars);
        }
        if verified_volta_manager(tool_path).is_some() {
            let root = effective_volta_home().ok_or("Cannot verify the configured Volta home")?;
            cmd.env("VOLTA_HOME", root);
        }
        isolate_child_process_group(&mut cmd);
        let child = cmd.spawn().map_err(|e| e.to_string())?;
        wait_child_output(child, deadline)
    })
}

/// 带超时的 CLI 探测（Windows），自动走进程内 TTL + 单飞缓存。命令构造与
/// `run_windows_tool_version_command` 完全一致（.cmd/.bat 经 `cmd /C call`、其余直连），
/// 但改 spawn + `wait_child_output`：挂死的 .cmd shim / CLI 到点由
/// `terminate_child_tree`（taskkill /T /F）整树击杀，预检不再被单个候选卡死。
#[cfg(target_os = "windows")]
fn run_probe_command(
    tool_path: &Path,
    arg: &'static str,
    new_path: &str,
    deadline: Option<CommandDeadline>,
) -> Result<std::process::Output, String> {
    let env = host_env_snapshot();
    run_probe_command_cached(
        env.generation,
        tool_path,
        arg,
        std::ffi::OsStr::new(new_path),
        deadline,
        || {
            use std::process::Stdio;

            let mut cmd = build_windows_tool_command(tool_path, &[arg], new_path);
            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let child = cmd.spawn().map_err(|e| e.to_string())?;
            wait_child_output(child, deadline)
        },
    )
}

/// 工具的一处安装位置：只定位，不跑 `--version`。
pub(super) struct LocatedInstall {
    /// 候选入口路径（mise shim 已换成真身）。
    pub(super) path: std::path::PathBuf,
    /// canonicalize 后的真身路径，去重与默认判定都按它。
    pub(super) real: std::path::PathBuf,
    pub(super) source: &'static str,
    pub(super) is_path_default: bool,
}

/// 定位工具的所有安装（不短路、不跑 `--version`）：搜索目录与 `scan_cli_version` 共用
/// `tool_search_paths`，按真身去重，并做和诊断 / 升级预检一样的校正——Windows 上
/// Hermes 被 PATHEXT 遮住的旧入口不算（#8839）、mise shim 换成真身（#9515）、命令行默认
/// 那处（登录 shell `command -v` / Windows `where`）标出来并排最前。
///
/// 第二个返回值是解析到的命令行默认入口真身（可能不在搜索目录里，例如只在登录 shell
/// PATH 里的 asdf、pnpm 全局安装）；只有未找到安装且专属目录无法读取时才返回错误。
fn locate_tool_installations(
    tool: &str,
    only_path: Option<&Path>,
) -> (Vec<LocatedInstall>, Option<PathBuf>, Option<String>) {
    let search_paths = tool_search_paths(tool);
    // 登录 shell 可能阻塞。解析超时只丢失默认入口标记，不影响独立的目录扫描。
    let deadline = CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT));
    let path_default = resolve_path_default_entry(tool, deadline);
    locate_tool_installations_in(tool, search_paths, path_default, only_path)
}

fn locate_tool_installations_in(
    tool: &str,
    search: ToolSearchPaths,
    path_default: Result<Option<ResolvedPathDefault>, String>,
    only_path: Option<&Path>,
) -> (Vec<LocatedInstall>, Option<PathBuf>, Option<String>) {
    let mut search_paths: Vec<_> = search.dirs.into_iter().collect();
    let entry = path_default.ok().flatten();
    let mut discovery_error = None;
    #[cfg(not(target_os = "windows"))]
    if let Some(dir) = entry.as_ref().and_then(|entry| entry.launcher.parent()) {
        if !search_paths.iter().any(|path| path == dir) {
            search_paths.push(dir.to_path_buf());
        }
    }
    let mut path_default = entry.map(|entry| entry.real);

    // The GUI PATH can omit the desktop CLI selected by a login shell.
    if let Some(dir) = path_default
        .as_deref()
        .filter(|path| desktop_managed_codex_cli(tool, path))
        .and_then(Path::parent)
    {
        if !search_paths.iter().any(|path| path == dir) {
            search_paths.push(dir.to_path_buf());
        }
    }
    if tool == "step" {
        path_default = path_default.filter(|p| is_step_code_binary(p));
    }

    let mut seen: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();
    let mut installs: Vec<LocatedInstall> = Vec::new();
    #[cfg(target_os = "windows")]
    let (pathext, nvm_active) = {
        let env = host_env_snapshot();
        (env.pathext.clone(), env.nvm_active_version_dir.clone())
    };

    for dir in &search_paths {
        for tool_path in tool_executable_candidates(tool, dir) {
            // 与 scan_cli_version 一致，只认文件，同名目录不算一处安装
            match tool_path_is_file(&tool_path) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    if search.dedicated.contains(dir) {
                        discovery_error.get_or_insert(error);
                    }
                    continue;
                }
            }
            // Hermes 发布启动器时换成 .exe 不会删掉旧的 .cmd，两者同在它自己的 bin 目录，
            // 只算命令行实际命中的那个（#8839）。其他工具同目录并存可能是两处真实安装
            // （如 npm prefix 与原生安装同目录），保持分开列出。
            #[cfg(target_os = "windows")]
            if tool == "hermes" && shadowed_by_pathext_sibling(&tool_path, pathext.as_deref()) {
                continue;
            }
            // canonicalize 解析软链后去重：/opt/homebrew/bin/x → Cellar/...、nvm shim 等
            // 多个入口可能指向同一真实文件，只算一处安装。
            let real = std::fs::canonicalize(&tool_path).unwrap_or_else(|_| tool_path.clone());
            let (tool_path, real) = resolve_mise_shim_install(
                tool,
                tool_path,
                real,
                &mut path_default,
                CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
            );
            #[cfg(target_os = "windows")]
            let (tool_path, real) = resolve_nvm_windows_proxy_install(
                tool,
                tool_path,
                real,
                nvm_active.as_deref(),
                &search_paths,
                &mut path_default,
            );
            #[cfg(target_os = "windows")]
            let (tool_path, real) = resolve_windows_forwarder_install(
                tool,
                tool_path,
                real,
                &search_paths,
                &mut path_default,
            );
            if only_path.is_some_and(|path| path != tool_path) || !seen.insert(real.clone()) {
                continue;
            }
            if tool == "step" && !is_step_code_binary(&tool_path) {
                continue;
            }
            let source = infer_install_source_for_install(tool, &tool_path, &real);
            installs.push(LocatedInstall {
                path: tool_path,
                real,
                source,
                // 循环结束后统一标：默认入口可能在后面才被 mise shim 换成真身。
                is_path_default: false,
            });
        }
    }

    for install in &mut installs {
        install.is_path_default = path_default.as_ref() == Some(&install.real);
    }
    // PATH 默认那处排最前，UI 一眼看到"命令行默认用的是哪处"。
    installs.sort_by_key(|i| std::cmp::Reverse(i.is_path_default));
    if let Some(error) = &discovery_error {
        log_tool_discovery_error(tool, error);
    }
    // A readable copy remains available for updates and uninstalls (#8362).
    if !installs.is_empty() {
        discovery_error = None;
    }
    (installs, path_default, discovery_error)
}

/// NVM for Windows 2.x 的 shim 模式给每个全局 CLI 在 `<nvm>\.shim`（PATH 上是指向它的
/// `.nodejs` 目录联接）放一份 `<nvm>\proxy.exe` 的拷贝，运行时转发到某个
/// `<nvm>\installs\v<版本>` 下的真实入口。拷贝不是软链，canonicalize 去不了重，于是和
/// npm 入口算成两处安装（#10710）。返回这类代理所属的 nvm 根目录；只认与根目录
/// `proxy.exe` 逐字节相同的 `.exe`，其它文件一律不算。
#[cfg(any(target_os = "windows", test))]
pub(super) fn nvm_windows_proxy_root(launcher: &Path, real: &Path) -> Option<std::path::PathBuf> {
    const MAX_PROXY_BYTES: u64 = 64 * 1024 * 1024;
    if !launcher
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    // 从入口（`.nodejs\x.exe`）而不是真身取根目录：真身带 `\\?\` 前缀，拼出的
    // `installs` 入口会原样进界面和探测命令。
    let root = launcher.parent()?.parent()?;
    let proxy = root.join("proxy.exe");
    let len = std::fs::metadata(real).ok()?.len();
    if len == 0 || len > MAX_PROXY_BYTES || std::fs::metadata(&proxy).ok()?.len() != len {
        return None;
    }
    (std::fs::read(real).ok()? == std::fs::read(&proxy).ok()?).then(|| root.to_path_buf())
}

/// NVM for Windows 2.x 当前启用的 Node 版本目录，取自它自己的设置（代理也读这两个值）：
/// `InstallRoot` 缺省是 `%LOCALAPPDATA%\Author Software\nvm\installs`。
#[cfg(target_os = "windows")]
pub(super) fn nvm_windows_active_version_dir() -> Option<std::path::PathBuf> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};

    let settings = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Author Software\\Preferences\\nvm")
        .ok()?;
    let version: String = settings.get_value("ActiveVersion").ok()?;
    let root = settings
        .get_value::<String, _>("InstallRoot")
        .ok()
        .filter(|root| !root.trim().is_empty())
        .unwrap_or_else(|| "%LOCALAPPDATA%\\Author Software\\nvm\\installs".to_owned());
    nvm_windows_version_dir(Path::new(expand_env_chars(&root).trim()), &version)
}

/// `<root>\v<版本>`；`version` 带不带 `v` 都行。`root` 不是绝对路径（变量没展开）、不是版本号
/// 或目录不存在时返回 None。
#[cfg(any(target_os = "windows", test))]
fn nvm_windows_version_dir(root: &Path, version: &str) -> Option<std::path::PathBuf> {
    let version = version.trim().trim_start_matches(['v', 'V']);
    if !root.is_absolute()
        || !version.starts_with(|c: char| c.is_ascii_digit())
        || version.contains(['/', '\\'])
    {
        return None;
    }
    Some(root.join(format!("v{version}"))).filter(|dir| dir.is_dir())
}

/// 代理转发到的真实入口。代理只在当前启用的版本目录里找命令，所以 `active`
/// （[`nvm_windows_active_version_dir`]）里装了该工具就是它（和搜索目录一样 `.cmd` 优先），
/// 没装就是 None，不去别的版本里找。读不到启用版本时才靠推断：nvm 根目录 `installs` 下恰好只有一个版本装了该工具，且那个
/// 版本目录就在搜索目录里（PATH 或当前 Node 的 `npm prefix -g`）时取那处，路径按搜索目录
/// 的写法返回；`npm prefix -g` 没查到时这条路走不通（#10995）。返回 None 时代理照旧单独
/// 列出。
#[cfg(any(target_os = "windows", test))]
pub(super) fn nvm_windows_proxy_target(
    tool: &str,
    launcher: &Path,
    real: &Path,
    active: Option<&Path>,
    search_paths: &[std::path::PathBuf],
) -> Option<std::path::PathBuf> {
    let root = nvm_windows_proxy_root(launcher, real)?;
    let installed_in = |dir: &Path| {
        tool_executable_candidates(tool, dir)
            .into_iter()
            .find(|path| path.is_file())
    };
    if let Some(active) = active {
        return installed_in(active);
    }
    let mut targets = std::fs::read_dir(root.join("installs"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|dir| dir.is_dir())
        .filter_map(|dir| installed_in(&dir));
    let target = match (targets.next(), targets.next()) {
        (Some(target), None) => target,
        _ => return None,
    };
    let version_dir = std::fs::canonicalize(target.parent()?).ok()?;
    let dir = search_paths
        .iter()
        .find(|dir| std::fs::canonicalize(dir).ok().as_ref() == Some(&version_dir))?;
    Some(dir.join(target.file_name()?))
}

/// 把 NVM for Windows 2.x 的代理换成它转发到的真实入口再去重（同 mise shim，#9515），
/// 命令行默认入口若是代理也一并换掉。不是代理或判断不了时原样返回。
#[cfg(any(target_os = "windows", test))]
fn resolve_nvm_windows_proxy_install(
    tool: &str,
    tool_path: std::path::PathBuf,
    real: std::path::PathBuf,
    active: Option<&Path>,
    search_paths: &[std::path::PathBuf],
    path_default: &mut Option<std::path::PathBuf>,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let Some(target) = nvm_windows_proxy_target(tool, &tool_path, &real, active, search_paths)
    else {
        return (tool_path, real);
    };
    let target_real = std::fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
    if path_default.as_ref() == Some(&real) {
        *path_default = Some(target_real.clone());
    }
    (target, target_real)
}

/// 在执行安装前重新检查，避免页面加载后路径失效，误装第二份。
pub(super) fn ensure_installation_scan_complete(tool: &str) -> Result<(), String> {
    let (_, _, error) = locate_tool_installations(tool, None);
    match error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// 只做转发的 `.cmd` 里写的目标路径：除 `@echo off` 外只有一行
/// `"<绝对路径>" %*`。多一个参数就可能是另一处安装（`"node.exe" "a\cli.js" %*`），
/// 其余写法（npm 启动器的控制流、相对路径、多条命令）一律不认。
#[cfg(any(target_os = "windows", test))]
fn windows_forwarder_command(launcher: &Path) -> Option<std::path::PathBuf> {
    const MAX_FORWARDER_BYTES: u64 = 1024;
    if !launcher
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
        || std::fs::metadata(launcher).ok()?.len() > MAX_FORWARDER_BYTES
    {
        return None;
    }
    let script = decode_command_output(&std::fs::read(launcher).ok()?);
    let mut commands = script
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.trim().trim_start_matches('@').trim_start())
        .filter(|line| !line.is_empty() && !line.eq_ignore_ascii_case("echo off"));
    let (Some(command), None) = (commands.next(), commands.next()) else {
        return None;
    };
    let target = command
        .strip_prefix('"')?
        .strip_suffix("%*")?
        .trim_end()
        .strip_suffix('"')?;
    (!target.contains('"') && Path::new(target).is_absolute()).then(|| target.into())
}

/// 转发壳（见 [`windows_forwarder_command`]）运行的那处安装，返回入口和真身。目标必须是
/// 搜索目录里同一工具的另一处入口，路径按搜索目录的写法返回；不是就返回 None，壳照旧单独
/// 列出；目标还是转发壳时也不认。只按路径文本比对，不去访问脚本里写的路径（可能是连不上的网络共享）。
#[cfg(any(target_os = "windows", test))]
pub(super) fn windows_forwarder_target(
    tool: &str,
    launcher: &Path,
    search_paths: &[std::path::PathBuf],
) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let normalize = |path: &Path| PathBuf::from(path.to_string_lossy().to_ascii_lowercase());
    let target = normalize(&windows_forwarder_command(launcher)?);
    let entry = search_paths
        .iter()
        .flat_map(|dir| tool_executable_candidates(tool, dir))
        .find(|path| normalize(path) == target && path.is_file())
        .filter(|path| windows_forwarder_command(path).is_none())?;
    let real = std::fs::canonicalize(&entry).ok()?;
    Some((entry, real))
}

/// 用户或其他工具放在别的目录里的转发壳是普通文本文件，canonicalize 去不了重，会和它运行的
/// 那处算成两处安装（#8259）。同 mise shim、NVM 代理，先换成目标再去重，命令行默认入口若是
/// 壳也一并换掉。
#[cfg(any(target_os = "windows", test))]
fn resolve_windows_forwarder_install(
    tool: &str,
    tool_path: std::path::PathBuf,
    real: std::path::PathBuf,
    search_paths: &[std::path::PathBuf],
    path_default: &mut Option<std::path::PathBuf>,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let Some((target, target_real)) = windows_forwarder_target(tool, &tool_path, search_paths)
    else {
        return (tool_path, real);
    };
    if path_default.as_ref() == Some(&real) {
        *path_default = Some(target_real.clone());
    }
    (target, target_real)
}

/// 枚举工具在系统中的所有安装（不短路），并对每个去重后的真实可执行文件都跑一次
/// `--version`，从而能发现"升级写入 A 处、PATH 实际用 B 处"。定位见
/// [`locate_tool_installations`]。
pub(super) fn enumerate_tool_installations(tool: &str) -> Result<Vec<ToolInstallation>, String> {
    enumerate_tool_installations_at(tool, None)
}

pub(super) fn enumerate_tool_installations_at(
    tool: &str,
    only_path: Option<&Path>,
) -> Result<Vec<ToolInstallation>, String> {
    let (located, _, error) = locate_tool_installations(tool, only_path);
    if let Some(error) = error {
        return Err(error);
    }
    Ok(probe_tool_installations(tool, located))
}

fn probe_tool_installations(tool: &str, located: Vec<LocatedInstall>) -> Vec<ToolInstallation> {
    if located.is_empty() {
        return Vec::new();
    }
    let env = host_env_snapshot();
    #[cfg(target_os = "windows")]
    let current_path = env.effective_path.clone();
    #[cfg(not(target_os = "windows"))]
    let current_path = env.merged_path.clone();

    located
        .into_iter()
        .filter_map(|install| {
            // 探测时把入口所在目录前置到 PATH（mise shim 换成真身后就是真身的 bin 目录：
            // `#!/usr/bin/env node` 入口若仍走 shims 目录里的 node，会在 GUI 的工作目录下
            // 重新选版本，可能找不到或选错 Node）。
            let dir = install.path.parent().unwrap_or(Path::new(""));
            #[cfg(target_os = "windows")]
            let new_path = {
                let dir = windows_shell_compatible_path(dir);
                merge_path_segments_win(&[&dir.to_string_lossy(), &current_path])
            };
            #[cfg(not(target_os = "windows"))]
            let new_path = prepend_search_dir_to_path(dir, &current_path);

            let output = run_probe_version_command(
                &install.path,
                &new_path,
                CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
            );

            let (version, runnable, error, exited_with_error) = match output {
                Ok(out) if out.status.success() => {
                    let stdout = decode_command_output(&out.stdout).trim().to_string();
                    let stderr = decode_command_output(&out.stderr).trim().to_string();
                    if is_foreign_tool_version_output(tool, &stdout)
                        || is_foreign_tool_version_output(tool, &stderr)
                    {
                        return None;
                    }
                    match parse_tool_version_output(tool, &stdout, &stderr) {
                        Some(version) => (Some(version), true, None, false),
                        None => (
                            None,
                            false,
                            Some("Cannot verify the reported CLI version.".into()),
                            false,
                        ),
                    }
                }
                Ok(out) => {
                    let stderr = decode_command_output(&out.stderr).trim().to_string();
                    let stdout = decode_command_output(&out.stdout).trim().to_string();
                    let detail = if stderr.is_empty() { stdout } else { stderr };
                    let detail = detail.trim();
                    if is_foreign_tool_version_output(tool, detail) {
                        return None;
                    }
                    let error = if detail.is_empty() {
                        None
                    } else {
                        Some(version_probe_error(detail))
                    };
                    #[cfg(target_os = "windows")]
                    if is_windows_command_script(&install.path) {
                        log_windows_version_probe_failure(
                            tool,
                            &install.path,
                            Some(out.status),
                            &new_path,
                            error.as_deref().unwrap_or(""),
                        );
                    }
                    (None, false, error, true)
                }
                Err(e) => {
                    #[cfg(target_os = "windows")]
                    if is_windows_command_script(&install.path) {
                        log_windows_version_probe_failure(tool, &install.path, None, &new_path, &e);
                    }
                    (None, false, Some(e), false)
                }
            };

            Some(ToolInstallation {
                path: install.path.display().to_string(),
                version,
                runnable,
                error,
                exited_with_error,
                source: install.source.to_string(),
                is_path_default: install.is_path_default,
                // 复用定位时已 canonicalize 的真身，避免下游 installs_anchored_command
                // 再 canonicalize 一遍同一文件。
                real: install.real,
            })
        })
        .collect()
}

/// 「应用」页安装概览里的一处安装：只有路径和来源，不跑命令。
#[derive(Debug, serde::Serialize)]
pub(super) struct ToolInstallLocation {
    path: String,
    source: &'static str,
    is_path_default: bool,
}

/// 「应用」页打开时的安装概览：和诊断 / 升级预检同一份定位（同样的去重与默认判定），
/// 但不对每处安装跑 `--version`。命令行默认入口不在搜索目录里时（只在登录 shell PATH
/// 里的 asdf、pnpm 全局、自定义 npm prefix 等）也列出来，免得装了的工具先被归进「未安装」。
pub(super) fn list_tool_install_locations(
    tool: &str,
) -> (Vec<ToolInstallLocation>, Option<String>) {
    let (located, path_default, discovery_error) = locate_tool_installations(tool, None);
    tool_install_locations(tool, located, path_default, discovery_error)
}

fn tool_install_locations(
    tool: &str,
    located: Vec<LocatedInstall>,
    path_default: Option<PathBuf>,
    mut discovery_error: Option<String>,
) -> (Vec<ToolInstallLocation>, Option<String>) {
    let mut locations: Vec<ToolInstallLocation> = Vec::with_capacity(located.len() + 1);
    if let Some(default) = path_default
        .filter(|path| path.is_file() && !located.iter().any(|install| &install.real == path))
    {
        discovery_error = None;
        // 默认入口是 canonicalize 过的真身，Windows 上带 `\\?\` 前缀，展示时去掉。
        #[cfg(target_os = "windows")]
        let shown = windows_shell_compatible_path(&default);
        #[cfg(not(target_os = "windows"))]
        let shown = default.clone();
        locations.push(ToolInstallLocation {
            source: infer_install_source_for_install(tool, &default, &default),
            path: shown.display().to_string(),
            is_path_default: true,
        });
    }
    locations.extend(located.into_iter().map(|install| ToolInstallLocation {
        path: install.path.display().to_string(),
        source: install.source,
        is_path_default: install.is_path_default,
    }));
    (locations, discovery_error)
}

/// mise 的 shim 是指向 mise 本体的软链，canonicalize 只能解析到 mise（Homebrew 装的 mise
/// 还会落进 Cellar 被标成 homebrew），和它调度的 `installs/node/<版本>/bin/<tool>` 算成两处
/// 安装（#9515）。换成 mise 自己说的真身（入口与真身一起换）再去重；shim 模式下登录 shell
/// 的默认入口也是 mise 本体，一并换成真身。不是 mise shim 或解析不了时原样返回。
#[cfg(not(target_os = "windows"))]
pub(super) fn resolve_mise_shim_install(
    tool: &str,
    tool_path: std::path::PathBuf,
    real: std::path::PathBuf,
    path_default: &mut Option<std::path::PathBuf>,
    deadline: Option<CommandDeadline>,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let Some(target) = mise_shim_target(tool, &tool_path, &real, deadline) else {
        return (tool_path, real);
    };
    let target_real = std::fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
    if path_default.as_ref() == Some(&real) {
        *path_default = Some(target_real.clone());
    }
    (target, target_real)
}

#[cfg(target_os = "windows")]
pub(super) fn resolve_mise_shim_install(
    _tool: &str,
    tool_path: std::path::PathBuf,
    real: std::path::PathBuf,
    _path_default: &mut Option<std::path::PathBuf>,
    _deadline: Option<CommandDeadline>,
) -> (std::path::PathBuf, std::path::PathBuf) {
    (tool_path, real)
}
/// 从枚举结果里取"命令行实际命中的那处"：优先 `is_path_default`；否则（解析不到
/// PATH 默认、但只有一处）取唯一那处；多处且无默认标记 → None（无从锚定）。
///
/// 全平台共用——POSIX 和 Windows 版的 `anchored_command_from_paths` 都通过
/// `installs_anchored_command` 调它,取默认那处再 canonicalize 拿真身。
pub(super) fn default_install(installs: &[ToolInstallation]) -> Option<&ToolInstallation> {
    installs.iter().find(|i| i.is_path_default).or_else(|| {
        if installs.len() == 1 {
            installs.first()
        } else {
            None
        }
    })
}

/// A saved launcher is eligible only if it is still discoverable for this tool.
pub(super) fn is_discovered_tool_launcher(tool: &str, path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    if build_tool_search_paths(tool).iter().any(|dir| {
        tool_executable_candidates(tool, dir)
            .iter()
            .any(|candidate| {
                if candidate == path {
                    return true;
                }
                let real = std::fs::canonicalize(candidate).unwrap_or_else(|_| candidate.clone());
                let (resolved, _) = resolve_mise_shim_install(
                    tool,
                    candidate.clone(),
                    real,
                    &mut None,
                    CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
                );
                resolved == path
            })
    }) {
        return true;
    }
    #[cfg(not(target_os = "windows"))]
    return resolve_path_default_entry(
        tool,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .ok()
    .flatten()
    .is_some_and(|entry| entry.launcher == path);
    #[cfg(target_os = "windows")]
    false
}

#[derive(Debug)]
pub(crate) enum CliLookupError {
    Missing,
    Disabled,
    Unrunnable,
    Ambiguous,
    Probe(String),
}

impl CliLookupError {
    pub(crate) fn into_message(self, tool: &str) -> String {
        match self {
            Self::Missing => format!("{tool} is not installed"),
            Self::Disabled => {
                format!("No enabled installation of {tool} is available in CC Switch")
            }
            Self::Unrunnable => format!("No installed CLI for {tool} could run"),
            Self::Ambiguous => {
                format!("{tool} is installed but its default installation is ambiguous")
            }
            Self::Probe(message) => message,
        }
    }
}

pub(super) fn locate_default_tool(
    tool: &str,
    deadline: Option<CommandDeadline>,
) -> Result<std::path::PathBuf, String> {
    locate_enabled_tool(tool, deadline, &[], |_| true).map_err(|error| error.into_message(tool))
}

pub(super) fn locate_enabled_tool(
    tool: &str,
    deadline: Option<CommandDeadline>,
    disabled: &[PathBuf],
    is_runnable: impl FnMut(&Path) -> bool,
) -> Result<PathBuf, CliLookupError> {
    let lookup_deadline = if tool == "agy" {
        CommandDeadline::with_max_timeout(deadline, std::time::Duration::from_secs(2))
    } else {
        deadline
    };
    let path_default = match resolve_path_default_entry(tool, lookup_deadline) {
        Ok(entry) => entry,
        // A failed shell startup cannot invalidate an enabled native agy binary.
        // On Windows `where.exe` may also list an entry that cannot be resolved;
        // the search paths include PATH, so other readable copies stay usable.
        Err(_) if tool == "agy" || cfg!(target_os = "windows") => None,
        Err(error) => return Err(CliLookupError::Probe(error)),
    };
    locate_enabled_tool_in(
        tool,
        deadline,
        disabled,
        path_default,
        &build_tool_search_paths(tool),
        is_runnable,
    )
}

fn locate_enabled_tool_in(
    tool: &str,
    deadline: Option<CommandDeadline>,
    disabled: &[PathBuf],
    default_entry: Option<ResolvedPathDefault>,
    search_paths: &[PathBuf],
    mut is_runnable: impl FnMut(&Path) -> bool,
) -> Result<PathBuf, CliLookupError> {
    // 命令行默认入口是转发壳时直接用它运行的那处，和安装列表一致（#8259）。
    #[cfg(any(target_os = "windows", test))]
    let default_entry = default_entry.map(|entry| {
        windows_forwarder_target(tool, &entry.launcher, search_paths).map_or(
            entry,
            |(launcher, real)| ResolvedPathDefault { launcher, real },
        )
    });
    let mut saw_disabled = false;
    let default_entry =
        default_entry.filter(|entry| tool != "step" || is_step_code_binary(&entry.launcher));
    let mut seen = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    let mut mise_target = None;
    let mut path_default = default_entry.as_ref().map(|entry| entry.real.clone());
    for dir in search_paths {
        for launcher in tool_executable_candidates(tool, dir) {
            if !launcher.is_file() {
                continue;
            }
            // 转发壳不单独算候选，它运行的那处自己也在搜索目录里。
            #[cfg(target_os = "windows")]
            if windows_forwarder_target(tool, &launcher, search_paths).is_some() {
                continue;
            }
            if tool == "step" && !is_step_code_binary(&launcher) {
                continue;
            }
            let real = std::fs::canonicalize(&launcher).unwrap_or_else(|_| launcher.clone());
            let (candidate, target) = resolve_mise_shim_install(
                tool,
                launcher.clone(),
                real.clone(),
                &mut path_default,
                deadline,
            );
            if disabled.contains(&launcher)
                || disabled.contains(&real)
                || disabled.contains(&candidate)
                || disabled.contains(&target)
            {
                saw_disabled = true;
                continue;
            }
            if candidate != launcher && mise_target.is_none() {
                mise_target = Some(target.clone());
            }
            if seen.insert(target.clone()) {
                candidates.push((candidate, target));
            }
        }
    }

    let mut saw_unrunnable = false;
    if let (Some(path), Some(entry)) = (path_default, default_entry) {
        if disabled.contains(&path)
            || disabled.contains(&entry.launcher)
            || disabled.contains(&entry.real)
        {
            saw_disabled = true;
        } else {
            let launcher = if path == entry.real {
                &entry.launcher
            } else {
                &path
            };
            if is_runnable(launcher) {
                return Ok(launcher.to_path_buf());
            }
            saw_unrunnable = true;
            candidates.retain(|(_, target)| *target != path);
        }
    }
    let (mut standalone, mut desktop): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|(candidate, target)| !is_desktop_managed_cli(tool, candidate, target));
    standalone.retain(|(candidate, _)| {
        let runnable = is_runnable(candidate);
        saw_unrunnable |= !runnable;
        runnable
    });
    let candidates = if !standalone.is_empty() {
        standalone
    } else {
        desktop.retain(|(candidate, _)| {
            let runnable = is_runnable(candidate);
            saw_unrunnable |= !runnable;
            runnable
        });
        desktop
    };
    if candidates.len() > 1 {
        if let Some((candidate, _)) = candidates
            .iter()
            .find(|(_, target)| Some(target) == mise_target.as_ref())
        {
            return Ok(candidate.clone());
        }
    }

    match candidates.as_slice() {
        [(only, _)] => Ok(only.clone()),
        [] if saw_unrunnable => Err(CliLookupError::Unrunnable),
        [] if saw_disabled => Err(CliLookupError::Disabled),
        [] => Err(CliLookupError::Missing),
        _ => Err(CliLookupError::Ambiguous),
    }
}

/// Probe the candidate with the same PATH setup used by installation diagnostics.
pub(crate) fn cli_installation_is_runnable(path: &Path, deadline: Option<CommandDeadline>) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    let Some(deadline) = CommandDeadline::for_install_probe(deadline) else {
        return false;
    };
    let env = host_env_snapshot();
    #[cfg(target_os = "windows")]
    let probe_path = {
        let dir = windows_shell_compatible_path(dir);
        merge_path_segments_win(&[&dir.to_string_lossy(), &env.effective_path])
    };
    #[cfg(not(target_os = "windows"))]
    let probe_path = prepend_search_dir_to_path(dir, &env.merged_path);
    run_probe_version_command(path, &probe_path, Some(deadline))
        .is_ok_and(|output| output.status.success())
}

fn agy_version_probe_command(path: &Path) -> std::process::Command {
    let mut command = crate::agy_config::background_command(path);
    command.arg("--version");
    crate::agy_config::apply_neutral_current_dir(&mut command);
    crate::agy_config::isolate_windows_background_exe(&mut command, path);
    let mut command = command.into_std();
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(not(target_os = "windows"))]
    isolate_child_process_group(&mut command);
    command
}

/// Antigravity runtime selection must protect its version probe too, before
/// login/quota/model commands have a chance to apply their own protections.
pub(crate) fn agy_installation_is_runnable(path: &Path, deadline: Option<CommandDeadline>) -> bool {
    let Some(deadline) = CommandDeadline::for_install_probe(deadline) else {
        return false;
    };
    agy_version_probe_command(path)
        .spawn()
        .map_err(|error| error.to_string())
        .and_then(|child| wait_child_output(child, Some(deadline)))
        .is_ok_and(|output| output.status.success())
}

/// mise 的 shim 是指向 mise 本体的软链，canonicalize 后和它调度的真身不是同一个文件，
/// 按真身去重时 shim 与 `installs/node/<版本>/bin/<tool>` 会被算成两处安装。登录 shell
/// 问不出默认入口时，让 mise 自己说 shim 现在指向哪个文件（按用户的 mise 配置选版本，
/// 与终端里跑这个 shim 的结果一致），直接用那个真身。不是 mise shim 或解析失败返回 None。
#[cfg(not(target_os = "windows"))]
struct MiseShimFlightGuard {
    key: MiseShimCacheKey,
    slot: MiseShimFlightSlot,
    completed: bool,
}

#[cfg(not(target_os = "windows"))]
impl MiseShimFlightGuard {
    fn finish(mut self, target: &Option<PathBuf>, cacheable: bool) {
        self.completed = true;
        {
            let mut cache = MISE_SHIM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.in_flight.remove(&self.key);
            if cacheable && host_env_generation() == self.key.env_gen {
                if cache.entries.len() >= TOOL_PROBE_CACHE_MAX_ENTRIES {
                    cache
                        .entries
                        .retain(|_, entry| entry.checked_at.elapsed() < TOOL_PROBE_CACHE_TTL);
                }
                if cache.entries.len() >= TOOL_PROBE_CACHE_MAX_ENTRIES {
                    cache.entries.clear();
                }
                cache.entries.insert(
                    self.key.clone(),
                    MiseShimCacheEntry {
                        checked_at: std::time::Instant::now(),
                        target: target.clone(),
                    },
                );
            }
        }
        let (lock, cvar) = &*self.slot;
        let mut slot_result = lock.lock().unwrap_or_else(|e| e.into_inner());
        *slot_result = Some(target.clone());
        cvar.notify_all();
    }
}

#[cfg(not(target_os = "windows"))]
impl Drop for MiseShimFlightGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        {
            let mut cache = MISE_SHIM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.in_flight.remove(&self.key);
        }
        let (lock, cvar) = &*self.slot;
        let mut slot_result = lock.lock().unwrap_or_else(|e| e.into_inner());
        if slot_result.is_none() {
            *slot_result = Some(None);
        }
        cvar.notify_all();
    }
}

#[cfg(not(target_os = "windows"))]
fn mise_shim_target(
    tool: &str,
    candidate: &Path,
    real: &Path,
    deadline: Option<CommandDeadline>,
) -> Option<std::path::PathBuf> {
    use std::ffi::OsStr;
    use std::process::{Command, Stdio};

    let is_mise_shim = candidate.parent().and_then(Path::file_name) == Some(OsStr::new("shims"))
        && real.file_name() == Some(OsStr::new("mise"));
    if !is_mise_shim {
        return None;
    }

    let exec_mise_which = || -> (Option<PathBuf>, bool) {
        let mut cmd = Command::new(real);
        cmd.args(["which", tool])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // GUI 进程的工作目录是 `/`；在 home 下解析，与新开终端看到的 mise 配置一致。
        cmd.current_dir(crate::config::get_home_dir());
        isolate_child_process_group(&mut cmd);
        let Ok(child) = cmd.spawn() else {
            return (None, false);
        };
        let Ok(out) = wait_child_output(child, deadline) else {
            // 超时或读取失败属暂态错误，不写入缓存。
            return (None, false);
        };
        if !out.status.success() {
            // 非零退出可能是瞬态失败，仅在途共享、不写入缓存。
            return (None, false);
        }
        let raw = decode_command_output(&out.stdout);
        let target = first_abs_path_line(&raw)
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_file());
        (target, true)
    };

    let env_gen = host_env_snapshot().generation;
    let Some((mtime_nanos, len)) = file_mtime_nanos_and_len(real) else {
        return exec_mise_which().0;
    };
    let key = MiseShimCacheKey {
        env_gen,
        tool: tool.to_string(),
        real_path: real.to_path_buf(),
        mtime_nanos,
        len,
    };

    enum Lookup {
        Hit(Option<PathBuf>),
        Wait(MiseShimFlightSlot),
        Lead(MiseShimFlightGuard),
    }
    let lookup = {
        let mut cache = MISE_SHIM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.entries.get(&key) {
            if entry.checked_at.elapsed() < TOOL_PROBE_CACHE_TTL {
                Lookup::Hit(entry.target.clone())
            } else {
                cache.entries.remove(&key);
                let slot = Arc::new((std::sync::Mutex::new(None), std::sync::Condvar::new()));
                cache.in_flight.insert(key.clone(), Arc::clone(&slot));
                Lookup::Lead(MiseShimFlightGuard {
                    key,
                    slot,
                    completed: false,
                })
            }
        } else if let Some(slot) = cache.in_flight.get(&key) {
            Lookup::Wait(Arc::clone(slot))
        } else {
            let slot = Arc::new((std::sync::Mutex::new(None), std::sync::Condvar::new()));
            cache.in_flight.insert(key.clone(), Arc::clone(&slot));
            Lookup::Lead(MiseShimFlightGuard {
                key,
                slot,
                completed: false,
            })
        }
    };

    match lookup {
        Lookup::Hit(target) => target,
        Lookup::Wait(slot) => {
            let (lock, cvar) = &*slot;
            let mut result = lock.lock().unwrap_or_else(|e| e.into_inner());
            while result.is_none() {
                match deadline {
                    Some(d) => {
                        let Ok(remaining) = d.remaining() else {
                            return None;
                        };
                        let (guard, timeout) = cvar
                            .wait_timeout(result, remaining)
                            .unwrap_or_else(|e| e.into_inner());
                        result = guard;
                        if result.is_none() && timeout.timed_out() {
                            return None;
                        }
                    }
                    None => {
                        result = cvar.wait(result).unwrap_or_else(|e| e.into_inner());
                    }
                }
            }
            result.clone().flatten()
        }
        Lookup::Lead(guard) => {
            let (target, cacheable) = exec_mise_which();
            guard.finish(&target, cacheable);
            target
        }
    }
}

#[cfg(test)]
#[path = "tool_discovery/tests.rs"]
mod tests;
