//! Uninstall the detected installation, retaining configuration and user data.
//! Never fall back to a different package manager or delete an arbitrary directory.

use super::*;

/// Every detected installation with its own plan. The user picks one; the others stay.
pub(super) fn candidates(
    tool: &str,
    pref: Option<&WslShellPreferenceInput>,
) -> Result<Vec<ToolUninstallCandidate>, String> {
    #[cfg(target_os = "windows")]
    if let Some(distro) = wsl_distro_for_tool(tool) {
        let plan = wsl_plan(tool, &distro, pref)?;
        let install = ToolInstallation {
            path: plan.path.clone(),
            real: PathBuf::from(&plan.real_path),
            version: None,
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "wsl".into(),
            is_path_default: true,
        };
        return Ok(vec![ToolUninstallCandidate {
            install,
            plan: Some(plan),
            unavailable_reason: None,
            reinstalled_by_updater: false,
        }]);
    }
    let _ = pref;
    let installs = enumerate_tool_installations(tool)?;
    if installs.is_empty() {
        return Err(format!(
            "Cannot identify the installation of {} to uninstall. Check installations and try again.",
            tool_spec(tool).display_name
        ));
    }
    let has_grok_native = tool == "grok" && installs.iter().any(|i| known_native_install(tool, i));
    let grok_npm_mode = has_grok_native && grok_updater_uses_npm();
    Ok(installs
        .into_iter()
        .map(|install| {
            let (plan, unavailable_reason) = match plan_for_install(tool, &install) {
                Ok(plan) => (Some(plan), None),
                Err(reason) => (None, Some(reason)),
            };
            // `grok update` in npm mode reinstalls the global package next to the native one.
            let reinstalled_by_updater = grok_npm_mode
                && plan.as_ref().is_some_and(|plan| !plan.native)
                && install
                    .real
                    .to_string_lossy()
                    .replace('\\', "/")
                    .contains("/node_modules/");
            ToolUninstallCandidate {
                install,
                plan,
                unavailable_reason,
                reinstalled_by_updater,
            }
        })
        .collect())
}

fn grok_updater_uses_npm() -> bool {
    std::fs::read_to_string(crate::grok_config::get_grok_config_path())
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .is_some_and(|config| {
            config
                .get("cli")
                .and_then(|cli| cli.get("installer"))
                .and_then(toml::Value::as_str)
                == Some("npm")
        })
}

fn plan_for_install(tool: &str, inst: &ToolInstallation) -> Result<ToolUninstallPlan, String> {
    plan_and_removals(tool, inst).map(|(plan, _)| plan)
}

/// The plan plus, for native installs, the exact files it removes (the plan displays them).
fn plan_and_removals(
    tool: &str,
    inst: &ToolInstallation,
) -> Result<(ToolUninstallPlan, Vec<PathBuf>), String> {
    if desktop_managed_codex_cli(tool, &inst.real)
        || desktop_managed_agy_cli(tool, Path::new(&inst.path), &inst.real)
        || desktop_managed_opencode_cli(tool, Path::new(&inst.path), &inst.real)
    {
        return Err("This CLI is managed by the desktop application.".to_string());
    }
    let mut removals = Vec::new();
    let (command, native) = if let Some(command) = package_uninstall_command(tool, inst)? {
        (command, false)
    } else if known_native_install(tool, inst) {
        removals = native_removal_paths(tool, inst);
        let paths: Vec<String> = removals
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        // Display the equivalent file operation; execution uses remove_file, never a shell.
        #[cfg(target_os = "windows")]
        let command = format!(
            "Remove-Item -LiteralPath {}",
            paths
                .iter()
                .map(|p| format!("'{}'", p.replace('\'', "''")))
                .collect::<Vec<_>>()
                .join(", ")
        );
        #[cfg(not(target_os = "windows"))]
        let command = format!(
            "rm -- {}",
            paths.iter().map(|p| quote(p)).collect::<Vec<_>>().join(" ")
        );
        (command, true)
    } else {
        return Err(format!(
            "Cannot automatically uninstall {} at {}. Use the original installer or package manager to uninstall it.",
            tool_spec(tool).display_name, inst.path
        ));
    };
    let command = if tool == "openclaw" {
        // The official CLI removes only the Gateway service with this scope.
        // Stop on failure; config, sessions and workspaces must remain untouched.
        #[cfg(target_os = "windows")]
        let next = if command.starts_with("set \"") {
            ""
        } else {
            "call "
        };
        #[cfg(not(target_os = "windows"))]
        let next = "";
        format!(
            "{} uninstall --service --yes --non-interactive && {next}{command}",
            quote(&inst.path)
        )
    } else {
        command
    };
    let plan = ToolUninstallPlan {
        tool: tool.into(),
        path: inst.path.clone(),
        real_path: inst.real.to_string_lossy().into_owned(),
        command,
        native,
        wsl_distro: None,
    };
    Ok((plan, removals))
}

pub(super) fn uninstall(
    tool: &str,
    pref: Option<&WslShellPreferenceInput>,
    confirmed: &ToolUninstallPlan,
    progress: &ToolLifecycleProgress,
) -> Result<(), String> {
    // Never execute a command supplied by the frontend or silently switch installations
    // while the dialog is open / this task is queued behind another lifecycle operation.
    #[cfg(target_os = "windows")]
    if let Some(distro) = wsl_distro_for_tool(tool) {
        // Run the very process the re-derived plan describes (same shell and flag).
        let (current, process) = wsl_plan_and_process(tool, &distro, pref)?;
        validate_confirmed_plan(&current, confirmed)?;
        let output = tool_lifecycle_progress::run_with_progress(process, progress)
            .map_err(|e| format!("Cannot start WSL uninstall: {e}"))?;
        return finish_lifecycle_output(&output);
    }
    let _ = pref;
    // Re-derive the plan for the installation the user picked, not whichever is the default now.
    let installs = enumerate_tool_installations(tool)?;
    let inst = installs
        .iter()
        .find(|inst| inst.path == confirmed.path)
        .ok_or(
        "Installation changed since the uninstall preview. Check installations and confirm again.",
    )?;
    let (current, removals) = plan_and_removals(tool, inst)?;
    validate_confirmed_plan(&current, confirmed)?;
    if current.native {
        remove_native_files(inst, &removals)?;
    } else {
        run_package_uninstall(&current.command, progress)?;
    }
    // Some managers return zero even if the selected package was not removed.
    verify_removed(tool, &current.path)
}

fn run_package_uninstall(command: &str, progress: &ToolLifecycleProgress) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let batch = format!(
        "@chcp 65001>nul\r\n@echo off\r\n{}\r\nexit /b %errorlevel%",
        windows_wrap_batch_command(command)
    );
    #[cfg(target_os = "windows")]
    let command = batch.as_str();
    run_tool_lifecycle_silently(command, "tool_uninstall", progress)
}

fn validate_confirmed_plan(
    current: &ToolUninstallPlan,
    confirmed: &ToolUninstallPlan,
) -> Result<(), String> {
    if current != confirmed {
        return Err("Installation changed since the uninstall preview. Check installations and confirm again.".into());
    }
    Ok(())
}

fn verify_removed(tool: &str, path: &str) -> Result<(), String> {
    // exists() follows symlinks and would report a dangling manager shim as removed.
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Cannot verify removal of {path}: {error}")),
        Ok(_) => Err(format!(
            "{} is still installed at {}. Use the original installer or package manager to uninstall it.",
            tool_spec(tool).display_name, path
        )),
    }
}

fn brew_uninstall_command(tool: &str, real: &str) -> Result<Option<String>, String> {
    for (marker, flag) in [("/Caskroom/", "--cask"), ("/Cellar/", "--formula")] {
        if let Some((prefix, rest)) = real.split_once(marker) {
            let token = rest.split('/').next().unwrap_or_default();
            let owners: &[(&str, &str)] = match tool {
                "claude" => &[
                    ("/Caskroom/", "claude-code"),
                    ("/Caskroom/", "claude-code@latest"),
                ],
                "codex" => &[("/Caskroom/", "codex")],
                "qoder" => &[("/Caskroom/", "qodercli")],
                "gemini" => &[("/Cellar/", "gemini-cli")],
                "opencode" => &[("/Cellar/", "opencode"), ("/Cellar/", "opencode-v2")],
                "agy" => &[("/Caskroom/", "antigravity-cli")],
                "copilot" => &[("/Caskroom/", "copilot-cli")],
                "codebuddy" => &[("/Cellar/", "codebuddy-code")],
                "omp" => &[("/Cellar/", "omp")],
                _ => &[],
            };
            if !owners.contains(&(marker, token)) {
                return Err(format!("Cannot automatically uninstall {}: Homebrew package {token} is not a verified owner. Use the original installer or package manager.", tool_spec(tool).display_name));
            }
            let brew = format!("{prefix}/bin/brew");
            if !Path::new(&brew).is_file() {
                return Err(format!("Cannot find the Homebrew executable at {brew}. Use the original package manager to uninstall this application."));
            }
            return Ok(Some(format!(
                "{} uninstall {flag} {}",
                quote(&brew),
                quote(token)
            )));
        }
    }
    Ok(None)
}

fn package_uninstall_command(
    tool: &str,
    inst: &ToolInstallation,
) -> Result<Option<String>, String> {
    // Check Homebrew ownership before npm: formulae can contain lib/node_modules.
    if let Some(command) =
        brew_uninstall_command(tool, &inst.real.to_string_lossy().replace('\\', "/"))?
    {
        return Ok(Some(command));
    }
    if tool == "hermes" {
        // The official installer uses a uv venv, often without pip. Let the selected
        // CLI remove its own installation; omitting --full retains config and data.
        return Ok(Some(format!("{} uninstall --yes", quote(&inst.path))));
    }
    Ok(node_package_uninstall_command(tool, inst))
}

fn quote(value: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        win_quote_path_for_batch(value)
    }
    #[cfg(not(target_os = "windows"))]
    {
        shell_single_quote(value)
    }
}

fn manager_next_to(entry: &str, manager: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        sibling_bin_with_ext(entry, manager, &["cmd", "exe"])
    }
    #[cfg(not(target_os = "windows"))]
    {
        let path = sibling_bin(entry, manager)?;
        Path::new(&path).is_file().then_some(path)
    }
}

/// Verify both the global layout and which package owns the selected launcher.
fn npm_installation_for_layout(
    tool: &str,
    inst: &ToolInstallation,
    windows: bool,
) -> Option<(PathBuf, &'static str)> {
    let (prefix, manifest) = npm_global_package(tool, Path::new(&inst.path), &inst.real, windows)?;
    let name = manifest.get("name")?.as_str()?;
    let package = npm_package_candidates(tool).find(|candidate| *candidate == name)?;
    Some((prefix, package))
}

fn node_package_uninstall_command(tool: &str, inst: &ToolInstallation) -> Option<String> {
    let launcher = Path::new(&inst.path);
    if let Some((pnpm_home, package, _)) = pnpm_global_package(tool, launcher, &inst.real) {
        let pnpm = selected_pnpm_executable(&pnpm_home, launcher)?;
        #[cfg(not(target_os = "windows"))]
        let args = format!("remove -g {}", shell_single_quote(package));
        #[cfg(target_os = "windows")]
        let args = format!("remove -g {package}");
        return render_pnpm_global_command(&pnpm_home, launcher.parent()?, &pnpm, &args);
    }
    if let Some((bun_root, package, _)) = bun_global_package(tool, launcher, &inst.real) {
        let bun = selected_manager_executable(launcher, "bun")?;
        #[cfg(not(target_os = "windows"))]
        let args = format!("remove -g {}", shell_single_quote(package));
        #[cfg(target_os = "windows")]
        let args = format!("remove -g {package}");
        return render_bun_global_command(&bun_root, &bun, &args);
    }
    if let Some((yarn_global_dir, package, _)) = yarn_global_package(tool, launcher, &inst.real) {
        let yarn = selected_manager_executable(launcher, "yarn")?;
        #[cfg(not(target_os = "windows"))]
        let args = format!("global remove {}", shell_single_quote(package));
        #[cfg(target_os = "windows")]
        let args = format!("global remove {package}");
        return render_yarn_global_command(&yarn_global_dir, launcher, &yarn, &args);
    }
    if let Some((vp_bin_dir, _, package, _)) = vite_global_package(tool, launcher, &inst.real) {
        #[cfg(not(target_os = "windows"))]
        let args = format!("remove -g {}", shell_single_quote(package));
        #[cfg(target_os = "windows")]
        let args = format!("remove -g {package}");
        return render_vite_global_command(&vp_bin_dir, &args);
    }
    // A source badge or a sibling manager is not proof of package ownership.
    // pnpm/Bun commands without verified global store manifests must not fall
    // back to guessing or to npm.
    // Homebrew/mise can also supply Node itself: after excluding their own
    // formulae and shims, an independently verified npm layout is still valid.
    if !matches!(
        inst.source.as_str(),
        "system" | "npm" | "nvm" | "fnm" | "homebrew" | "mise"
    ) {
        return None;
    }
    if tool == "mcode"
        && (mcode_receipt_install_root(&inst.path, McodeLayout::NATIVE).is_some()
            || mcode_script_install_root(
                &inst.path,
                &inst.real.to_string_lossy(),
                McodeLayout::NATIVE,
            )
            .is_some())
    {
        return None;
    }
    if is_mise_tool_dir(&inst.path) {
        return None;
    }
    let (prefix, package) = npm_installation_for_layout(tool, inst, cfg!(target_os = "windows"))?;
    let npm = manager_next_to(&inst.path, "npm").or_else(|| {
        resolve_path_default(
            "npm",
            CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
        )
        .ok()
        .flatten()
        .filter(|path| path.is_file())
        .map(|path| {
            // PATH lookup canonicalizes Windows paths; batch `call` rejects verbatim paths.
            #[cfg(target_os = "windows")]
            let path = windows_shell_compatible_path(&path);
            path.to_string_lossy().into_owned()
        })
    })?;
    let command = format!(
        "{} uninstall -g --prefix {} {package}",
        quote(&npm),
        quote(&prefix.to_string_lossy())
    );
    #[cfg(not(target_os = "windows"))]
    let command = if Path::new(&npm).is_absolute() {
        format!("PATH={}:\"$PATH\" {command}", quote(&parent_dir(&npm)))
    } else {
        command
    };
    Some(command)
}

fn qoder_binary_name(tool: &str, name: &str) -> bool {
    let binary = match tool {
        "qoder" => "qodercli",
        "qodercn" => "qoderclicn",
        _ => return false,
    };
    let name = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".bin"))
        .unwrap_or(name);
    name == binary
        || name
            .strip_prefix(binary)
            .and_then(|tail| tail.strip_prefix('-'))
            .is_some_and(|version| parse_semver(version).is_some())
}

pub(super) fn qoder_native_bin_dir(tool: &str, real: &Path) -> Option<PathBuf> {
    let (root, binary) = match tool {
        "qoder" => (".qoder", "qodercli"),
        "qodercn" => (".qoder-cn", "qoderclicn"),
        _ => return None,
    };
    if !qoder_binary_name(tool, real.file_name()?.to_str()?) {
        return None;
    }
    let directory = real.parent()?;
    (directory.file_name()? == binary
        && directory.parent()?.file_name()? == "bin"
        && directory.parent()?.parent()?.file_name()? == root)
        .then(|| directory.to_path_buf())
}

fn known_native_install(tool: &str, inst: &ToolInstallation) -> bool {
    if !matches!(inst.source.as_str(), "system" | "curl" | "powershell") {
        return false;
    }
    let real = inst.real.to_string_lossy();
    let normalized = real.replace('\\', "/").to_ascii_lowercase();
    if normalized.contains("/node_modules/") || !is_native_executable(&inst.real) {
        return false;
    }
    match tool {
        "qoder" | "qodercn" => qoder_native_bin_dir(tool, &inst.real).is_some(),
        "claude" => {
            normalized
                .split_once("/.local/share/claude/versions/")
                .is_some_and(|(_, version)| !version.is_empty() && !version.contains('/'))
                || normalized.ends_with("/.local/bin/claude")
                || normalized.ends_with("/.local/bin/claude.exe")
        }
        "codex" => normalized
            .split_once("/packages/standalone/releases/")
            .and_then(|(_, release)| release.split_once('/'))
            .is_some_and(|(version, binary)| {
                !version.is_empty()
                    && matches!(
                        binary,
                        "bin/codex" | "bin/codex.exe" | "codex" | "codex.exe"
                    )
            }),
        "grok" => grok_native_root(&inst.real).is_some(),
        // The current curl installer (including Git Bash on Windows) uses this
        // directory. Do not invent OPENCODE_INSTALL_DIR / XDG_BIN_DIR layouts.
        "opencode" => {
            normalized.ends_with("/.opencode/bin/opencode")
                || normalized.ends_with("/.opencode/bin/opencode.exe")
        }
        // Official install.sh / install.ps1 targets. A cask binary the self-updater
        // replaced in place sits in Homebrew's bin and stays a manual uninstall.
        "agy" => {
            normalized.ends_with("/.local/bin/agy") || normalized.ends_with("/agy/bin/agy.exe")
        }
        // Official install.sh (`~/.local/bin`) / install.ps1 (`%LOCALAPPDATA%\omp`) targets.
        "omp" => normalized.ends_with("/.local/bin/omp") || normalized.ends_with("/omp/omp.exe"),
        // Official install.sh / install.ps1 targets (`~/.stepcode/bin/step[.exe]` or a verified
        // Step Code binary under `STEP_INSTALL_DIR`).
        // Remove only the binary so `~/.stepcode/` configs, credentials, and sessions stay intact.
        "step" => known_step_native_install(inst, std::env::var_os("STEP_INSTALL_DIR").as_deref()),
        _ => false,
    }
}

fn known_step_native_install(
    inst: &ToolInstallation,
    step_install_dir: Option<&std::ffi::OsStr>,
) -> bool {
    let is_step_name = inst
        .real
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("step") || n.eq_ignore_ascii_case("step.exe"));
    // Enumeration checks Step Code's help on both preview and confirmation.
    if !is_step_name || !inst.runnable || inst.version.as_deref().and_then(parse_semver).is_none() {
        return false;
    }
    let norm = inst
        .real
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if norm.ends_with("/.stepcode/bin/step") || norm.ends_with("/.stepcode/bin/step.exe") {
        return true;
    }
    let Some(raw_dir) = step_install_dir.filter(|v| !v.is_empty()) else {
        return false;
    };
    let dir_real = std::fs::canonicalize(raw_dir).unwrap_or_else(|_| PathBuf::from(raw_dir));
    let Some(parent) = inst.real.parent() else {
        return false;
    };
    std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf()) == dir_real
}

const GROK_PLATFORMS: [&str; 6] = [
    "macos-aarch64",
    "macos-x86_64",
    "linux-aarch64",
    "linux-x86_64",
    "windows-aarch64.exe",
    "windows-x86_64.exe",
];

/// Names the official Grok installer writes: legacy `bin/grok`, `bin/grok-<version>` (0.2.112+),
/// `downloads/grok-<platform>`, `downloads/grok-<version>-<platform>`, and unified versioned
/// downloads `downloads/agent-host-<version>-<platform>[.exe]`. Bare `agent-host`, `agent`, and
/// `gork` files in `bin/` are only accepted after ownership verification in `grok_installer_files`.
fn is_grok_binary_name(dir: &str, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let Some(rest) = name
        .strip_prefix("grok-")
        .or_else(|| name.strip_prefix("agent-host-"))
    else {
        return dir == "bin" && matches!(name.as_str(), "grok" | "grok.exe");
    };
    match dir {
        "bin" => is_grok_version(rest.strip_suffix(".exe").unwrap_or(rest)),
        "downloads" => GROK_PLATFORMS.iter().any(|platform| {
            rest == *platform
                || rest
                    .strip_suffix(platform)
                    .and_then(|version| version.strip_suffix('-'))
                    .is_some_and(is_grok_version)
        }),
        _ => false,
    }
}

pub(super) fn files_have_identical_bytes(left: &Path, right: &Path) -> bool {
    use std::io::Read;
    let (Ok(left_meta), Ok(right_meta)) = (std::fs::metadata(left), std::fs::metadata(right))
    else {
        return false;
    };
    if !left_meta.is_file() || !right_meta.is_file() || left_meta.len() != right_meta.len() {
        return false;
    }
    let (Ok(mut left_file), Ok(mut right_file)) =
        (std::fs::File::open(left), std::fs::File::open(right))
    else {
        return false;
    };
    let mut left_buf = [0u8; 8192];
    let mut right_buf = [0u8; 8192];
    loop {
        let n = match left_file.read(&mut left_buf) {
            Ok(0) => return matches!(right_file.read(&mut right_buf), Ok(0)),
            Ok(n) => n,
            Err(_) => return false,
        };
        if right_file.read_exact(&mut right_buf[..n]).is_err() || left_buf[..n] != right_buf[..n] {
            return false;
        }
    }
}

fn grok_stamp_matches(stamp: &serde_json::Value, len: u64, secs: u64, nanos: u32) -> bool {
    stamp.get("len").and_then(|v| v.as_u64()) == Some(len)
        && stamp.get("modified").is_some_and(|m| {
            m.get("secs_since_epoch").and_then(|v| v.as_u64()) == Some(secs)
                && m.get("nanos_since_epoch").and_then(|v| v.as_u64()) == Some(u64::from(nanos))
        })
}

fn grok_channel_switch_owns_source(root: &Path, candidate: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(candidate) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH) else {
        return false;
    };
    let Ok(raw) = std::fs::read_to_string(root.join("channel-switch.json")) else {
        return false;
    };
    let Ok(record) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return false;
    };
    if record.get("binary").and_then(|v| v.as_str()) != Some("agent-host") {
        return false;
    }
    record
        .get("copied")
        .and_then(|c| c.get("source"))
        .is_some_and(|source| {
            grok_stamp_matches(source, meta.len(), dur.as_secs(), dur.subsec_nanos())
        })
}

fn is_grok_version(version: &str) -> bool {
    version.starts_with(|c: char| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// The `.grok` directory owning an installer binary, or None for any other file.
fn grok_native_root(real: &Path) -> Option<PathBuf> {
    let name = real.file_name()?.to_str()?;
    let dir = real.parent()?;
    let kind = dir.file_name()?.to_str()?.to_ascii_lowercase();
    let root = dir.parent()?;
    (root.file_name()?.eq_ignore_ascii_case(".grok") && is_grok_binary_name(&kind, name))
        .then(|| root.to_path_buf())
}

/// The Grok installer keeps every version it fetched plus `grok` / `agent` links to one of
/// them. Removing only the current binary would leave the others and a working `agent`.
fn grok_installer_files(root: &Path) -> Vec<PathBuf> {
    let mut launchers = Vec::new();
    let mut bin_symlinks = Vec::new();
    let mut binaries = Vec::new();
    let mut alias_files = Vec::new();
    for kind in ["bin", "downloads"] {
        let Ok(entries) = std::fs::read_dir(root.join(kind)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if metadata.file_type().is_symlink() {
                if kind == "bin"
                    && matches!(
                        name.as_str(),
                        "grok"
                            | "grok.exe"
                            | "agent"
                            | "agent.exe"
                            | "gork"
                            | "gork.exe"
                            | "agent-host"
                            | "agent-host.exe"
                    )
                {
                    bin_symlinks.push(path);
                }
            } else if metadata.is_file() && is_native_executable(&path) {
                if is_grok_binary_name(kind, &name) {
                    binaries.push(path);
                } else if kind == "bin"
                    && matches!(
                        name.as_str(),
                        "agent-host"
                            | "agent-host.exe"
                            | "agent"
                            | "agent.exe"
                            | "gork"
                            | "gork.exe"
                    )
                {
                    alias_files.push((name, path));
                }
            }
        }
    }
    // Verify unified `agent-host` source copies first via channel-switch.json or download bytes.
    let mut remaining_aliases = Vec::new();
    for (name, path) in alias_files {
        if matches!(name.as_str(), "agent-host" | "agent-host.exe") {
            if grok_channel_switch_owns_source(root, &path)
                || binaries
                    .iter()
                    .any(|binary| files_have_identical_bytes(&path, binary))
            {
                binaries.push(path);
            }
        } else {
            remaining_aliases.push(path);
        }
    }
    // Regular-file `agent` / `gork` aliases are only included when identical to a verified binary.
    for path in remaining_aliases {
        if binaries
            .iter()
            .any(|binary| files_have_identical_bytes(&path, binary))
        {
            binaries.push(path);
        }
    }
    for path in bin_symlinks {
        if std::fs::canonicalize(&path).is_ok_and(|target| {
            grok_native_root(&target).as_deref() == Some(root) || binaries.contains(&target)
        }) {
            launchers.push(path);
        }
    }
    if let Some(local_bin) = root.parent().map(|home| home.join(".local").join("bin")) {
        if let Ok(entries) = std::fs::read_dir(local_bin) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if !metadata.file_type().is_symlink() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if matches!(
                    name.as_str(),
                    "grok" | "agent" | "gork" | "agent-host" | "cursor-agent"
                ) && std::fs::canonicalize(&path).is_ok_and(|target| {
                    grok_native_root(&target).as_deref() == Some(root) || binaries.contains(&target)
                }) {
                    launchers.push(path);
                }
            }
        }
    }
    launchers.sort();
    binaries.sort();
    launchers.extend(binaries);
    launchers
}

/// Files removed for a native install: the selected launcher, other launcher symlinks to
/// the same binary in the search directories, the binary, and for Grok the rest of the
/// installer's binaries. Launchers first, so a failure never leaves a dangling command.
fn native_removal_paths(tool: &str, inst: &ToolInstallation) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from(&inst.path)];
    for dir in build_tool_search_paths(tool) {
        for launcher in tool_executable_candidates(tool, &dir) {
            let is_symlink = std::fs::symlink_metadata(&launcher)
                .is_ok_and(|metadata| metadata.file_type().is_symlink());
            if is_symlink && std::fs::canonicalize(&launcher).is_ok_and(|real| real == inst.real) {
                paths.push(launcher);
            }
        }
    }
    paths.push(inst.real.clone());
    if let Some(directory) = qoder_native_bin_dir(tool, &inst.real) {
        // The dispatcher in `entry/` is also used by the IDE. Keep it, as well as
        // settings and sessions. Only remove executable versions owned by this CLI.
        if let Ok(entries) = std::fs::read_dir(directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| qoder_binary_name(tool, name))
                    && is_native_executable(&path)
                {
                    paths.push(path);
                }
            }
        }
    }
    if tool == "grok" {
        if let Some(root) = grok_native_root(&inst.real) {
            paths.extend(grok_installer_files(&root));
        }
    }
    if tool == "opencode" {
        paths.extend(opencode_v2_legacy_shims(&inst.real));
    }
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    paths
}

/// OpenCode 2's installer (`opencode.ai/v2/install`) also writes an `opencode2` alias next
/// to `opencode`. Remove it only when it is exactly that alias, never a file the user wrote.
fn opencode_v2_legacy_shims(real: &Path) -> Vec<PathBuf> {
    const SHIMS: [(&str, &str); 2] = [
        (
            "opencode2",
            "#!/bin/sh\nexec \"$(dirname \"$0\")/opencode\" \"$@\"\n",
        ),
        (
            "opencode2.cmd",
            "@echo off\n\"%~dp0opencode.exe\" %*\nexit /b %errorlevel%\n",
        ),
    ];
    let Some(dir) = real.parent() else {
        return Vec::new();
    };
    SHIMS
        .iter()
        .map(|(name, body)| (dir.join(name), body))
        .filter(|(path, body)| {
            std::fs::read_to_string(path).is_ok_and(|text| text.replace("\r\n", "\n") == **body)
        })
        .map(|(path, _)| path)
        .collect()
}

/// Remove only the listed files. No recursive deletion:
/// native installers may keep settings, sessions and projects next to their binaries.
fn remove_native_files(inst: &ToolInstallation, paths: &[PathBuf]) -> Result<(), String> {
    let entry = Path::new(&inst.path);
    // Validate before changing anything. A replaced symlink must not delete a new target.
    if std::fs::canonicalize(entry).map_err(|e| e.to_string())? != inst.real {
        return Err(
            "Installation changed during uninstall. Check installations and try again.".into(),
        );
    }
    for path in paths {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() || metadata.file_type().is_symlink() => {
                std::fs::remove_file(path)
                    .map_err(|e| format!("Cannot remove {}: {e}", path.display()))?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => return Err(format!("Refusing to remove directory {}", path.display())),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn wsl_plan(
    tool: &str,
    distro: &str,
    pref: Option<&WslShellPreferenceInput>,
) -> Result<ToolUninstallPlan, String> {
    wsl_plan_and_process(tool, distro, pref).map(|(plan, _)| plan)
}

#[cfg(target_os = "windows")]
fn probe_wsl_installation(
    tool: &str,
    distro: &str,
    shell: &WslShell<'_>,
) -> Result<String, String> {
    let probe = wsl_probe_script(tool);
    let child = wsl_process(distro, &shell.probe_args(&probe))?
        .spawn()
        .map_err(|e| format!("Cannot inspect WSL installation: {e}"))?;
    let output = wait_child_output(
        child,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )?;
    finish_lifecycle_output(&output)?;
    Ok(decode_command_output(&output.stdout))
}

#[cfg(target_os = "windows")]
pub(super) fn wsl_installed_paths(
    tool: &str,
    distro: &str,
    pref: &WslShellPreferenceInput,
) -> Option<(PathBuf, PathBuf)> {
    let shell = WslShell::from_pref(Some(pref)).ok()?;
    let stdout = probe_wsl_installation(tool, distro, &shell).ok()?;
    let (entry, real) = parse_wsl_installation(&stdout).ok()?;
    Some((PathBuf::from(entry), PathBuf::from(real)))
}

#[cfg(target_os = "windows")]
pub(super) fn wsl_opencode_update_process(
    distro: &str,
    pref: Option<&WslShellPreferenceInput>,
) -> Result<std::process::Command, String> {
    let shell = WslShell::from_pref(pref)?;
    let stdout = probe_wsl_installation("opencode", distro, &shell)?;
    let (entry, real) = parse_wsl_installation(&stdout)?;
    let (prefix, package) = verified_wsl_opencode_npm_owner(&entry, &real)
        .ok_or("Use the original installer or package manager to update OpenCode.")?;
    let auto_flag = match shell {
        WslShell::Explicit { .. } => None,
        WslShell::Auto { .. } => Some(parse_wsl_shell_flag(&stdout)?),
    };
    let nonce = uuid::Uuid::new_v4().to_string();
    let probe = wsl_opencode_version_script(&entry, &real, prefix, package, &nonce);
    let child = wsl_process(distro, &shell.run_args(&probe, auto_flag))?
        .spawn()
        .map_err(|error| format!("Cannot start OpenCode version verification: {error}"))?;
    let output = wait_child_output(
        child,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .map_err(|error| format!("Cannot verify OpenCode version: {error}"))?;
    let fingerprint = validate_wsl_opencode_version(&output, &nonce)?;
    let script = wsl_opencode_update_script(&entry, &real, prefix, package, &fingerprint);
    wsl_process(distro, &shell.run_args(&script, auto_flag))
}

/// Fingerprint both the resolved launcher and the verified package manifest.
/// The latter changes even when an npm release reuses an identical JS launcher.
#[cfg(any(target_os = "windows", test))]
const WSL_OPENCODE_FINGERPRINT: &str = concat!(
    r#"hash_file() { if command -v sha256sum >/dev/null 2>&1; then value=$(sha256sum < "$1") || return 1; "#,
    r#"elif command -v shasum >/dev/null 2>&1; then value=$(shasum -a 256 < "$1") || return 1; else return 1; fi; printf '%s' "${value%% *}"; }; "#,
    r#"fingerprint() { a=$(hash_file "$expected") || return 1; b=$(hash_file "$prefix/lib/node_modules/$package/package.json") || return 1; printf '%s:%s' "$a" "$b"; }; "#,
);

/// The host bounds this fresh probe before constructing any mutating command.
/// Both streams are framed after shell startup; startup output is never version evidence.
#[cfg(any(target_os = "windows", test))]
fn wsl_opencode_version_script(
    entry: &str,
    real: &str,
    prefix: &str,
    package: &str,
    nonce: &str,
) -> String {
    let payload = format!(
        "{}{}",
        WSL_OPENCODE_FINGERPRINT,
        concat!(
            r#"entry=$1; expected=$2; prefix=$3; package=$4; nonce=$5; "#,
            r#"[ "$(readlink -f -- "$entry")" = "$expected" ] || { printf '%s\n' 'OpenCode installation changed before verification.' >&2; exit 1; }; "#,
            r#"before=$(fingerprint) || { printf '%s\n' 'Cannot fingerprint OpenCode.' >&2; exit 1; }; "#,
            r#"if test -x "$prefix/bin/npm"; then PATH="$prefix/bin:$PATH"; export PATH; fi; "#,
            r#"tmp=$(mktemp -d) || exit 1; trap 'rm -rf -- "$tmp"' EXIT; "#,
            r#""$entry" --version >"$tmp/out" 2>"$tmp/err"; status=$?; "#,
            r#"after=$(fingerprint) || exit 1; [ "$before" = "$after" ] || { printf '%s\n' 'OpenCode changed during verification.' >&2; exit 1; }; "#,
            r#"printf '\n%s:proof:%s\n%s:start\n' "$nonce" "$before" "$nonce"; cat "$tmp/out"; printf '\n%s:end\n' "$nonce"; "#,
            r#"printf '%s:start\n' "$nonce" >&2; cat "$tmp/err" >&2; printf '\n%s:end\n' "$nonce" >&2; exit "$status""#,
        )
    );
    format!(
        "sh -c {} cc-switch {} {} {} {} {}",
        shell_single_quote(&payload),
        shell_single_quote(entry),
        shell_single_quote(real),
        shell_single_quote(prefix),
        shell_single_quote(package),
        shell_single_quote(nonce)
    )
}

#[cfg(any(target_os = "windows", test))]
fn validate_wsl_opencode_version(
    output: &std::process::Output,
    nonce: &str,
) -> Result<String, String> {
    let stdout = decode_command_output(&output.stdout);
    let stderr = decode_command_output(&output.stderr);
    let detail = last_lines(&format!("{stdout}\n{stderr}"), 16);
    if !output.status.success() {
        return Err(format!(
            "OpenCode version check failed ({}): {detail}",
            output.status
        ));
    }
    let frame = |stream: &str| -> Option<String> {
        let start = format!("{nonce}:start\n");
        let end = format!("\n{nonce}:end\n");
        if stream.matches(&start).count() != 1 || stream.matches(&end).count() != 1 {
            return None;
        }
        Some(stream.split_once(&start)?.1.split_once(&end)?.0.to_owned())
    };
    let invalid = || {
        format!("Cannot verify the installed OpenCode version; update was not started. {detail}")
    };
    let payload_out = frame(&stdout).ok_or_else(invalid)?;
    let payload_err = frame(&stderr).ok_or_else(invalid)?;
    let proof_marker = format!("{nonce}:proof:");
    let proof = stdout
        .lines()
        .find_map(|line| line.strip_prefix(&proof_marker))
        .ok_or_else(invalid)?;
    let (launcher_hash, manifest_hash) = proof.split_once(':').ok_or_else(invalid)?;
    if ![launcher_hash, manifest_hash]
        .iter()
        .all(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(invalid());
    }
    let version = tool_version::parse_tool_version_output("opencode", &payload_out, &payload_err)
        .ok_or_else(invalid)?;
    if tool_version::version_is_prerelease(&version) {
        return Err("Use the original installer to update this OpenCode prerelease.".into());
    }
    Ok(proof.to_owned())
}

/// Called only after bounded validation; recheck content before invoking npm.
#[cfg(any(target_os = "windows", test))]
fn wsl_opencode_update_script(
    entry: &str,
    real: &str,
    prefix: &str,
    package: &str,
    fingerprint: &str,
) -> String {
    let payload = format!(
        "{}{}",
        WSL_OPENCODE_FINGERPRINT,
        concat!(
            r#"entry=$1; expected=$2; prefix=$3; package=$4; verified=$5; "#,
            r#"[ "$(readlink -f -- "$entry")" = "$expected" ] && current=$(fingerprint) && [ "$current" = "$verified" ] || { printf '%s\n' 'OpenCode installation changed after verification; check updates again.' >&2; exit 1; }; "#,
            r#"if test -x "$prefix/bin/npm"; then PATH="$prefix/bin:$PATH"; export PATH; fi; "#,
            r#"npm i -g --prefix "$prefix" "$package@latest" --ignore-scripts=false --include=optional "--allow-scripts=$package""#,
        )
    );
    format!(
        "sh -c {} cc-switch {} {} {} {} {}",
        shell_single_quote(&payload),
        shell_single_quote(entry),
        shell_single_quote(real),
        shell_single_quote(prefix),
        shell_single_quote(package),
        shell_single_quote(fingerprint)
    )
}

/// The plan plus the exact process it describes. Without an explicit shell, the probe
/// tries the version check's flags in order and the removal reuses the winning flag.
#[cfg(target_os = "windows")]
fn wsl_plan_and_process(
    tool: &str,
    distro: &str,
    pref: Option<&WslShellPreferenceInput>,
) -> Result<(ToolUninstallPlan, std::process::Command), String> {
    let shell = WslShell::from_pref(pref)?;
    let stdout = probe_wsl_installation(tool, distro, &shell)?;
    let (path, real_path) = parse_wsl_installation(&stdout)?;
    let auto_flag = match shell {
        WslShell::Explicit { .. } => None,
        WslShell::Auto { .. } => Some(parse_wsl_shell_flag(&stdout)?),
    };
    let script = wsl_uninstall_command(tool, &path, &real_path)?;
    let process = wsl_process(distro, &shell.run_args(&script, auto_flag))?;
    let command = format!(
        "wsl.exe {}",
        process
            .get_args()
            .map(|arg| windows_cmd_double_quote_arg(&arg.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let plan = ToolUninstallPlan {
        tool: tool.into(),
        path,
        real_path,
        command,
        native: false,
        wsl_distro: Some(distro.into()),
    };
    Ok((plan, process))
}

#[cfg(any(target_os = "windows", test))]
fn wsl_probe_script(tool: &str) -> String {
    format!(
        "sh -c {}",
        shell_single_quote(&format!(
            "entry=$(command -v {tool}) && real=$(readlink -f -- \"$entry\") && [ -f \"$real\" ] && printf '__CC_SWITCH_UNINSTALL__\\n%s\\n%s\\n' \"$entry\" \"$real\""
        ))
    )
}

#[cfg(any(target_os = "windows", test))]
const WSL_SHELL_FLAG_MARKER: &str = "__CC_SWITCH_SHELL_FLAG__ ";

/// Auto mode probe, run by an outer `sh -c`: `$1` is the probe, the remaining
/// arguments are flags. Like the version check, try each flag in `$SHELL` until
/// one succeeds (stderr kept only for the last), then report which flag won.
#[cfg(any(target_os = "windows", test))]
const WSL_SHELL_PROBE_LAUNCHER: &str = r#"s=${SHELL:-sh}; script=$1; shift; while [ $# -gt 1 ]; do out=$("$s" "$1" "$script" 2>/dev/null) && { printf '__CC_SWITCH_SHELL_FLAG__ %s\n%s\n' "$1" "$out"; exit 0; }; shift; done; out=$("$s" "$1" "$script") && printf '__CC_SWITCH_SHELL_FLAG__ %s\n%s\n' "$1" "$out""#;

/// Auto mode removal: run `$1` in `$SHELL` with exactly the probe's flag `$2`.
/// Never retry with another flag; a different environment could reach another copy.
#[cfg(any(target_os = "windows", test))]
const WSL_SHELL_RUN_LAUNCHER: &str = r#"s=${SHELL:-sh}; exec "$s" "$2" "$1""#;

#[cfg(any(target_os = "windows", test))]
fn parse_wsl_shell_flag(stdout: &str) -> Result<&'static str, String> {
    let flag = stdout
        .rsplit_once(WSL_SHELL_FLAG_MARKER)
        .and_then(|(_, rest)| rest.lines().next())
        .map(str::trim);
    WSL_AUTO_SHELL_FLAGS
        .into_iter()
        .find(|known| Some(*known) == flag)
        .ok_or_else(|| {
            "Cannot identify the WSL shell. Use the original installer to uninstall it.".into()
        })
}

/// The shell WSL commands run in: the user's preference, or the version check's
/// auto mode (`$SHELL` with `WSL_AUTO_SHELL_FLAGS`, or one preferred flag).
#[cfg(target_os = "windows")]
enum WslShell<'a> {
    Explicit { shell: &'a str, flag: &'a str },
    Auto { flag: Option<&'a str> },
}

#[cfg(target_os = "windows")]
impl<'a> WslShell<'a> {
    fn from_pref(pref: Option<&'a WslShellPreferenceInput>) -> Result<Self, String> {
        let flag = pref.and_then(|p| p.wsl_shell_flag.as_deref());
        let shell = match pref.and_then(|p| p.wsl_shell.as_deref()) {
            Some(shell) => {
                let shell = shell.rsplit('/').next().unwrap_or(shell);
                if !is_valid_shell(shell) {
                    return Err(format!("Invalid WSL shell: {shell}"));
                }
                WslShell::Explicit {
                    shell,
                    flag: flag.unwrap_or_else(|| default_flag_for_shell(shell)),
                }
            }
            None => WslShell::Auto { flag },
        };
        if let WslShell::Explicit { flag, .. } | WslShell::Auto { flag: Some(flag) } = &shell {
            if !is_valid_shell_flag(flag) {
                return Err(format!("Invalid WSL shell flag: {flag}"));
            }
        }
        Ok(shell)
    }

    fn probe_args<'s>(&'s self, script: &'s str) -> Vec<&'s str> {
        match self {
            WslShell::Explicit { shell, flag } => vec![*shell, *flag, script],
            WslShell::Auto { flag } => {
                let mut args = vec!["sh", "-c", WSL_SHELL_PROBE_LAUNCHER, "cc-switch", script];
                match flag {
                    Some(flag) => args.push(*flag),
                    None => args.extend(WSL_AUTO_SHELL_FLAGS),
                }
                args
            }
        }
    }

    fn run_args<'s>(&'s self, script: &'s str, auto_flag: Option<&'static str>) -> Vec<&'s str> {
        match self {
            WslShell::Explicit { shell, flag } => vec![*shell, *flag, script],
            WslShell::Auto { .. } => vec![
                "sh",
                "-c",
                WSL_SHELL_RUN_LAUNCHER,
                "cc-switch",
                script,
                auto_flag.unwrap_or("-c"),
            ],
        }
    }
}

#[cfg(target_os = "windows")]
fn wsl_process(distro: &str, shell_args: &[&str]) -> Result<std::process::Command, String> {
    if !is_valid_wsl_distro_name(distro) {
        return Err(format!("Invalid WSL distro name: {distro}"));
    }
    // Pass an argv directly and use --exec: cmd.exe / WSL's implicit shell must
    // not expand $entry or command substitutions before the chosen shell runs.
    let mut process = std::process::Command::new("wsl.exe");
    process
        .args(["-d", distro, "--exec"])
        .args(shell_args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    Ok(process)
}

#[cfg(any(target_os = "windows", test))]
fn parse_wsl_installation(stdout: &str) -> Result<(String, String), String> {
    let mut lines = stdout
        .rsplit_once("__CC_SWITCH_UNINSTALL__\n")
        .map(|(_, paths)| paths.lines())
        .ok_or(
            "Cannot identify the WSL installation. Use the original installer to uninstall it.",
        )?;
    let path = lines.next().unwrap_or_default();
    let real = lines.next().unwrap_or_default();
    if !path.starts_with('/') || !real.starts_with('/') || lines.next().is_some() {
        return Err("Cannot identify the WSL installation paths. Use the original installer to uninstall it.".into());
    }
    Ok((path.into(), real.into()))
}

#[cfg(any(target_os = "windows", test))]
fn wsl_uninstall_command(tool: &str, path: &str, real: &str) -> Result<String, String> {
    if real.contains("/Cellar/") || real.contains("/Caskroom/") {
        // WSL support is limited to verified npm prefixes and Hermes' own uninstaller.
        // A formula's libexec/node_modules must not fall through to npm.
        return Err("Use Homebrew to uninstall this WSL application.".into());
    }
    if tool != "hermes" && is_mise_tool_dir(path) {
        return Err("Use mise to uninstall this WSL application.".into());
    }
    let removal = if tool == "hermes" {
        format!("{} uninstall --yes", shell_single_quote(path))
    } else if tool == "agy" {
        agy_wsl_removal(path, real)?
    } else {
        let (prefix, package) = npm_package_candidates(tool)
            .find_map(|package| {
                let (prefix, _) = real.split_once(&format!("/lib/node_modules/{package}/"))?;
                (!prefix.is_empty() && path == format!("{prefix}/bin/{tool}"))
                    .then_some((prefix, package))
            })
            .ok_or(
                "Use the original installer or package manager to uninstall this WSL application.",
            )?;
        format!(
            "npm uninstall -g --prefix {} {package}",
            shell_single_quote(prefix)
        )
    };
    let removal = if tool == "openclaw" {
        format!(
            "{} uninstall --service --yes --non-interactive && {removal}",
            shell_single_quote(path)
        )
    } else {
        removal
    };
    // The outer shell may be fish. All POSIX syntax stays inside an explicit sh.
    // Recheck the target just before running; do not accept a dangling shim as success.
    let script = format!(
        "entry={} && [ \"$(command -v {tool})\" = \"$entry\" ] && [ \"$(readlink -f -- \"$entry\")\" = {} ] && {removal} && {{ {{ [ ! -e \"$entry\" ] && [ ! -L \"$entry\" ]; }} || {{ echo 'Application is still installed' >&2; exit 1; }}; }}",
        shell_single_quote(path), shell_single_quote(real)
    );
    Ok(format!("sh -c {}", shell_single_quote(&script)))
}

#[cfg(any(target_os = "windows", test))]
fn agy_wsl_removal(path: &str, real: &str) -> Result<String, String> {
    if !path.ends_with("/.local/bin/agy") {
        return Err("Use the original installer to uninstall this WSL application.".into());
    }
    let remove_real =
        real != path && (real.contains("/.local/") || real.contains("/.gemini/antigravity-cli/"));
    if remove_real {
        Ok(format!(
            "rm -f -- {} {}",
            shell_single_quote(path),
            shell_single_quote(real)
        ))
    } else {
        Ok(format!("rm -f -- {}", shell_single_quote(path)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_uninstall_matches_the_selected_package_when_both_are_installed() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path();
        let modules = prefix.join("lib/node_modules");
        let launcher = prefix.join("bin/opencode");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::fs::write(&launcher, "launcher").unwrap();
        for package in ["opencode-ai", "@opencode/cli"] {
            let package_dir = modules.join(package);
            std::fs::create_dir_all(&package_dir).unwrap();
            std::fs::write(
                package_dir.join("package.json"),
                format!(r#"{{"name":"{package}"}}"#),
            )
            .unwrap();
        }
        for package in ["opencode-ai", "@opencode/cli"] {
            let executable = modules.join(package).join("opencode");
            std::fs::write(&executable, "launcher").unwrap();
            let inst = ToolInstallation {
                real: executable.canonicalize().unwrap(),
                ..installation(&launcher)
            };
            assert_eq!(
                npm_installation_for_layout("opencode", &inst, false),
                Some((prefix.to_path_buf(), package))
            );
            let real = format!("/home/test/.npm/lib/node_modules/{package}/opencode");
            let wsl_command =
                wsl_uninstall_command("opencode", "/home/test/.npm/bin/opencode", &real).unwrap();
            let removal = format!(
                "npm uninstall -g --prefix {} {package}",
                shell_single_quote("/home/test/.npm")
            );
            let escaped = shell_single_quote(&removal);
            assert!(
                wsl_command.contains(&escaped[1..escaped.len() - 1]),
                "{wsl_command}"
            );
        }
    }

    fn installation(path: &Path) -> ToolInstallation {
        ToolInstallation {
            path: path.to_string_lossy().into_owned(),
            real: std::fs::canonicalize(path).unwrap(),
            version: None,
            runnable: false,
            error: None,
            exited_with_error: false,
            source: "system".into(),
            is_path_default: true,
        }
    }

    fn write_fixture_npm(entry: &Path) -> PathBuf {
        let npm = entry
            .parent()
            .unwrap()
            .join(if cfg!(target_os = "windows") {
                "npm.cmd"
            } else {
                "npm"
            });
        std::fs::write(&npm, "fixture manager").unwrap();
        npm
    }

    #[test]
    fn npm_uninstall_uses_verified_package_and_exact_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("custom npm prefix");
        #[cfg(target_os = "windows")]
        let modules = prefix.join("node_modules");
        #[cfg(not(target_os = "windows"))]
        let modules = prefix.join("lib/node_modules");
        let package = modules.join("@openai/codex");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        let executable = package.join("codex.js");
        std::fs::write(&executable, "launcher").unwrap();
        #[cfg(target_os = "windows")]
        let entry = prefix.join("codex.cmd");
        #[cfg(not(target_os = "windows"))]
        let entry = prefix.join("bin/codex");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(
            &entry,
            r#"node "%dp0%\node_modules\@openai\codex\codex.js""#,
        )
        .unwrap();
        let inst = ToolInstallation {
            real: if cfg!(target_os = "windows") {
                std::fs::canonicalize(&entry).unwrap()
            } else {
                std::fs::canonicalize(&executable).unwrap()
            },
            ..installation(&entry)
        };
        write_fixture_npm(&entry);
        let command = package_uninstall_command("codex", &inst).unwrap().unwrap();
        assert!(command.contains("uninstall -g --prefix"));
        assert!(command.contains(&quote(&prefix.to_string_lossy())));
        assert!(command.ends_with("@openai/codex"));
        for source in ["homebrew", "mise", "nvm", "fnm"] {
            let managed_node = ToolInstallation {
                source: source.into(),
                real: inst.real.clone(),
                ..installation(&entry)
            };
            assert_eq!(
                package_uninstall_command("codex", &managed_node)
                    .unwrap()
                    .unwrap(),
                command
            );
        }
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"another-package"}"#,
        )
        .unwrap();
        assert!(package_uninstall_command("codex", &inst).unwrap().is_none());

        // The same layout inside a mise tool directory is mise's to remove (#11194).
        std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        for (dir, allowed) in [("npm-openai-codex/1.0.0", false), ("node/24.0.0", true)] {
            let moved = temp.path().join("mise/installs").join(dir);
            std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
            let from = if allowed {
                temp.path().join("mise/installs/npm-openai-codex/1.0.0")
            } else {
                prefix.clone()
            };
            std::fs::rename(from, &moved).unwrap();
            let entry = moved.join(entry.strip_prefix(&prefix).unwrap());
            let real = if cfg!(target_os = "windows") {
                entry.clone()
            } else {
                moved.join(executable.strip_prefix(&prefix).unwrap())
            };
            let inst = ToolInstallation {
                real: std::fs::canonicalize(real).unwrap(),
                source: "mise".into(),
                ..installation(&entry)
            };
            assert_eq!(plan_for_install("codex", &inst).is_ok(), allowed, "{dir}");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_npm_path_fallback_uses_batch_compatible_path() {
        use std::os::windows::process::CommandExt;
        use std::time::Duration;

        const TEST_PROBE_TIMEOUT: Duration = Duration::from_secs(30);
        const FIXTURE_ROOT: &str = "CC_SWITCH_TEST_NPM_UNINSTALL_ROOT";
        if let Some(root) = std::env::var_os(FIXTURE_ROOT) {
            let root = PathBuf::from(root);
            let prefix = root.join("custom npm prefix");
            let entry = prefix.join("codex.cmd");
            let npm = root.join("Program Files").join("nodejs").join("npm.cmd");
            let marker = npm.with_file_name("npm-args.txt");
            let inst = installation(&entry);
            assert!(manager_next_to(&inst.path, "npm").is_none());

            let resolved = resolve_path_default(
                "npm",
                CommandDeadline::from_timeout(Some(TEST_PROBE_TIMEOUT)),
            )
            .unwrap()
            .expect("npm should resolve from the separate PATH directory");
            assert_eq!(resolved, std::fs::canonicalize(&npm).unwrap());
            assert!(resolved.to_string_lossy().starts_with(r"\\?\"));

            let plan = plan_for_install("codex", &inst).unwrap();
            let arguments = format!(
                "uninstall -g --prefix {} @openai/codex",
                quote(&prefix.to_string_lossy())
            );
            let npm_for_batch = windows_shell_compatible_path(&resolved);
            assert_eq!(
                plan.command,
                format!("{} {arguments}", quote(&npm_for_batch.to_string_lossy()))
            );
            assert!(!plan.native);
            assert!(!plan.command.contains(r"\\?\"));
            assert!(!marker.exists(), "planning must not execute npm");

            run_package_uninstall(&plan.command, &ToolLifecycleProgress::noop())
                .expect("PATH npm.cmd should execute via batch call");
            assert_eq!(std::fs::read_to_string(marker).unwrap().trim(), arguments);
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("custom npm prefix");
        let package = prefix.join("node_modules/@openai/codex");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        std::fs::write(
            prefix.join("codex.cmd"),
            "@echo off\r\nrem node_modules/@openai/codex/codex.js\r\n",
        )
        .unwrap();
        let node_dir = temp.path().join("Program Files").join("nodejs");
        std::fs::create_dir_all(&node_dir).unwrap();
        std::fs::write(
            node_dir.join("npm.cmd"),
            "@echo off\r\n>\"%~dp0npm-args.txt\" echo %*\r\nexit /b 0\r\n",
        )
        .unwrap();

        let inherited_path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(node_dir.clone()).chain(std::env::split_paths(&inherited_path)),
        )
        .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "commands::misc::tool_uninstall::tests::windows_npm_path_fallback_uses_batch_compatible_path",
                "--nocapture",
            ])
            .env(FIXTURE_ROOT, temp.path())
            .env("PATH", path)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "PATH fallback regression failed:\n{}\n{}",
            decode_command_output(&output.stdout),
            decode_command_output(&output.stderr)
        );
        assert!(node_dir.join("npm-args.txt").is_file());
    }

    #[test]
    fn npm_layout_ownership_rejects_unrelated_and_local_installs() {
        // 1. Windows `.cmd` must reference the package; unrelated launcher is rejected.
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("node_modules/@openai/codex");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        let executable = temp.path().join("codex.cmd");
        std::fs::write(&executable, "unrelated launcher").unwrap();
        assert!(npm_installation_for_layout("codex", &installation(&executable), true).is_none());
        std::fs::write(
            &executable,
            r#"node "%dp0%\node_modules\@openai\codex\bin\codex.js""#,
        )
        .unwrap();
        assert_eq!(
            npm_installation_for_layout("codex", &installation(&executable), true),
            Some((temp.path().to_path_buf(), "@openai/codex"))
        );

        // 2. Local `node_modules/.bin` and installer launchers are rejected on both layouts.
        for windows in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let release = temp.path().join(".pi/agent/install/releases/1.0");
            let pkg = release.join("node_modules/@earendil-works/pi-coding-agent");
            std::fs::create_dir_all(&pkg).unwrap();
            std::fs::write(
                pkg.join("package.json"),
                r#"{"name":"@earendil-works/pi-coding-agent"}"#,
            )
            .unwrap();
            let target = pkg.join("cli.js");
            std::fs::write(&target, "launcher").unwrap();
            let local_bin = release.join("node_modules/.bin/pi");
            std::fs::create_dir_all(local_bin.parent().unwrap()).unwrap();
            std::fs::write(&local_bin, "launcher").unwrap();
            let inst = ToolInstallation {
                real: std::fs::canonicalize(&target).unwrap(),
                ..installation(&local_bin)
            };
            assert!(npm_installation_for_layout("pi", &inst, windows).is_none());
            assert!(npm_installation_for_layout("pi", &installation(&target), windows).is_none());
            let bin = temp.path().join(".local/bin/pi");
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            std::fs::write(&bin, "#!/bin/sh\nexec release/node_modules/.bin/pi").unwrap();
            assert!(npm_installation_for_layout("pi", &installation(&bin), windows).is_none());
        }

        // 3. POSIX global npm requires `lib/node_modules` AND a matching `<prefix>/bin/<tool>`.
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("custom prefix");
        let pkg = prefix.join("lib/node_modules/@openai/codex");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        let target = pkg.join("codex.js");
        std::fs::write(&target, "launcher").unwrap();
        let inst = ToolInstallation {
            path: prefix.join("bin/codex").to_string_lossy().into_owned(),
            ..installation(&target)
        };
        assert_eq!(
            npm_installation_for_layout("codex", &inst, false),
            Some((prefix, "@openai/codex"))
        );
        let unrelated = ToolInstallation {
            path: temp.path().join("bin/codex").to_string_lossy().into_owned(),
            ..inst
        };
        assert!(npm_installation_for_layout("codex", &unrelated, false).is_none());
    }

    /// OpenCode 2 is `@opencode/cli`; looking only for `opencode-ai` left it un-uninstallable.
    #[test]
    fn opencode_v2_npm_install_is_owned_by_its_own_package() {
        for (package, dir) in [
            ("opencode-ai", "opencode-ai"),
            ("@opencode/cli", "@opencode/cli"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let prefix = temp.path().join("prefix");
            let pkg = prefix.join("lib/node_modules").join(dir);
            std::fs::create_dir_all(pkg.join("bin")).unwrap();
            std::fs::write(
                pkg.join("package.json"),
                format!(r#"{{"name":"{package}"}}"#),
            )
            .unwrap();
            let target = pkg.join("bin/opencode.exe");
            std::fs::write(&target, "binary").unwrap();
            let inst = ToolInstallation {
                path: prefix.join("bin/opencode").to_string_lossy().into_owned(),
                ..installation(&target)
            };
            assert_eq!(
                npm_installation_for_layout("opencode", &inst, false),
                Some((prefix.clone(), package))
            );
        }

        // Windows npm shim of a 2.x install.
        let temp = tempfile::tempdir().unwrap();
        let pkg = temp.path().join("node_modules/@opencode/cli");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("package.json"), r#"{"name":"@opencode/cli"}"#).unwrap();
        let shim = temp.path().join("opencode.cmd");
        std::fs::write(
            &shim,
            r#""%dp0%\node_modules\@opencode\cli\bin\opencode.exe"   %*"#,
        )
        .unwrap();
        assert_eq!(
            npm_installation_for_layout("opencode", &installation(&shim), true),
            Some((temp.path().to_path_buf(), "@opencode/cli"))
        );
    }

    #[test]
    fn unverified_sources_and_receipts_do_not_prove_ownership() {
        for (tool, manager) in [
            ("codex", "volta"),
            ("opencode", "pnpm"),
            ("openclaw", "bun"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let entry = temp.path().join(format!("{tool}.cmd"));
            std::fs::write(&entry, "unrelated launcher").unwrap();
            for suffix in ["", ".cmd", ".exe"] {
                std::fs::write(temp.path().join(format!("{manager}{suffix}")), "manager").unwrap();
            }
            let inst = ToolInstallation {
                source: manager.into(),
                ..installation(&entry)
            };
            assert!(plan_for_install(tool, &inst).is_err());
            assert!(entry.exists());
        }

        // MiniMax installer receipt alone does not authorize native or global npm removal.
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("custom minimax");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("install.json"),
            serde_json::json!({
                "product": "minimax-code", "updateOwner": "npm-prefix", "prefix": root,
            })
            .to_string(),
        )
        .unwrap();
        #[cfg(target_os = "windows")]
        let entry = root.join("mcode.cmd");
        #[cfg(not(target_os = "windows"))]
        let entry = root.join("bin/mcode");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        for contents in ["#!/bin/sh\nexec release/mcode", "MZ"] {
            std::fs::write(&entry, contents).unwrap();
            assert!(plan_for_install("mcode", &installation(&entry)).is_err());
        }
    }

    #[test]
    fn native_layout_ownership_requires_matching_installer_binary() {
        let temp = tempfile::tempdir().unwrap();

        // Unknown binary is neither npm nor native.
        let unknown = temp.path().join("codex.exe");
        std::fs::write(&unknown, "MZ").unwrap();
        assert!(package_uninstall_command("codex", &installation(&unknown))
            .unwrap()
            .is_none());
        assert!(!known_native_install("codex", &installation(&unknown)));

        // Launcher in installer dir pointing to an unrelated binary is rejected.
        for (tool, launcher) in [
            ("grok", ".grok/bin/grok"),
            ("codex", "Programs/OpenAI/Codex/bin/codex.exe"),
        ] {
            let inst = ToolInstallation {
                path: temp.path().join(launcher).to_string_lossy().into_owned(),
                ..installation(&unknown)
            };
            assert!(!known_native_install(tool, &inst));
        }

        // User shell wrapper in `~/.local/bin` is rejected; ELF/Mach-O native binary is accepted.
        let local_bin = temp.path().join(".local/bin");
        std::fs::create_dir_all(&local_bin).unwrap();
        let claude = local_bin.join("claude");
        std::fs::write(&claude, "#!/bin/sh\necho my wrapper\n").unwrap();
        assert!(plan_for_install("claude", &installation(&claude)).is_err());
        std::fs::write(&claude, b"\x7fELF").unwrap();
        assert!(
            plan_for_install("claude", &installation(&claude))
                .unwrap()
                .native
        );

        let omp = local_bin.join("omp");
        std::fs::write(&omp, [0xcf, 0xfa, 0xed, 0xfe]).unwrap();
        assert!(known_native_install("omp", &installation(&omp)));
        let omp_script = temp.path().join("omp");
        std::fs::write(&omp_script, "#!/usr/bin/env bun\n").unwrap();
        assert!(!known_native_install("omp", &installation(&omp_script)));

        for (tool, binary) in [
            ("grok", ".grok/downloads/grok-linux-x86_64"),
            ("grok", ".grok/bin/grok-1.1.0-beta.1.exe"),
            (
                "codex",
                ".codex/packages/standalone/releases/0.157.0-linux/bin/codex",
            ),
            ("opencode", ".opencode/bin/opencode"),
            ("agy", ".local/bin/agy"),
            ("agy", "AppData/Local/agy/bin/agy.exe"),
        ] {
            let path = temp.path().join(binary);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"\x7fELF").unwrap();
            assert!(known_native_install(tool, &installation(&path)), "{binary}");
            let script_channel = ToolInstallation {
                source: "curl".into(),
                ..installation(&path)
            };
            assert!(known_native_install(tool, &script_channel), "{binary}");
            let package_channel = ToolInstallation {
                source: "yarn".into(),
                ..installation(&path)
            };
            assert!(!known_native_install(tool, &package_channel), "{binary}");
        }
    }

    #[test]
    fn opencode_native_removal_includes_only_the_v2_installer_alias() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join(".opencode/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let entry = bin.join("opencode");
        std::fs::write(&entry, b"\x7fELF").unwrap();
        let inst = installation(&entry);
        assert!(!native_removal_paths("opencode", &inst)
            .iter()
            .any(|path| path.ends_with("opencode2")));

        let alias = bin.join("opencode2");
        std::fs::write(
            &alias,
            "#!/bin/sh\nexec \"$(dirname \"$0\")/opencode\" \"$@\"\n",
        )
        .unwrap();
        let cmd = bin.join("opencode2.cmd");
        std::fs::write(
            &cmd,
            "@echo off\r\n\"%~dp0opencode.exe\" %*\r\nexit /b %errorlevel%\r\n",
        )
        .unwrap();
        let paths = native_removal_paths("opencode", &inst);
        assert!(paths.contains(&inst.real.parent().unwrap().join("opencode2")));
        assert!(paths.contains(&inst.real.parent().unwrap().join("opencode2.cmd")));

        // A user's own script under that name stays.
        std::fs::write(&alias, "#!/bin/sh\necho mine\n").unwrap();
        assert!(!native_removal_paths("opencode", &inst)
            .contains(&inst.real.parent().unwrap().join("opencode2")));
    }

    #[test]
    fn openclaw_removes_only_the_service_before_its_npm_package() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(target_os = "windows")]
        let modules = temp.path().join("node_modules");
        #[cfg(not(target_os = "windows"))]
        let modules = temp.path().join("lib/node_modules");
        let package = modules.join("openclaw");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name":"openclaw"}"#).unwrap();
        let executable = package.join("openclaw.mjs");
        std::fs::write(&executable, "launcher").unwrap();
        #[cfg(target_os = "windows")]
        let entry = temp.path().join("openclaw.cmd");
        #[cfg(not(target_os = "windows"))]
        let entry = temp.path().join("bin/openclaw");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "node node_modules/openclaw/openclaw.mjs").unwrap();
        let inst = ToolInstallation {
            real: if cfg!(target_os = "windows") {
                std::fs::canonicalize(&entry).unwrap()
            } else {
                std::fs::canonicalize(executable).unwrap()
            },
            ..installation(&entry)
        };
        write_fixture_npm(&entry);
        let plan = plan_for_install("openclaw", &inst).unwrap();
        assert!(plan.command.starts_with(&format!(
            "{} uninstall --service --yes --non-interactive && ",
            quote(&inst.path)
        )));
        assert!(plan.command.contains("uninstall -g --prefix"));
        for flag in ["--all", "--state", "--workspace", "--app"] {
            assert!(!plan.command.contains(flag));
        }
        assert!(entry.exists(), "planning must not execute uninstaller");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_service_failure_blocks_package_removal_and_success_continues() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("prefix with spaces");
        let package = root.join("node_modules/openclaw");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), r#"{"name":"openclaw"}"#).unwrap();
        let entry = root.join("openclaw.cmd");
        let marker = root.join("npm-ran.txt");
        let npm = root.join("npm.cmd");
        std::fs::write(
            &npm,
            format!(
                "@echo off\r\necho removed>\"{}\"\r\nexit /b 0\r\n",
                marker.display()
            ),
        )
        .unwrap();
        for exit_code in [23, 0] {
            std::fs::write(
                &entry,
                format!(
                    "@echo off\r\nrem node_modules/openclaw/openclaw.mjs\r\nexit /b {exit_code}\r\n"
                ),
            )
            .unwrap();
            let plan = plan_for_install("openclaw", &installation(&entry)).unwrap();
            let result = run_package_uninstall(&plan.command, &ToolLifecycleProgress::noop());
            assert_eq!(result.is_ok(), exit_code == 0);
            assert_eq!(marker.exists(), exit_code == 0);
        }
    }

    #[test]
    fn wsl_uninstall_checks_the_selected_linux_prefix() {
        let command = wsl_uninstall_command(
            "codex",
            "/usr/local/bin/codex",
            "/usr/local/lib/node_modules/@openai/codex/bin/codex.js",
        )
        .unwrap();
        assert!(command.starts_with("sh -c '"));
        assert!(command.contains("command -v codex"));
        assert!(command.contains("/lib/node_modules/@openai/codex/"));
        assert!(command.contains("npm uninstall -g --prefix"));
        assert!(!command.contains("call "));
        assert!(command.contains("[ ! -L"));
        let opencode_v2 = wsl_uninstall_command(
            "opencode",
            "/usr/local/bin/opencode",
            "/usr/local/lib/node_modules/@opencode/cli/bin/opencode.exe",
        )
        .unwrap();
        assert!(opencode_v2.contains("/lib/node_modules/@opencode/cli/"));
        assert!(opencode_v2.contains("npm uninstall -g --prefix"));
        assert!(opencode_v2.contains(" @opencode/cli && "));
        for (path, real) in [
            ("/usr/local/bin/codex", "/usr/local/Cellar/mise/1/bin/mise"),
            (
                "/home/me/project/node_modules/.bin/codex",
                "/home/me/project/node_modules/@openai/codex/bin/codex.js",
            ),
            (
                "/home/me/.local/bin/codex",
                "/home/me/release/lib/node_modules/@openai/codex/bin/codex.js",
            ),
        ] {
            assert!(wsl_uninstall_command("codex", path, real).is_err());
        }
        // mise owns the directories of its npm backend, not those of its Node (#11194).
        for (dir, allowed) in [("npm-openai-codex/1.0.0", false), ("node/24.0.0", true)] {
            let prefix = format!("/home/me/.local/share/mise/installs/{dir}");
            let command = wsl_uninstall_command(
                "codex",
                &format!("{prefix}/bin/codex"),
                &format!("{prefix}/lib/node_modules/@openai/codex/bin/codex.js"),
            );
            assert_eq!(command.is_ok(), allowed, "{dir}");
        }

        let hermes = wsl_uninstall_command(
            "hermes",
            "/home/me/.local/bin/hermes",
            "/home/me/hermes/venv/bin/hermes",
        )
        .unwrap();
        assert!(hermes.contains("uninstall --yes"));
        assert!(!hermes.contains("pip") && !hermes.contains("--full"));

        let openclaw = wsl_uninstall_command(
            "openclaw",
            "/usr/local/bin/openclaw",
            "/usr/local/lib/node_modules/openclaw/openclaw.mjs",
        )
        .unwrap();
        assert!(openclaw.contains("uninstall --service --yes --non-interactive && npm uninstall"));
    }

    #[cfg(unix)]
    #[test]
    fn wsl_update_refuses_prerelease_before_invoking_npm() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Stdio;
        let directory = tempfile::tempdir().unwrap();
        let root = tempfile::Builder::new()
            .prefix("npm\\prefix")
            .tempdir_in(directory.path())
            .unwrap();
        let entry = root.path().join("opencode");
        let npm = root.path().join("bin/npm");
        let marker = root.path().join("updated");
        std::fs::create_dir_all(npm.parent().unwrap()).unwrap();
        std::fs::write(
            &npm,
            format!(
                "#!/bin/sh\ntouch {}\n",
                shell_single_quote(marker.to_str().unwrap())
            ),
        )
        .unwrap();
        std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
        let manifest = root
            .path()
            .join("lib/node_modules/opencode-ai/package.json");
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::write(&manifest, r#"{"name":"opencode-ai","version":"2.3.2"}"#).unwrap();
        let nonce = "cc-switch-test-nonce";
        let run_probe = |timeout, path: &str| {
            let probe = wsl_opencode_version_script(
                entry.to_str().unwrap(),
                entry.canonicalize().unwrap().to_str().unwrap(),
                root.path().to_str().unwrap(),
                "opencode-ai",
                nonce,
            );
            let probe = format!("printf '22.14.0'; printf '2.3.2-next.1' >&2; {probe}");
            let mut command = std::process::Command::new("/bin/sh");
            command
                .args(["-c", &probe])
                .env("PATH", path)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            isolate_child_process_group(&mut command);
            wait_child_output(
                command.spawn().unwrap(),
                CommandDeadline::from_timeout(Some(timeout)),
            )
        };
        let path = "/usr/bin:/bin:/usr/sbin:/sbin";
        for (version, allowed) in [
            ("1.19.6-beta.1", false),
            ("18446744073709551616.3.2-beta.1", false),
            ("２.３.２-beta.1", false),
            ("opencode ２.３.２-beta.1\n2.3.2", false),
            ("", false),
            ("2.3.2--preview.1", false),
            ("2.3.2-next.1", false),
            ("1.19.6", true),
            ("2.3.2", true),
            ("2.3.2+linux-x64", true),
            ("2.3.2-next.1+linux-x64", false),
            ("opencode 2.3.2-next.1\nA newer release is available", false),
            ("opencode 2.3.2 (OpenCode)", true),
            ("version not available", false),
            ("Node 22.14.0", false),
            ("Node 22.14.0\n2.3.2-next.1", false),
            ("Node 22.14.0\n2.3.2", true),
            ("22.14.0\n2.3.2-next.1", false),
            ("2.3.2\n2.3.2-next.1", false),
            ("opencode 2.3.2\nopencode 2.3.2", true),
        ] {
            for stderr in [false, true] {
                let _ = std::fs::remove_file(&marker);
                let redirect = if stderr { " >&2" } else { "" };
                std::fs::write(
                    &entry,
                    format!("#!/bin/sh\nprintf '%s\\n' '{version}'{redirect}\n"),
                )
                .unwrap();
                std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
                let output = run_probe(std::time::Duration::from_secs(2), path).unwrap();
                let verified = validate_wsl_opencode_version(&output, nonce);
                assert_eq!(verified.is_ok(), allowed, "{version}: {verified:?}");
                if let Ok(proof) = &verified {
                    let script = wsl_opencode_update_script(
                        entry.to_str().unwrap(),
                        entry.canonicalize().unwrap().to_str().unwrap(),
                        root.path().to_str().unwrap(),
                        "opencode-ai",
                        proof,
                    );
                    assert!(std::process::Command::new("/bin/sh")
                        .args(["-c", &script])
                        .env("PATH", path)
                        .status()
                        .unwrap()
                        .success());
                }
                assert_eq!(marker.exists(), allowed);
            }
        }
        std::fs::write(&entry, "#!/bin/sh\nprintf '%s\\n' 'probe details'\nprintf '%s\\n' 'missing Node runtime' >&2\nexit 23\n").unwrap();
        let _ = std::fs::remove_file(&marker);
        let output = run_probe(std::time::Duration::from_secs(2), path).unwrap();
        let error = validate_wsl_opencode_version(&output, nonce).unwrap_err();
        assert!(
            error.contains("probe details")
                && error.contains("missing Node runtime")
                && error.contains("23")
        );
        assert!(!marker.exists());
        let good_node = root.path().join("bin/node");
        let bad_dir = root.path().join("incompatible-node");
        std::fs::create_dir_all(&bad_dir).unwrap();
        let bad_node = bad_dir.join("node");
        for (node, script) in [
            (&good_node, "#!/bin/sh\nprintf '%s\\n' '2.3.2'\n"),
            (&bad_node, "#!/bin/sh\nexit 69\n"),
        ] {
            std::fs::write(node, script).unwrap();
            std::fs::set_permissions(node, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(&entry, "#!/usr/bin/env node\n").unwrap();
        let output = run_probe(
            std::time::Duration::from_secs(2),
            &format!("{}:{path}", bad_dir.display()),
        )
        .unwrap();
        assert!(validate_wsl_opencode_version(&output, nonce).is_ok());
        // An in-place replacement at the same path invalidates the confirmed probe.
        std::fs::write(&entry, "#!/bin/sh\nprintf '2.3.2\\n'\n").unwrap();
        let output = run_probe(std::time::Duration::from_secs(2), path).unwrap();
        let proof = validate_wsl_opencode_version(&output, nonce).unwrap();
        let script = wsl_opencode_update_script(
            entry.to_str().unwrap(),
            entry.canonicalize().unwrap().to_str().unwrap(),
            root.path().to_str().unwrap(),
            "opencode-ai",
            &proof,
        );
        for changed in [&entry, &manifest] {
            let original = std::fs::read(changed).unwrap();
            std::fs::write(changed, "changed to a prerelease").unwrap();
            assert!(!std::process::Command::new("/bin/sh")
                .args(["-c", &script])
                .env("PATH", path)
                .output()
                .unwrap()
                .status
                .success());
            std::fs::write(changed, original).unwrap();
            assert!(!marker.exists());
        }
        std::fs::write(&entry, "#!/bin/sh\nexec sleep 5\n").unwrap();
        let started = std::time::Instant::now();
        assert!(run_probe(std::time::Duration::from_millis(100), path).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(!marker.exists());
    }

    #[test]
    fn wsl_probe_and_shell_flag_parsing() {
        let p = "echo s; codex --version";
        assert_eq!(
            wsl_auto_shell_command(p, None),
            format!("\"${{SHELL:-sh}}\" -lic '{p}' 2>/dev/null || \"${{SHELL:-sh}}\" -lc '{p}' 2>/dev/null || \"${{SHELL:-sh}}\" -c '{p}'")
        );
        assert_eq!(
            wsl_auto_shell_command(p, Some("-lc")),
            format!("\"${{SHELL:-sh}}\" -lc '{p}'")
        );

        assert_eq!(
            parse_wsl_shell_flag(
                "noise\n__CC_SWITCH_SHELL_FLAG__ -lc\n__CC_SWITCH_UNINSTALL__\n/a\n/b\n"
            ),
            Ok("-lc")
        );
        assert!(parse_wsl_shell_flag("__CC_SWITCH_UNINSTALL__\n/a\n/b\n").is_err());
        assert!(parse_wsl_shell_flag("__CC_SWITCH_SHELL_FLAG__ -x\n").is_err());

        assert_eq!(
            parse_wsl_installation(
                "login output\n__CC_SWITCH_UNINSTALL__\n/usr/bin/codex\n/opt/codex\n"
            )
            .unwrap(),
            ("/usr/bin/codex".into(), "/opt/codex".into())
        );
        assert!(parse_wsl_installation("__CC_SWITCH_UNINSTALL__\ncodex\n/opt/codex\n").is_err());
        assert!(parse_wsl_installation(
            "__CC_SWITCH_UNINSTALL__\n/usr/bin/codex\n/opt/codex\nextra\n"
        )
        .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn wsl_auto_probe_and_removal_match_the_version_check_shell() {
        use std::{fs, os::unix::fs::PermissionsExt};
        for shell in ["/bin/bash", "/bin/dash"] {
            if !Path::new(shell).exists() {
                continue;
            }
            let home = tempfile::tempdir().unwrap();
            let rc_bin = home.path().join("interactive");
            let base_bin = home.path().join("base");
            for dir in [&rc_bin, &base_bin] {
                fs::create_dir_all(dir).unwrap();
                let tool = dir.join("codex");
                fs::write(&tool, "#!/bin/sh\necho 1.0.0\n").unwrap();
                fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
            }
            let export = format!("export PATH='{}':\"$PATH\"\n", rc_bin.display());
            fs::write(
                home.path().join(".bashrc"),
                format!("case $- in *i*) ;; *) return ;; esac\n{export}"),
            )
            .unwrap();
            fs::write(home.path().join(".profile"), ". \"$HOME/.bashrc\"\n").unwrap();
            fs::write(home.path().join(".shrc"), &export).unwrap();
            let run = |args: &[&str]| {
                let mut command = std::process::Command::new("sh");
                command
                    .args(args)
                    .env_clear()
                    .env("HOME", home.path())
                    .env("SHELL", shell)
                    .env("PATH", format!("{}:/usr/bin:/bin", base_bin.display()))
                    .stdin(std::process::Stdio::null());
                if shell.ends_with("dash") {
                    command.env("ENV", home.path().join(".shrc"));
                }
                let output = command.output().unwrap();
                assert!(output.status.success(), "{shell}: {output:?}");
                String::from_utf8_lossy(&output.stdout).into_owned()
            };
            let last = |out: String| out.lines().last().unwrap_or_default().to_string();
            let rc_tool = rc_bin.join("codex").display().to_string();
            let base_tool = base_bin.join("codex").display().to_string();

            let detected = last(run(&[
                "-c",
                &wsl_auto_shell_command("command -v codex", None),
            ]));
            assert_eq!(detected, rc_tool, "{shell}: version check");
            assert_eq!(last(run(&["-c", "command -v codex"])), base_tool);

            let probe = wsl_probe_script("codex");
            let mut args = vec!["-c", WSL_SHELL_PROBE_LAUNCHER, "cc-switch", &probe];
            args.extend(WSL_AUTO_SHELL_FLAGS);
            let stdout = run(&args);
            let (path, _) = parse_wsl_installation(&stdout).unwrap();
            assert_eq!(path, detected, "{shell}: uninstall probe");
            let flag = parse_wsl_shell_flag(&stdout).unwrap();
            assert_eq!(flag, "-lic", "{shell}");
            let removal = run(&[
                "-c",
                WSL_SHELL_RUN_LAUNCHER,
                "cc-switch",
                "command -v codex",
                flag,
            ]);
            assert_eq!(last(removal), detected, "{shell}: removal");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn wsl_uninstall_passes_the_script_verbatim_to_the_selected_shell() {
        let script = wsl_uninstall_command(
            "codex",
            "/home/me/npm prefix's/bin/codex",
            "/home/me/npm prefix's/lib/node_modules/@openai/codex/bin/codex.js",
        )
        .unwrap();
        let fish = WslShellPreferenceInput {
            wsl_shell: Some("/usr/bin/fish".into()),
            wsl_shell_flag: Some("-lc".into()),
        };
        let explicit = WslShell::from_pref(Some(&fish)).unwrap();
        assert_eq!(explicit.probe_args(&script), ["fish", "-lc", &script]);
        let process = wsl_process("Ubuntu", &explicit.run_args(&script, None)).unwrap();
        let args: Vec<_> = process
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["-d", "Ubuntu", "--exec", "fish", "-lc", &script]);
        assert!(wsl_process("invalid distro", &[&script]).is_err());

        let launcher = |s: &'static str| ["sh", "-c", s, "cc-switch", script.as_str()];
        let auto = WslShell::from_pref(None).unwrap();
        let mut probe = launcher(WSL_SHELL_PROBE_LAUNCHER).to_vec();
        probe.extend(WSL_AUTO_SHELL_FLAGS);
        assert_eq!(auto.probe_args(&script), probe);
        let mut run = launcher(WSL_SHELL_RUN_LAUNCHER).to_vec();
        run.push("-lic");
        assert_eq!(auto.run_args(&script, Some("-lic")), run);

        for invalid in [
            WslShellPreferenceInput {
                wsl_shell: Some("other".into()),
                wsl_shell_flag: None,
            },
            WslShellPreferenceInput {
                wsl_shell: None,
                wsl_shell_flag: Some("-x".into()),
            },
        ] {
            assert!(WslShell::from_pref(Some(&invalid)).is_err());
        }
    }

    #[test]
    fn brew_uninstall_allows_only_verified_formula_or_cask() {
        for (tool, real) in [
            ("codex", "/opt/homebrew/Cellar/mise/1/bin/mise"),
            ("claude", "/opt/homebrew/Cellar/volta/1/bin/volta-shim"),
            ("grok", "/opt/homebrew/Cellar/grok/1/bin/grok"),
            ("claude", "/opt/homebrew/Cellar/claude-code/1/bin/claude"),
            ("codex", "/opt/homebrew/Cellar/codex/1/bin/codex"),
            ("codex", "/opt/homebrew/Caskroom/unrelated/1/bin/codex"),
            ("gemini", "/opt/homebrew/Caskroom/gemini-cli/1/gemini"),
            ("qodercn", "/opt/homebrew/Caskroom/qodercli/1/qodercli"),
        ] {
            let inst = ToolInstallation {
                path: format!("/Users/me/.local/share/mise/shims/{tool}"),
                real: real.into(),
                version: None,
                runnable: false,
                error: None,
                exited_with_error: false,
                source: "homebrew".into(),
                is_path_default: true,
            };
            assert!(plan_for_install(tool, &inst).is_err(), "{tool}: {real}");
        }

        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().to_string_lossy().replace('\\', "/");
        let brew = format!("{prefix}/bin/brew");
        std::fs::create_dir_all(temp.path().join("bin")).unwrap();
        std::fs::write(&brew, "fixture brew").unwrap();

        for (tool, location, token, flag) in [
            ("claude", "Caskroom", "claude-code", "--cask"),
            ("claude", "Caskroom", "claude-code@latest", "--cask"),
            ("codex", "Caskroom", "codex", "--cask"),
            ("qoder", "Caskroom", "qodercli", "--cask"),
            ("gemini", "Cellar", "gemini-cli", "--formula"),
            ("opencode", "Cellar", "opencode", "--formula"),
            ("opencode", "Cellar", "opencode-v2", "--formula"),
            ("agy", "Caskroom", "antigravity-cli", "--cask"),
            ("codebuddy", "Cellar", "codebuddy-code", "--formula"),
            ("omp", "Cellar", "omp", "--formula"),
        ] {
            let real = format!("{prefix}/{location}/{token}/1/bin/{tool}");
            let command = brew_uninstall_command(tool, &real).unwrap().unwrap();
            assert_eq!(
                command,
                format!("{} uninstall {flag} {}", quote(&brew), quote(token))
            );
        }
        let inst = ToolInstallation {
            path: format!("{prefix}/bin/gemini"),
            real: format!(
                "{prefix}/Cellar/gemini-cli/1/libexec/lib/node_modules/@google/gemini-cli/dist/index.js"
            )
            .into(),
            version: None,
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "homebrew".into(),
            is_path_default: true,
        };
        let plan = plan_for_install("gemini", &inst).unwrap();
        assert!(plan.command.contains("uninstall --formula") && !plan.command.contains("npm"));
        std::fs::remove_file(&brew).unwrap();
        assert!(plan_for_install("gemini", &inst).is_err());
    }

    #[test]
    fn hermes_plan_uses_the_selected_cli_without_python_or_pip() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let entry = bin.join("hermes");
        std::fs::write(&entry, "hermes launcher").unwrap();
        let inst = installation(&entry);
        let plan = plan_for_install("hermes", &inst).unwrap();
        assert_eq!(
            plan.command,
            format!("{} uninstall --yes", quote(&inst.path))
        );
        assert!(entry.exists(), "preparing a plan must be read-only");
        std::fs::write(bin.join("python"), "unrelated Python").unwrap();
        assert_eq!(plan_for_install("hermes", &inst).unwrap(), plan);
    }

    #[test]
    fn confirmation_and_native_removal_reject_changed_targets_and_keep_config() {
        let temp = tempfile::tempdir().unwrap();
        let entry = temp.path().join("hermes");
        std::fs::write(&entry, "launcher").unwrap();
        let plan = plan_for_install("hermes", &installation(&entry)).unwrap();
        assert!(validate_confirmed_plan(&plan, &plan).is_ok());

        for mutate in [
            |p: &mut ToolUninstallPlan| p.path.push_str("-other"),
            |p: &mut ToolUninstallPlan| p.real_path.push_str("-other"),
            |p: &mut ToolUninstallPlan| p.command.push_str(" --full"),
            |p: &mut ToolUninstallPlan| p.wsl_distro = Some("Ubuntu".into()),
        ] {
            let mut changed = plan.clone();
            mutate(&mut changed);
            assert!(validate_confirmed_plan(&changed, &plan).is_err());
        }

        // Native removal rejects mismatched real target and preserves sibling config files.
        let executable = temp.path().join("claude.exe");
        let config = temp.path().join("settings.json");
        std::fs::write(&executable, "MZ").unwrap();
        std::fs::write(&config, "settings").unwrap();
        let mut wrong = installation(&executable);
        wrong.real = temp.path().join("another.exe");
        assert!(remove_native_files(&wrong, std::slice::from_ref(&executable)).is_err());
        assert!(executable.exists());

        let inst = installation(&executable);
        remove_native_files(&inst, std::slice::from_ref(&inst.real)).unwrap();
        assert!(!executable.exists());
        assert_eq!(std::fs::read_to_string(config).unwrap(), "settings");
    }

    #[cfg(unix)]
    #[test]
    fn removal_verification_rejects_dangling_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let entry = temp.path().join("codex");
        std::os::unix::fs::symlink(temp.path().join("missing-mise"), &entry).unwrap();
        assert!(!entry.exists());
        assert!(verify_removed("codex", &entry.to_string_lossy()).is_err());
        std::fs::remove_file(&entry).unwrap();
        assert!(verify_removed("codex", &entry.to_string_lossy()).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn grok_native_removal_covers_every_installer_binary_and_launcher() {
        use std::os::unix::fs::symlink;
        assert!(!is_grok_binary_name("bin", "grok-latest"));
        assert!(!is_grok_binary_name(
            "downloads",
            "grok-1.0.3-freebsd-x86_64"
        ));
        assert!(!is_grok_binary_name("lib", "grok-1.0.50"));

        let temp = tempfile::tempdir().unwrap();
        assert!(grok_native_root(&temp.path().join("tools/bin/grok-1.0.50")).is_none());

        let root = std::fs::canonicalize(temp.path()).unwrap().join(".grok");
        let bin = root.join("bin");
        let downloads = root.join("downloads");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        let current = bin.join("grok-1.0.50");
        let previous = bin.join("grok-1.0.46");
        let fetched = downloads.join("grok-1.0.3-macos-aarch64");
        let legacy = downloads.join("grok-macos-aarch64");
        for binary in [&current, &previous, &fetched, &legacy] {
            std::fs::write(binary, [0xcf, 0xfa, 0xed, 0xfe]).unwrap();
        }
        let config = root.join("config.toml");
        let session = root.join("sessions/one.json");
        std::fs::create_dir_all(session.parent().unwrap()).unwrap();
        std::fs::write(&config, "[cli]\ninstaller = \"internal\"\n").unwrap();
        std::fs::write(&session, "{}").unwrap();
        let notes = bin.join("grok-notes.txt");
        std::fs::write(&notes, "user file").unwrap();
        let unrelated = temp.path().join("elsewhere");
        std::fs::write(&unrelated, [0x7f, b'E', b'L', b'F']).unwrap();
        symlink("grok-1.0.50", bin.join("grok")).unwrap();
        symlink("../downloads/grok-1.0.3-macos-aarch64", bin.join("agent")).unwrap();
        let foreign_agent = root.join("bin/agent.exe");
        symlink(&unrelated, &foreign_agent).unwrap();

        let inst = ToolInstallation {
            path: bin.join("grok").to_string_lossy().into_owned(),
            ..installation(&current)
        };
        assert!(known_native_install("grok", &inst));
        let (plan, removals) = plan_and_removals("grok", &inst).unwrap();
        assert!(plan.native);
        assert_eq!(removals.first(), Some(&bin.join("grok")));
        for path in [&current, &previous, &fetched, &legacy, &bin.join("agent")] {
            assert!(removals.contains(path), "{}", path.display());
            assert!(plan.command.contains(&*path.to_string_lossy()));
        }
        for kept in [&config, &session, &notes, &unrelated, &foreign_agent] {
            assert!(!removals.contains(kept), "{}", kept.display());
        }

        remove_native_files(&inst, &removals).unwrap();
        assert!(std::fs::symlink_metadata(bin.join("grok")).is_err());
        assert!(std::fs::symlink_metadata(bin.join("agent")).is_err());
        for path in [&current, &previous, &fetched, &legacy] {
            assert!(!path.exists());
        }
        for kept in [&config, &session, &notes, &unrelated] {
            assert!(kept.exists());
        }
        assert!(std::fs::symlink_metadata(&foreign_agent).is_ok());
    }

    #[test]
    fn grok_unified_native_removal_recognizes_agent_host_layout() {
        assert!(is_grok_binary_name(
            "downloads",
            "agent-host-2.0.31-windows-x86_64.exe"
        ));
        assert!(is_grok_binary_name(
            "downloads",
            "agent-host-2.0.31-macos-aarch64"
        ));
        assert!(is_grok_binary_name("bin", "grok"));
        assert!(is_grok_binary_name("bin", "grok.exe"));
        for bare_alias in [
            "agent-host",
            "agent-host.exe",
            "agent",
            "agent.exe",
            "gork",
            "gork.exe",
        ] {
            assert!(!is_grok_binary_name("bin", bare_alias), "{bare_alias}");
        }

        let temp = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(temp.path()).unwrap();
        let root = home.join(".grok");
        let bin = root.join("bin");
        let downloads = root.join("downloads");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();

        let unified_bytes = b"MZ\x90\x00unified-2.0.31";
        let dl = downloads.join("agent-host-2.0.31-windows-x86_64.exe");
        let agent_host = bin.join("agent-host.exe");
        let grok = bin.join("grok.exe");
        let agent = bin.join("agent.exe");
        let gork = bin.join("gork.exe");
        for path in [&dl, &agent_host, &grok, &agent] {
            std::fs::write(path, unified_bytes).unwrap();
        }
        std::fs::write(&gork, b"MZ\x90\x00foreign-gork").unwrap();
        assert_eq!(grok_native_root(&dl).as_deref(), Some(root.as_path()));
        let inst = ToolInstallation {
            path: grok.to_string_lossy().into_owned(),
            ..installation(&dl)
        };
        assert!(known_native_install("grok", &inst));
        let files = grok_installer_files(&root);
        for expected in [&dl, &agent_host, &grok, &agent] {
            assert!(files.contains(expected), "{}", expected.display());
        }
        assert!(!files.contains(&gork));

        // Once gork.exe matches the verified unified binary, it is included in cleanup.
        std::fs::write(&gork, unified_bytes).unwrap();
        assert!(grok_installer_files(&root).contains(&gork));

        // Legacy grok.exe coexisting with unrelated same-named executables only deletes grok.exe.
        let legacy_temp = tempfile::tempdir().unwrap();
        let legacy_root = std::fs::canonicalize(legacy_temp.path())
            .unwrap()
            .join(".grok");
        let legacy_bin = legacy_root.join("bin");
        std::fs::create_dir_all(&legacy_bin).unwrap();
        let legacy_grok = legacy_bin.join("grok.exe");
        let foreign_gork = legacy_bin.join("gork.exe");
        let foreign_agent = legacy_bin.join("agent");
        let foreign_host = legacy_bin.join("agent-host.exe");
        std::fs::write(&legacy_grok, b"MZ\x90\x00legacy-1.0").unwrap();
        std::fs::write(&foreign_gork, b"MZ\x90\x00other-gork").unwrap();
        std::fs::write(&foreign_agent, b"\x7fELFother-agent").unwrap();
        std::fs::write(&foreign_host, b"MZ\x90\x00other-host").unwrap();
        let legacy_inst = installation(&legacy_grok);
        let (_plan, removals) = plan_and_removals("grok", &legacy_inst).unwrap();
        assert_eq!(removals, vec![legacy_grok.clone()]);
        remove_native_files(&legacy_inst, &removals).unwrap();
        assert!(!legacy_grok.exists());
        for kept in [&foreign_gork, &foreign_agent, &foreign_host] {
            assert!(kept.exists(), "{}", kept.display());
        }

        // channel-switch.json source stamp verifies agent-host.exe even without downloads/.
        let stamp_meta = std::fs::metadata(&foreign_host).unwrap();
        let stamp_dur = stamp_meta
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        std::fs::write(
            legacy_root.join("channel-switch.json"),
            serde_json::json!({
                "binary": "agent-host",
                "copied": {
                    "source": {
                        "len": stamp_meta.len(),
                        "modified": {
                            "secs_since_epoch": stamp_dur.as_secs(),
                            "nanos_since_epoch": stamp_dur.subsec_nanos()
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let stamped_files = grok_installer_files(&legacy_root);
        assert!(stamped_files.contains(&foreign_host));
        assert!(!stamped_files.contains(&foreign_gork));
        assert!(!stamped_files.contains(&foreign_agent));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            std::fs::write(
                downloads.join("agent-host-2.0.31-macos-aarch64"),
                [0xcf, 0xfa, 0xed, 0xfe],
            )
            .unwrap();
            symlink(
                "../downloads/agent-host-2.0.31-macos-aarch64",
                bin.join("agent-host"),
            )
            .unwrap();
            for name in ["grok", "agent", "gork"] {
                symlink("agent-host", bin.join(name)).unwrap();
            }
            let local_bin = home.join(".local").join("bin");
            std::fs::create_dir_all(&local_bin).unwrap();
            for name in ["grok", "agent", "gork", "agent-host"] {
                symlink(bin.join(name), local_bin.join(name)).unwrap();
            }
            symlink("agent-host", local_bin.join("cursor-agent")).unwrap();
            let foreign = home.join("other").join("cursor-agent");
            std::fs::create_dir_all(foreign.parent().unwrap()).unwrap();
            std::fs::write(&foreign, [0x7f, b'E', b'L', b'F']).unwrap();
            let foreign_link = local_bin.join("cursor-agent-other");
            symlink(&foreign, &foreign_link).unwrap();

            let unix_files = grok_installer_files(&root);
            for name in ["grok", "agent", "gork", "agent-host", "cursor-agent"] {
                assert!(unix_files.contains(&local_bin.join(name)), "{name}");
            }
            assert!(!unix_files.contains(&foreign_link));
            std::fs::remove_file(local_bin.join("cursor-agent")).unwrap();
            symlink(&foreign, local_bin.join("cursor-agent")).unwrap();
            let unix_files_with_foreign = grok_installer_files(&root);
            assert!(!unix_files_with_foreign.contains(&local_bin.join("cursor-agent")));
        }
    }
    #[test]
    fn qoder_native_uninstall_removes_only_its_edition_binaries() {
        let directory = tempfile::tempdir().unwrap();
        for (tool, root, binary) in [
            ("qoder", ".qoder", "qodercli"),
            ("qodercn", ".qoder-cn", "qoderclicn"),
        ] {
            let root = directory.path().join(root);
            let bin = root.join("bin").join(binary);
            std::fs::create_dir_all(&bin).unwrap();
            let current = bin.join(format!("{binary}-1.1.76.exe"));
            let previous = bin.join(format!("{binary}-1.1.75.exe"));
            let launcher = bin.join(format!("{binary}.exe"));
            for path in [&current, &previous, &launcher] {
                std::fs::write(path, b"MZfixture").unwrap();
            }
            let config = root.join("settings.json");
            let session = root.join("projects/session.jsonl");
            std::fs::create_dir_all(session.parent().unwrap()).unwrap();
            std::fs::write(&config, "{}").unwrap();
            std::fs::write(&session, "session").unwrap();
            let notes = bin.join(format!("{binary}-notes.txt"));
            std::fs::write(&notes, b"MZuser file").unwrap();
            let inst = installation(&launcher);
            assert_eq!(
                super::super::tool_discovery::infer_install_source_for_install(
                    tool, &launcher, &inst.real
                ),
                if cfg!(target_os = "windows") {
                    "powershell"
                } else {
                    "curl"
                }
            );
            assert!(known_native_install(tool, &inst));
            assert!(!known_native_install(
                if tool == "qoder" { "qodercn" } else { "qoder" },
                &inst
            ));
            let (plan, removals) = plan_and_removals(tool, &inst).unwrap();
            assert!(plan.native);
            assert!(removals.contains(&std::fs::canonicalize(&current).unwrap()));
            assert!(removals.contains(&std::fs::canonicalize(&previous).unwrap()));
            remove_native_files(&inst, &removals).unwrap();
            for kept in [&config, &session, &notes] {
                assert!(kept.exists());
            }
            for removed in [&current, &previous, &launcher] {
                assert!(!removed.exists());
            }
        }
    }

    #[test]
    fn agy_wsl_uninstall_allows_local_bin_and_rejects_system_paths() {
        assert_eq!(
            agy_wsl_removal(
                "/home/alice/.local/bin/agy",
                "/home/alice/.local/share/agy/agy",
            )
            .unwrap(),
            "rm -f -- '/home/alice/.local/bin/agy' '/home/alice/.local/share/agy/agy'"
        );
        assert_eq!(
            agy_wsl_removal("/home/alice/.local/bin/agy", "/home/alice/.local/bin/agy").unwrap(),
            "rm -f -- '/home/alice/.local/bin/agy'"
        );
        let ok = wsl_uninstall_command(
            "agy",
            "/home/alice/.local/bin/agy",
            "/home/alice/.local/share/agy/agy",
        )
        .unwrap();
        assert!(ok.starts_with("sh -c "), "{ok}");
        assert!(ok.contains("rm -f --"), "{ok}");
        assert!(ok.contains("/home/alice/.local/share/agy/agy"), "{ok}");

        assert!(wsl_uninstall_command("agy", "/usr/bin/agy", "/usr/bin/agy").is_err());
    }

    #[test]
    #[serial_test::serial]
    fn rejects_uninstall_of_agy_desktop_bundled_cli() {
        let home = crate::test_support::TempUserHome::new();
        let agy_bin = home
            .path()
            .join(".gemini")
            .join("bin")
            .join(if cfg!(windows) { "agy.exe" } else { "agy" });
        std::fs::create_dir_all(agy_bin.parent().unwrap()).unwrap();
        std::fs::write(&agy_bin, b"MZfixture").unwrap();
        let inst = installation(&agy_bin);
        let error = plan_for_install("agy", &inst).unwrap_err();
        assert_eq!(error, "This CLI is managed by the desktop application.");
    }

    #[test]
    fn rejects_uninstall_of_opencode_desktop_bundled_cli() {
        let temp = tempfile::tempdir().unwrap();
        let desktop_dir = temp.path().join("Programs/@opencode-aidesktop");
        let sidecar = desktop_dir.join("resources/opencode-cli.exe");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        std::fs::write(desktop_dir.join("OpenCode.exe"), b"MZfixture").unwrap();
        std::fs::write(&sidecar, b"MZfixture").unwrap();
        let inst = installation(&sidecar);
        let error = plan_for_install("opencode", &inst).unwrap_err();
        assert_eq!(error, "This CLI is managed by the desktop application.");

        let v26_dir = temp.path().join("Programs/ai.opencode.desktop");
        let v26_sidecar = v26_dir.join("opencode-cli.exe");
        std::fs::create_dir_all(&v26_dir).unwrap();
        std::fs::write(v26_dir.join("opencode-desktop.exe"), b"MZfixture").unwrap();
        std::fs::write(&v26_sidecar, b"MZfixture").unwrap();
        let v26_inst = installation(&v26_sidecar);
        let error = plan_for_install("opencode", &v26_inst).unwrap_err();
        assert_eq!(error, "This CLI is managed by the desktop application.");

        let mac_bundle = temp.path().join("OpenCode.app");
        let mac_sidecar = mac_bundle.join("Contents/Resources/opencode-cli");
        std::fs::create_dir_all(mac_sidecar.parent().unwrap()).unwrap();
        std::fs::write(mac_bundle.join("Contents/Info.plist"), "<plist/>").unwrap();
        std::fs::write(&mac_sidecar, b"#!/bin/sh\n").unwrap();
        let mut mac_inst = installation(&mac_sidecar);
        mac_inst.path = temp
            .path()
            .join("usr/local/bin/opencode")
            .to_string_lossy()
            .into_owned();
        let error = plan_for_install("opencode", &mac_inst).unwrap_err();
        assert_eq!(error, "This CLI is managed by the desktop application.");

        let linux_prefix = temp.path().join("usr");
        let linux_sidecar = linux_prefix.join("share/opencode/opencode-cli");
        std::fs::create_dir_all(linux_prefix.join("bin")).unwrap();
        std::fs::create_dir_all(linux_sidecar.parent().unwrap()).unwrap();
        std::fs::write(linux_prefix.join("bin/opencode"), b"").unwrap();
        std::fs::write(&linux_sidecar, b"").unwrap();
        let linux_inst = installation(&linux_sidecar);
        let error = plan_for_install("opencode", &linux_inst).unwrap_err();
        assert_eq!(error, "This CLI is managed by the desktop application.");
    }

    #[test]
    fn verified_pnpm_and_bun_installs_use_native_manager_uninstall() {
        let temp = tempfile::tempdir().unwrap();
        let pnpm_home = temp.path().join("pnpm");
        let pnpm_layout = pnpm_home.join("global/5");
        let pnpm_pkg = pnpm_layout.join("node_modules/@anthropic-ai/claude-code");
        std::fs::create_dir_all(&pnpm_pkg).unwrap();
        std::fs::write(
            pnpm_layout.join("package.json"),
            r#"{"dependencies":{"@anthropic-ai/claude-code":"2.1.341"}}"#,
        )
        .unwrap();
        std::fs::write(
            pnpm_pkg.join("package.json"),
            r#"{"name":"@anthropic-ai/claude-code","version":"2.1.341"}"#,
        )
        .unwrap();
        let real_cli = pnpm_pkg.join("cli.js");
        std::fs::write(&real_cli, "console.log('claude')").unwrap();
        let pnpm_mgr_name = if cfg!(windows) { "pnpm.cmd" } else { "pnpm" };
        std::fs::write(pnpm_home.join(pnpm_mgr_name), "fixture pnpm").unwrap();
        let claude_launcher = pnpm_home.join(if cfg!(windows) {
            "claude.cmd"
        } else {
            "claude"
        });
        std::fs::write(
            &claude_launcher,
            r#"@"%basedir%\global\5\node_modules\.pnpm\@anthropic-ai+claude-code@2.1.341\node_modules\@anthropic-ai\claude-code\cli.js" %*"#,
        )
        .unwrap();
        let claude_inst = ToolInstallation {
            real: real_cli.canonicalize().unwrap(),
            source: "pnpm".into(),
            ..installation(&claude_launcher)
        };
        let claude_plan = plan_for_install("claude", &claude_inst).unwrap();
        assert!(!claude_plan.native);
        assert!(
            claude_plan
                .command
                .contains("remove -g @anthropic-ai/claude-code")
                || claude_plan
                    .command
                    .contains("remove -g '@anthropic-ai/claude-code'"),
            "{}",
            claude_plan.command
        );

        let bun_root = temp.path().join(".bun");
        let bun_bin = bun_root.join("bin");
        let bun_pkg = bun_root.join("install/global/node_modules/openclaw");
        std::fs::create_dir_all(&bun_bin).unwrap();
        std::fs::create_dir_all(&bun_pkg).unwrap();
        std::fs::write(
            bun_root.join("install/global/package.json"),
            r#"{"dependencies":{"openclaw":"1.0.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            bun_pkg.join("package.json"),
            r#"{"name":"openclaw","version":"1.0.0","bin":{"openclaw":"openclaw.mjs"}}"#,
        )
        .unwrap();
        let openclaw_entry = bun_pkg.join("openclaw.mjs");
        std::fs::write(&openclaw_entry, "console.log('openclaw')").unwrap();
        let bun_mgr_name = if cfg!(windows) { "bun.exe" } else { "bun" };
        std::fs::write(bun_bin.join(bun_mgr_name), "fixture bun").unwrap();
        let openclaw_launcher = bun_bin.join(if cfg!(windows) {
            "openclaw.exe"
        } else {
            "openclaw"
        });
        std::fs::write(&openclaw_launcher, "launcher").unwrap();
        let openclaw_inst = ToolInstallation {
            real: openclaw_entry.canonicalize().unwrap(),
            source: "bun".into(),
            ..installation(&openclaw_launcher)
        };
        let openclaw_plan = plan_for_install("openclaw", &openclaw_inst).unwrap();
        assert!(openclaw_plan
            .command
            .contains("uninstall --service --yes --non-interactive"));
        assert!(
            openclaw_plan.command.contains("remove -g openclaw")
                || openclaw_plan.command.contains("remove -g 'openclaw'"),
            "{}",
            openclaw_plan.command
        );

        let pnpm11_home = temp.path().join("pnpm11");
        let pnpm11_bin = pnpm11_home.join("bin");
        let pnpm11_hash = pnpm11_home.join("global/v12/hash999");
        let pnpm11_pkg = pnpm11_hash.join("node_modules/@anthropic-ai/claude-code");
        std::fs::create_dir_all(&pnpm11_bin).unwrap();
        std::fs::create_dir_all(&pnpm11_pkg).unwrap();
        std::fs::write(
            pnpm11_hash.join("package.json"),
            r#"{"dependencies":{"@anthropic-ai/claude-code":"2.1.341"}}"#,
        )
        .unwrap();
        std::fs::write(
            pnpm11_pkg.join("package.json"),
            r#"{"name":"@anthropic-ai/claude-code","version":"2.1.341"}"#,
        )
        .unwrap();
        let pnpm11_real = pnpm11_pkg.join("cli.js");
        std::fs::write(&pnpm11_real, "console.log('claude')").unwrap();
        std::fs::write(pnpm11_home.join(pnpm_mgr_name), "fixture pnpm").unwrap();
        let pnpm11_launcher = pnpm11_bin.join(if cfg!(windows) {
            "claude.cmd"
        } else {
            "claude"
        });
        std::fs::write(&pnpm11_launcher, "launcher").unwrap();
        let pnpm11_inst = ToolInstallation {
            real: pnpm11_real.canonicalize().unwrap(),
            source: "pnpm".into(),
            ..installation(&pnpm11_launcher)
        };
        let pnpm11_plan = plan_for_install("claude", &pnpm11_inst).unwrap();
        assert!(!pnpm11_plan.native);
        assert!(
            pnpm11_plan
                .command
                .contains(&format!("PNPM_HOME={}", pnpm11_home.display()))
                || pnpm11_plan
                    .command
                    .contains(&format!("PNPM_HOME='{}'", pnpm11_home.display())),
            "{}",
            pnpm11_plan.command
        );
        assert!(
            pnpm11_plan
                .command
                .contains("remove -g @anthropic-ai/claude-code")
                || pnpm11_plan
                    .command
                    .contains("remove -g '@anthropic-ai/claude-code'"),
            "{}",
            pnpm11_plan.command
        );
    }

    #[test]
    fn custom_prefix_and_scoop_node_npm_uninstall_pin_exact_prefix() {
        let temp = tempfile::tempdir().unwrap();

        let custom_prefix = temp.path().join("tools/copilot");
        let custom_bin = if cfg!(windows) {
            custom_prefix.clone()
        } else {
            custom_prefix.join("bin")
        };
        let custom_pkg = if cfg!(windows) {
            custom_prefix.join("node_modules/@github/copilot")
        } else {
            custom_prefix.join("lib/node_modules/@github/copilot")
        };
        std::fs::create_dir_all(&custom_bin).unwrap();
        std::fs::create_dir_all(&custom_pkg).unwrap();
        std::fs::write(
            custom_pkg.join("package.json"),
            r#"{"name":"@github/copilot","version":"1.0.123"}"#,
        )
        .unwrap();
        let entry_js = custom_pkg.join("index.js");
        std::fs::write(&entry_js, "console.log('copilot')").unwrap();
        let launcher = custom_bin.join(if cfg!(windows) {
            "copilot.cmd"
        } else {
            "copilot"
        });
        std::fs::write(
            &launcher,
            "@\"%~dp0\\node_modules\\@github\\copilot\\index.js\" %*\r\n",
        )
        .unwrap();
        std::fs::write(
            custom_bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
            "fixture npm",
        )
        .unwrap();
        let inst = ToolInstallation {
            real: if cfg!(windows) {
                launcher.canonicalize().unwrap()
            } else {
                entry_js.canonicalize().unwrap()
            },
            source: "npm".into(),
            ..installation(&launcher)
        };
        let plan = plan_for_install("copilot", &inst).unwrap();
        assert!(!plan.native);
        assert!(plan.command.contains("--prefix"), "{}", plan.command);
        assert!(
            plan.command.contains(&custom_prefix.display().to_string()),
            "{}",
            plan.command
        );
        assert!(plan.command.contains("@github/copilot"), "{}", plan.command);

        // Scoop-managed Node npm install must also uninstall via --prefix.
        let scoop_prefix = temp.path().join("scoop/apps/nodejs24/current");
        let scoop_bin = scoop_prefix.join("bin");
        let scoop_pkg = if cfg!(windows) {
            scoop_bin.join("node_modules/@deepseek-ai/dsh")
        } else {
            scoop_prefix.join("lib/node_modules/@deepseek-ai/dsh")
        };
        std::fs::create_dir_all(&scoop_bin).unwrap();
        std::fs::create_dir_all(&scoop_pkg).unwrap();
        std::fs::write(
            scoop_pkg.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","version":"0.3.0"}"#,
        )
        .unwrap();
        let scoop_entry = scoop_pkg.join("cli.js");
        std::fs::write(&scoop_entry, "console.log('dsh')").unwrap();
        let scoop_launcher = scoop_bin.join(if cfg!(windows) { "dsh.cmd" } else { "dsh" });
        std::fs::write(
            &scoop_launcher,
            "@\"%~dp0\\node_modules\\@deepseek-ai\\dsh\\cli.js\" %*\r\n",
        )
        .unwrap();
        std::fs::write(
            scoop_bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
            "fixture npm",
        )
        .unwrap();
        let scoop_inst = ToolInstallation {
            real: if cfg!(windows) {
                scoop_launcher.canonicalize().unwrap()
            } else {
                scoop_entry.canonicalize().unwrap()
            },
            source: "npm".into(),
            ..installation(&scoop_launcher)
        };
        let scoop_plan = plan_for_install("dsh", &scoop_inst).unwrap();
        assert!(
            scoop_plan.command.contains("--prefix"),
            "{}",
            scoop_plan.command
        );
        assert!(
            scoop_plan.command.contains("@deepseek-ai/dsh"),
            "{}",
            scoop_plan.command
        );
    }

    #[test]
    #[serial_test::serial]
    fn step_native_uninstall_default_and_custom_dir_removes_only_binary() {
        struct SavedEnv(Option<std::ffi::OsString>);
        impl Drop for SavedEnv {
            fn drop(&mut self) {
                if let Some(v) = &self.0 {
                    std::env::set_var("STEP_INSTALL_DIR", v);
                } else {
                    std::env::remove_var("STEP_INSTALL_DIR");
                }
            }
        }
        let _saved = SavedEnv(std::env::var_os("STEP_INSTALL_DIR"));
        std::env::remove_var("STEP_INSTALL_DIR");

        let (name, magic): (&str, &[u8]) = if cfg!(target_os = "windows") {
            ("step.exe", b"MZ\x90\x00")
        } else {
            ("step", b"\x7fELF")
        };
        let reject = |i: &ToolInstallation| {
            assert!(!known_native_install("step", i) && plan_for_install("step", i).is_err());
        };
        let uninstall_only = |bin: &Path, i: &ToolInstallation| {
            assert!(known_native_install("step", i));
            let (plan, rem) = plan_and_removals("step", i).unwrap();
            let p = PathBuf::from(&i.path);
            let exp = if p == i.real {
                vec![p]
            } else {
                vec![p, i.real.clone()]
            };
            assert!(plan.native && rem == exp);
            remove_native_files(i, &rem).unwrap();
            assert!(!bin.exists());
        };
        let with_ver = |p: &Path, v: &str| ToolInstallation {
            runnable: true,
            version: Some(v.into()),
            ..installation(p)
        };

        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join(".stepcode/bin");
        let agent = tmp.path().join(".stepcode/agent");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(agent.join("sessions")).unwrap();

        // 1. Default `~/.stepcode/bin/step[.exe]` removes only binary and preserves user data.
        let binary = bin.join(name);
        std::fs::write(&binary, magic).unwrap();
        let kept = [
            "models.json",
            "auth.json",
            "settings.json",
            "sessions/s1.jsonl",
        ];
        let kept = kept.map(|f| agent.join(f));
        kept.iter().for_each(|p| std::fs::write(p, "{}\n").unwrap());
        reject(&installation(&binary));
        reject(&with_ver(&binary, "unrelated tool"));
        uninstall_only(&binary, &with_ver(&binary, "0.4.2"));
        assert!(kept.iter().all(|p| p.exists()));

        // Foreign `step` outside `~/.stepcode/bin` and shell wrapper inside are rejected.
        let foreign = tmp.path().join("usr/local/bin").join(name);
        std::fs::create_dir_all(foreign.parent().unwrap()).unwrap();
        std::fs::write(&foreign, magic).unwrap();
        reject(&installation(&foreign));
        std::fs::write(&binary, "#!/bin/sh\necho wrapper\n").unwrap();
        reject(&installation(&binary));

        // 2. Custom `STEP_INSTALL_DIR`: requires positive verification and removes only the binary.
        let cdir = tmp.path().join("custom-step-bin");
        std::fs::create_dir_all(&cdir).unwrap();
        let (cbin, sibling) = (cdir.join(name), cdir.join("other-tool"));
        std::fs::write(&cbin, magic).unwrap();
        std::fs::write(&sibling, b"keep-me").unwrap();

        let dir_os = Some(cdir.as_os_str());
        let verified = with_ver(&cbin, "0.4.2");
        assert!(!known_step_native_install(&installation(&cbin), dir_os));
        assert!(!known_step_native_install(
            &with_ver(&cbin, "Smallstep CLI/0.27.4"),
            dir_os
        ));
        assert!(known_step_native_install(&verified, dir_os));
        assert!(!known_step_native_install(&verified, None));

        std::env::set_var("STEP_INSTALL_DIR", &cdir);
        uninstall_only(&cbin, &verified);
        assert!(sibling.exists() && kept[0].exists());

        std::fs::write(&cbin, "#!/bin/sh\necho 0.4.2\n").unwrap();
        reject(&with_ver(&cbin, "0.4.2"));
    }
}
