use super::*;

/// 获取单个工具的版本信息（内部实现）
/// 本机工具的版本（只探测本地，不联网）。
fn probe_local_version(
    tool: &str,
    wsl_distro: Option<&str>,
    wsl_shell: Option<&str>,
    wsl_shell_flag: Option<&str>,
) -> ShellProbe {
    probe_local_version_with_location(tool, wsl_distro, wsl_shell, wsl_shell_flag).0
}

fn probe_local_version_with_location(
    tool: &str,
    wsl_distro: Option<&str>,
    wsl_shell: Option<&str>,
    wsl_shell_flag: Option<&str>,
) -> (ShellProbe, Option<ResolvedPathDefault>) {
    if let Some(distro) = wsl_distro {
        (
            try_get_version_wsl(tool, distro, wsl_shell, wsl_shell_flag),
            None,
        )
    } else if tool == "step" {
        // The bare PATH command may be a different program named step.
        scan_cli_version_with_location(tool)
    } else {
        #[cfg(target_os = "windows")]
        {
            // Probe the PATH-default entry (what `tool` resolves to in a
            // terminal) first. If lookup fails, try the directory scan and
            // preserve the lookup error if no candidate is found. Two goals:
            // 1. Keep the displayed "current version" aligned with the version
            //    the user actually runs — a stale shim in a hardcoded fallback
            //    dir (e.g. an old `%APPDATA%\npm`) must not override a newer
            //    PATH install (#4701: "updated but still shows the old version").
            // 2. Mirror the non-Windows structure (`try_get_version` →
            //    `scan_cli_version`).
            // `probe_path_default_version_with_location` resolves via pure Rust
            //    `PATHEXT` scanning and executes only the real executable
            //    (App Execution Aliases filtered out), so it never `cmd /C tool`
            //    into a protocol handler.
            match probe_path_default_version_with_location(tool) {
                (ShellProbe::NotFound(_), _) => scan_cli_version_with_location(tool),
                (ShellProbe::Failed(error), _) => match scan_cli_version_with_location(tool) {
                    (ShellProbe::NotFound(_), _) => (ShellProbe::Failed(error), None),
                    found => found,
                },
                found => found,
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            // PATH 第一个命令优先；只有它确实没装(NotFound)才去常见目录兜底扫描。
            match try_get_version(tool) {
                (ShellProbe::NotFound(_), _) => scan_cli_version_with_location(tool),
                found => found,
            }
        }
    }
}

/// 本机实际安装的工具版本（和「关于」页探测的是同一个）；拿不到为 `None`。
pub(crate) fn local_tool_version(tool: &str) -> Option<String> {
    let (_, wsl_distro) = tool_env_type_and_wsl_distro(tool);
    match probe_local_version(tool, wsl_distro.as_deref(), None, None) {
        ShellProbe::Found(version) => Some(version),
        _ => None,
    }
}

pub(super) fn npm_package_for_version(tool: &str, version: Option<&str>) -> Option<&'static str> {
    if tool == "opencode"
        && version
            .and_then(parse_semver)
            .is_some_and(|(core, _)| core[0] >= 2)
    {
        Some(OPENCODE_V2_NPM_PACKAGE)
    } else {
        tool_spec(tool).npm_package
    }
}

fn opencode_install_path(
    environment: &str,
    wsl_distro: Option<&str>,
    wsl_shell: Option<&str>,
    wsl_shell_flag: Option<&str>,
) -> Option<(PathBuf, PathBuf)> {
    #[cfg(target_os = "windows")]
    if let Some(distro) = wsl_distro {
        let pref = WslShellPreferenceInput {
            wsl_shell: wsl_shell.map(str::to_string),
            wsl_shell_flag: wsl_shell_flag.map(str::to_string),
        };
        return tool_uninstall::wsl_installed_paths("opencode", distro, &pref);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (wsl_distro, wsl_shell, wsl_shell_flag);
        if environment == "linux" {
            return resolve_path_default_entry(
                "opencode",
                CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
            )
            .ok()
            .flatten()
            .map(|entry| (entry.launcher, entry.real));
        }
    }
    #[cfg(target_os = "windows")]
    let _ = environment;
    None
}

fn opencode_manual_update_for_version(
    environment: &str,
    version: Option<&str>,
    installation: impl FnOnce() -> Option<(PathBuf, PathBuf)>,
) -> bool {
    // WSL execution requires a verified npm launcher for both major versions.
    // On native platforms only V2 uses this additional ownership check.
    if environment == "wsl" && version.is_some_and(version_is_prerelease) {
        return true;
    }
    version.is_some()
        && (environment == "wsl"
            || npm_package_for_version("opencode", version) == Some(OPENCODE_V2_NPM_PACKAGE))
        && opencode_update_is_manual(
            environment,
            installation()
                .as_ref()
                .map(|(entry, real)| (entry.as_path(), real.as_path())),
        )
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn should_fallback_to_macos_codex_desktop(
    tool: &str,
    local_version: Option<&str>,
    installed_but_broken: bool,
) -> bool {
    tool == "codex" && local_version.is_none() && !installed_but_broken
}

pub(super) async fn get_single_tool_version_impl(
    tool: &str,
    wsl_shell: Option<&str>,
    wsl_shell_flag: Option<&str>,
) -> ToolVersion {
    debug_assert!(
        known_tool(tool).is_some(),
        "unexpected tool name in get_single_tool_version_impl: {tool}"
    );

    // 使用全局 HTTP 客户端（已包含代理配置）
    let client = crate::proxy::http_client::get();

    // 1. 本地版本探测放进 blocking 线程池，并受本地 / WSL 并发上限约束；
    //    拿到结果后立即释放 permit，再并发拉取远端最新版本，避免本地限流拖慢网络请求。
    let (env_type, wsl_distro) = tool_env_type_and_wsl_distro(tool);
    let (probe, located_entry) = {
        let _permit = if wsl_distro.is_some() {
            wsl_probe_semaphore().acquire().await.ok()
        } else {
            local_probe_semaphore().acquire().await.ok()
        };
        let tool_owned = tool.to_string();
        let wsl_distro_owned = wsl_distro.clone();
        let wsl_shell = wsl_shell.map(str::to_string);
        let wsl_shell_flag = wsl_shell_flag.map(str::to_string);
        let local_probe = tokio::task::spawn_blocking(move || {
            let (probe, entry) = probe_local_version_with_location(
                &tool_owned,
                wsl_distro_owned.as_deref(),
                wsl_shell.as_deref(),
                wsl_shell_flag.as_deref(),
            );
            let location = if wsl_distro_owned.is_none() {
                entry.map(|paths| {
                    let deadline = CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT));
                    #[cfg(not(target_os = "windows"))]
                    {
                        resolve_mise_shim_install(
                            &tool_owned,
                            paths.launcher,
                            paths.real,
                            &mut None,
                            deadline,
                        )
                    }
                    #[cfg(target_os = "windows")]
                    {
                        let _ = deadline;
                        let search_paths = build_tool_search_paths(&tool_owned);
                        // 命令行默认入口是转发壳时直接用它运行的那处，和安装列表一致（#8259）。
                        let (launcher, real) =
                            windows_forwarder_target(&tool_owned, &paths.launcher, &search_paths)
                                .unwrap_or((paths.launcher, paths.real));
                        // NVM for Windows 2.x 的代理查不到 npm 包信息，按它转发到的那处查（#10710）。
                        if nvm_windows_proxy_root(&launcher, &real).is_some() {
                            let env = host_env_snapshot();
                            if let Some(target) = nvm_windows_proxy_target(
                                &tool_owned,
                                &launcher,
                                &real,
                                env.nvm_active_version_dir.as_deref(),
                                &search_paths,
                            ) {
                                if let Ok(target_real) = std::fs::canonicalize(&target) {
                                    return (target, target_real);
                                }
                            }
                        }
                        (launcher, real)
                    }
                })
            } else {
                None
            };
            (probe, location)
        });
        match local_probe.await {
            Ok(result) => result,
            Err(e) => (
                ShellProbe::NotFound(format!("version probe task failed: {e}")),
                None,
            ),
        }
    };

    let (local_version, local_error, installed_but_broken) = match probe {
        ShellProbe::Found(v) => (Some(v), None, false),
        ShellProbe::FoundButFailed(e) => (None, Some(e), true),
        // 纯粹没装不带 error：版本列已显示「未安装」，再显示一行英文原因是重复的。
        // WSL 的 shell 参数非法、执行失败等其它原因仍照常上报。
        ShellProbe::NotFound(e) if e.ends_with(NOT_INSTALLED) => (None, None, false),
        ShellProbe::NotFound(e) => (None, Some(e), false),
        ShellProbe::Failed(e) => (None, Some(e), false),
    };

    // Match the version check to the installed copy, reusing the location already
    // resolved during the local probe (no duplicate PATH lookup / spawn_blocking).
    let location = if (local_version.is_some() || installed_but_broken) && wsl_distro.is_none() {
        located_entry
    } else {
        None
    };
    let desktop_managed = location.as_ref().is_some_and(|(launcher, real)| {
        desktop_managed_codex_cli(tool, real)
            || desktop_managed_agy_cli(tool, launcher, real)
            || desktop_managed_opencode_cli(tool, launcher, real)
    });
    #[cfg(target_os = "macos")]
    let desktop_installation = if tool == "codex" {
        tokio::task::spawn_blocking(crate::codex_config::codex_macos_official_installation)
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    #[cfg(not(target_os = "macos"))]
    let desktop_installation = None;

    #[cfg(target_os = "macos")]
    if should_fallback_to_macos_codex_desktop(tool, local_version.as_deref(), installed_but_broken)
    {
        if let Some(desktop) = desktop_installation {
            return ToolVersion {
                name: tool.to_string(),
                version: None,
                latest_version: None,
                error: None,
                installed_but_broken: false,
                desktop_installation: Some(desktop),
                desktop_managed: true,
                env_type,
                wsl_distro,
                update_blocked_by_node: None,
                manual_update_only: false,
            };
        }
    }
    let local = local_version.as_deref();
    // `npm_prerelease_manual` is held apart: a newer prerelease found below can lift it.
    let (manual_update_only, npm_prerelease_manual, update_check_supported) = if wsl_distro
        .is_some()
    {
        let manual = tool == "opencode"
            && opencode_manual_update_for_version(&env_type, local, || {
                opencode_install_path(&env_type, wsl_distro.as_deref(), wsl_shell, wsl_shell_flag)
            });
        (manual, false, true)
    } else if let Some((launcher, real)) = location.clone() {
        let tool_owned = tool.to_owned();
        let env_owned = env_type.clone();
        let local_owned = local_version.clone();
        tokio::task::spawn_blocking(move || {
            let local_ref = local_owned.as_deref();
            let source = infer_install_source_for_install(&tool_owned, &launcher, &real);
            let unmanaged_external = is_unmanaged_external_source(source)
                || is_standalone_mise_install(&tool_owned, &launcher, &real, source);
            let documented_unmanaged = unmanaged_external
                && source != "desktop"
                && tool_documents_install_channel(&tool_owned, source, &env_owned);
            let manual = documented_unmanaged
                || (!unmanaged_external
                    && tool_owned == "opencode"
                    && opencode_manual_update_for_version(&env_owned, local_ref, || {
                        Some((launcher.clone(), real.clone()))
                    })
                    && (tool_documents_install_channel("opencode", source, &env_owned)
                        || (env_owned == "linux" && source == "system")));
            let npm_prerelease_manual = !unmanaged_external
                && npm_prerelease_requires_manual_update(&tool_owned, &launcher, &real, local_ref);
            let supported =
                installation_supports_update_check(&tool_owned, &launcher, &real, local_ref);
            (manual, npm_prerelease_manual, supported)
        })
        .await
        .unwrap_or((false, false, false))
    } else {
        (false, false, false)
    };
    let latest_version = if desktop_managed || local.is_none() || !update_check_supported {
        None
    } else if let Some((launcher, real)) = &location {
        latest_version_for_installation(&client, tool, launcher, real, local).await
    } else if wsl_distro.is_some() {
        wsl_latest_version(&client, tool, local).await
    } else {
        None
    };

    // The update plan pins a newer prerelease exactly, so it stays on the channel.
    let manual_update_only = manual_update_only
        || (npm_prerelease_manual && !pinned_prerelease_update(local, latest_version.as_deref()));

    let npm_package = location
        .as_ref()
        .and_then(|(launcher, real)| {
            let manifest = global_node_package_manifest(tool, launcher, real)?;
            let name = manifest.get("name")?.as_str()?;
            npm_package_candidates(tool).find(|candidate| *candidate == name)
        })
        .or_else(|| {
            wsl_distro
                .is_some()
                .then(|| npm_package_for_version(tool, local))
                .flatten()
        });
    let update_blocked_by_node = match (local, latest_version.as_deref(), npm_package) {
        (Some(local), Some(latest), Some(package))
            if !manual_update_only
                && compare_semver(local, latest) == Some(std::cmp::Ordering::Less) =>
        {
            tool_node_requirement::update_node_gap(&client, tool, package, latest).await
        }
        _ => None,
    };

    ToolVersion {
        name: tool.to_string(),
        version: local_version,
        latest_version,
        error: local_error,
        installed_but_broken,
        desktop_installation,
        desktop_managed,
        env_type,
        wsl_distro,
        update_blocked_by_node,
        manual_update_only,
    }
}

pub(super) fn volta_package_for_version(tool: &str, local: Option<&str>) -> Option<&'static str> {
    if !tool_spec(tool).npm_installable
        || (tool == "opencode" && local.and_then(parse_semver).is_none())
    {
        return None;
    }
    npm_package_for_version(tool, local)
}

async fn wsl_latest_version(
    client: &reqwest::Client,
    tool: &str,
    local: Option<&str>,
) -> Option<String> {
    match (tool, npm_package_for_version(tool, local)) {
        ("hermes", _) => fetch_hermes_latest_version(client, local).await,
        ("agy", _) => fetch_agy_latest_version(client).await,
        ("step", _) => fetch_step_latest_version(client).await,
        ("grok", _) if is_grok_unified_version(local) => {
            fetch_grok_unified_latest_version(client, false).await
        }
        ("opencode", Some(package)) => {
            if package == OPENCODE_V2_NPM_PACKAGE {
                fetch_opencode_v2_npm_with_fallback(client, local).await
            } else {
                prefer_primary_with_late_fallback(
                    fetch_npm_latest_for_tool(client, package, tool, local),
                    || async move {
                        drop_latest_behind_local(
                            fetch_github_latest_version(client, "anomalyco/opencode").await,
                            local,
                        )
                    },
                    LATEST_PROBE_HEDGE_DELAY,
                    LATEST_PROBE_TIMEOUT,
                )
                .await
            }
        }
        (_, Some(package)) => fetch_npm_latest_for_tool(client, package, tool, local).await,
        (_, None) => None,
    }
}

pub(super) fn installation_supports_update_check(
    tool: &str,
    launcher: &Path,
    real: &Path,
    local: Option<&str>,
) -> bool {
    if desktop_managed_codex_cli(tool, real)
        || desktop_managed_agy_cli(tool, launcher, real)
        || desktop_managed_opencode_cli(tool, launcher, real)
        || is_local_node_modules_bin(tool, launcher, real)
    {
        return false;
    }
    let platform = current_install_platform();
    let source = infer_install_source_for_install(tool, launcher, real);
    if source == "desktop" {
        return false;
    }
    if is_unmanaged_external_source(source)
        || is_standalone_mise_install(tool, launcher, real, source)
    {
        return tool_documents_install_channel(tool, source, platform);
    }
    if tool == "opencode"
        && npm_package_for_version("opencode", local) == Some(OPENCODE_V2_NPM_PACKAGE)
        && opencode_update_is_manual(platform, Some((launcher, real)))
    {
        return tool_documents_install_channel(tool, source, platform)
            || (platform == "linux" && source == "system");
    }
    if npm_prerelease_requires_manual_update(tool, launcher, real, local) {
        return true;
    }
    let install = ToolInstallation {
        path: launcher.to_string_lossy().into_owned(),
        version: local.map(str::to_owned),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: source.to_owned(),
        is_path_default: true,
        real: real.to_path_buf(),
    };
    !matches!(
        resolve_update_command(tool, &[install]),
        UpdateCommand::Unmanaged
    )
}

pub(super) async fn latest_version_for_installation(
    client: &reqwest::Client,
    tool: &str,
    launcher: &Path,
    real: &Path,
    local: Option<&str>,
) -> Option<String> {
    if desktop_managed_codex_cli(tool, real)
        || desktop_managed_agy_cli(tool, launcher, real)
        || desktop_managed_opencode_cli(tool, launcher, real)
    {
        return None;
    }
    if verified_volta_manager(launcher).is_some() {
        let tags = fetch_npm_dist_tags(client, volta_package_for_version(tool, local)?).await?;
        // The confirmed updater explicitly installs @latest. Do not advertise
        // a tool-specific next/beta tag that this plan would not install.
        return pick_latest_version(&tags, &[], None)
            .filter(|version| !version_is_prerelease(version));
    }
    #[cfg(not(target_os = "windows"))]
    if is_brew_managed_path(real.to_str()?) {
        let install = homebrew_installation(real)?;
        let _permit = local_probe_semaphore().acquire().await.ok();
        return tokio::task::spawn_blocking(move || fetch_homebrew_release(install))
            .await
            .ok()
            .flatten();
    }
    if tool == "codex" && is_standalone_codex(launcher, real) {
        return fetch_codex_installer_release(client, local).await;
    }
    if is_standard_curl_install(tool, real) {
        return match tool {
            "claude" => fetch_claude_native_latest_version(client, local).await,
            "opencode" if npm_package_for_version(tool, local) == Some(OPENCODE_V2_NPM_PACKAGE) => {
                fetch_opencode_v2_curl_latest_version(client, local).await
            }
            "opencode" => {
                hedge_with_fallback(
                    fetch_github_latest_version(client, "anomalyco/opencode"),
                    || async move {
                        let npm =
                            fetch_npm_latest_for_tool(client, "opencode-ai", "opencode", local)
                                .await;
                        drop_latest_behind_local(npm, local)
                    },
                    LATEST_PROBE_HEDGE_DELAY,
                    LATEST_PROBE_TIMEOUT,
                )
                .await
            }
            _ => None,
        };
    }
    if let Some(manifest) = global_node_package_manifest(tool, launcher, real) {
        let name = manifest.get("name")?.as_str()?;
        let package = npm_package_candidates(tool).find(|candidate| *candidate == name)?;
        if package == OPENCODE_V2_NPM_PACKAGE {
            return fetch_opencode_v2_npm_with_fallback(client, local).await;
        }
        return fetch_npm_latest_for_tool(client, package, tool, local).await;
    }

    if tool == "omp" && is_omp_standalone_install(launcher, real) {
        return fetch_omp_binary_release(launcher, local).await;
    }
    if is_native_executable(real) {
        match tool {
            "codebuddy" => return fetch_codebuddy_installer_release(client, local).await,
            "copilot" => return fetch_copilot_github_latest_version(client, local).await,
            _ => {}
        }
    }
    if tool == "grok"
        && launcher
            .to_str()
            .zip(real.to_str())
            .is_some_and(|(l, r)| is_grok_native_install(l, r))
        && is_grok_unified_install(launcher, real, local)
    {
        return fetch_grok_unified_latest_version(client, cfg!(target_os = "windows")).await;
    }
    if is_native_npm_installer(tool, launcher, real) {
        return fetch_npm_latest_for_tool(
            client,
            npm_package_for_version(tool, local)?,
            tool,
            local,
        )
        .await;
    }

    fallback_latest_version(client, tool, local).await
}

fn is_native_npm_installer(tool: &str, launcher: &Path, real: &Path) -> bool {
    match tool {
        #[cfg(not(target_os = "windows"))]
        "pi" => additional_script_install(tool, launcher, real),
        "qoder" | "qodercn" => tool_uninstall::qoder_native_bin_dir(tool, real).is_some(),
        "grok" => launcher
            .to_str()
            .zip(real.to_str())
            .is_some_and(|(l, r)| is_grok_native_install(l, r)),
        "mcode" => launcher.to_str().zip(real.to_str()).is_some_and(|(l, r)| {
            mcode_receipt_install_root(l, McodeLayout::NATIVE).is_some()
                || mcode_script_install_root(l, r, McodeLayout::NATIVE).is_some()
        }),
        "kimi" => kimi_install_dir(dirs::home_dir().as_deref())
            .is_some_and(|root| is_kimi_script_install(launcher, real, &root)),
        _ => false,
    }
}

fn fallback_npm_package(tool: &str, local: Option<&str>) -> Option<&'static str> {
    if matches!(tool, "hermes" | "agy") {
        return None;
    }
    npm_package_for_version(tool, local)
}

async fn fallback_latest_version(
    client: &reqwest::Client,
    tool: &str,
    local: Option<&str>,
) -> Option<String> {
    match tool {
        "hermes" => fetch_hermes_latest_version(client, local).await,
        "agy" => fetch_agy_latest_version(client).await,
        "step" => fetch_step_latest_version(client).await,
        "grok" if is_grok_unified_version(local) => {
            fetch_grok_unified_latest_version(client, cfg!(target_os = "windows")).await
        }
        _ => {
            let package = fallback_npm_package(tool, local)?;
            if tool == "opencode" && package == OPENCODE_V2_NPM_PACKAGE {
                return fetch_opencode_v2_npm_with_fallback(client, local).await;
            }
            fetch_npm_latest_for_tool(client, package, tool, local).await
        }
    }
}

fn is_grok_unified_version(local: Option<&str>) -> bool {
    local
        .and_then(parse_semver)
        .is_some_and(|([major, ..], _)| major >= 2)
}

fn is_grok_unified_install(launcher: &Path, real: &Path, local: Option<&str>) -> bool {
    let real_norm = real
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let launcher_norm = launcher
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if [real_norm.as_str(), launcher_norm.as_str()]
        .into_iter()
        .any(|path| path.contains("/.grok/downloads/agent-host-"))
        || real
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                let lower = name.to_ascii_lowercase();
                lower == "agent-host"
                    || lower == "agent-host.exe"
                    || lower.starts_with("agent-host-")
            })
    {
        return true;
    }
    if real_norm.contains("/.grok/downloads/grok-")
        || (real_norm.contains("/.grok/bin/")
            && real
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().starts_with("grok-")))
    {
        return is_grok_unified_version(local);
    }

    if let Some(([major, ..], _)) = local.and_then(parse_semver) {
        return major >= 2;
    }

    [real, launcher].into_iter().any(|path| {
        let Some(parent) = path.parent() else {
            return false;
        };
        let is_grok_bin = parent
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
            && parent
                .parent()
                .and_then(|root| root.file_name())
                .is_some_and(|name| name.eq_ignore_ascii_case(".grok"));
        if !is_grok_bin {
            return false;
        }
        for host_name in ["agent-host.exe", "agent-host"] {
            let host_path = parent.join(host_name);
            if host_path.is_file() {
                return tool_uninstall::files_have_identical_bytes(path, &host_path);
            }
        }
        std::fs::read_to_string(parent.join("agent-host.version"))
            .ok()
            .is_some_and(|text| is_grok_unified_version(Some(text.trim())))
    })
}

async fn fetch_grok_unified_pointer(client: &reqwest::Client, url: &str) -> Option<String> {
    let response = client
        .get(url)
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let text = response.text().await.ok()?;
    release_display_version(text.trim())
}

async fn fetch_grok_unified_latest_version(
    client: &reqwest::Client,
    windows: bool,
) -> Option<String> {
    let pointer = if windows { "latest-windows" } else { "latest" };
    let primary_url = format!("https://x.ai/cli/unified/{pointer}");
    let fallback_url =
        format!("https://storage.googleapis.com/grok-build-public-artifacts/cli/unified/{pointer}");
    hedge_with_fallback(
        fetch_grok_unified_pointer(client, &primary_url),
        || async move { fetch_grok_unified_pointer(client, &fallback_url).await },
        LATEST_PROBE_HEDGE_DELAY,
        LATEST_PROBE_TIMEOUT,
    )
    .await
}

fn omp_checked_latest_version(stdout: &str, stderr: &str, current: Option<&str>) -> Option<String> {
    for line in stdout.lines().chain(stderr.lines()) {
        if let Some((_, version)) = line.split_once("New version available:") {
            return release_display_version(&extract_version(version));
        }
    }
    (stdout.contains("Already up to date") || stderr.contains("Already up to date"))
        .then(|| current.and_then(release_display_version))
        .flatten()
}

/// Let the selected native CLI resolve its own effective channel, overlays and ABI.
/// --check performs no installation; timeout/failure/unrecognized output stays unknown.
async fn fetch_omp_binary_release(launcher: &Path, current: Option<&str>) -> Option<String> {
    let _permit = local_probe_semaphore().acquire().await.ok();
    let launcher = launcher.to_owned();
    let current = current.map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        use std::process::Stdio;
        #[cfg(not(target_os = "windows"))]
        let mut command = {
            let mut command = std::process::Command::new(&launcher);
            command.args(["update", "--check"]);
            let env = host_env_snapshot();
            command.env("PATH", &env.merged_path);
            if let Some(login_env) = env.login_shell.as_ref() {
                apply_login_shell_vars(&mut command, &login_env.vars);
            }
            isolate_child_process_group(&mut command);
            command
        };
        #[cfg(target_os = "windows")]
        let mut command = build_windows_tool_command(
            &launcher,
            &["update", "--check"],
            &host_env_snapshot().effective_path,
        );
        let directory = omp_update_directory(&launcher)?;
        let path = command
            .get_envs()
            .find_map(|(key, value)| {
                (key == "PATH")
                    .then(|| value.map(std::ffi::OsStr::to_os_string))
                    .flatten()
            })
            .unwrap_or_else(|| std::env::var_os("PATH").unwrap_or_default());
        let path = omp_update_path(&directory, &path)?;
        command.env("PATH", path);
        command
            .current_dir(crate::config::get_home_dir())
            .env("NO_COLOR", "1")
            .env("FORCE_COLOR", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = wait_child_output(
            command.spawn().ok()?,
            CommandDeadline::from_timeout(Some(LATEST_PROBE_TIMEOUT)),
        )
        .ok()?;
        if !output.status.success() {
            return None;
        }
        omp_checked_latest_version(
            &decode_command_output(&output.stdout),
            &decode_command_output(&output.stderr),
            current.as_deref(),
        )
    })
    .await
    .ok()
    .flatten()
}

#[cfg(not(target_os = "windows"))]
fn fetch_homebrew_release(install: HomebrewInstallation) -> Option<String> {
    let mut command = std::process::Command::new(&install.brew);
    command
        .args([
            "info",
            "--json=v2",
            &format!("--{}", install.kind),
            &install.token,
        ])
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .env("HOMEBREW_NO_ANALYTICS", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    isolate_child_process_group(&mut command);
    let output = wait_child_output(
        command.spawn().ok()?,
        CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(10))),
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let info: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    homebrew_release_version(&info, install.kind, &install.token)
}

#[cfg(not(target_os = "windows"))]
fn homebrew_release_version(info: &serde_json::Value, kind: &str, token: &str) -> Option<String> {
    let matching = |key: &str, name: &str| {
        let mut entries = info
            .get(key)?
            .as_array()?
            .iter()
            .filter(|entry| entry.get(name).and_then(|value| value.as_str()) == Some(token));
        let entry = entries.next()?;
        entries.next().is_none().then_some(entry)
    };
    let version = if kind == "cask" {
        let entry = matching("casks", "token")?;
        let installed = entry.get("installed")?.as_str()?;
        if installed.is_empty() {
            return None;
        }
        entry.get("version")?.as_str()?.split(',').next()?
    } else {
        let entry = matching("formulae", "name")?;
        if entry.get("installed")?.as_array()?.is_empty() {
            return None;
        }
        entry.get("versions")?.get("stable")?.as_str()?
    };
    // OpenClaw's own version is a calendar version, which the year filter rejects.
    if token == "openclaw-cli" {
        return parse_semver(version).map(|_| version.to_string());
    }
    release_display_version(version)
}

/// This is the release channel used by the official CodeBuddy native installer.
async fn fetch_codebuddy_cos_release(client: &reqwest::Client) -> Option<String> {
    let response = client
        .get("https://acc-1258344699.cos.accelerate.myqcloud.com/@tencent-ai/codebuddy-code/releases/latest")
        .timeout(LATEST_PROBE_TIMEOUT)
        .send().await.ok()?.error_for_status().ok()?;
    let text = response.text().await.ok()?;
    release_display_version(text.trim())
}

async fn fetch_codebuddy_installer_release(
    client: &reqwest::Client,
    local: Option<&str>,
) -> Option<String> {
    hedge_with_fallback(
        fetch_codebuddy_cos_release(client),
        || async move {
            let package = tool_spec("codebuddy").npm_package?;
            drop_latest_behind_local(fetch_npm_stable_latest(client, package).await, local)
        },
        LATEST_PROBE_HEDGE_DELAY,
        LATEST_PROBE_TIMEOUT,
    )
    .await
}

async fn fetch_codex_official_channel_release(client: &reqwest::Client) -> Option<String> {
    let response = client
        .get("https://releases.openai.com/codex/channels/latest")
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let info = response.json::<serde_json::Value>().await.ok()?;
    info.get("tag_name")
        .and_then(|value| value.as_str())
        .map(|tag| tag.trim_start_matches("rust-v").trim_start_matches('v'))
        .and_then(release_display_version)
}

async fn fetch_codex_installer_release(
    client: &reqwest::Client,
    local: Option<&str>,
) -> Option<String> {
    hedge_with_fallback(
        fetch_codex_official_channel_release(client),
        || async move {
            let github = async move {
                drop_latest_behind_local(
                    fetch_github_latest_version(client, "openai/codex").await,
                    local,
                )
            };
            let npm = async move {
                let package = tool_spec("codex").npm_package?;
                drop_latest_behind_local(fetch_npm_stable_latest(client, package).await, local)
            };
            race_first_some(github, npm).await
        },
        LATEST_PROBE_HEDGE_DELAY,
        LATEST_PROBE_TIMEOUT,
    )
    .await
}

/// Classify the channel independently of non-comparable build metadata.
pub(super) fn version_is_prerelease(version: &str) -> bool {
    parse_semver(version.split('+').next().unwrap_or(version))
        .is_some_and(|(_, pre)| !pre.is_empty())
}

/// 解析 "2.1.156" / "2.1.156-beta.1" → (主版本三段, 预发布段)。无法解析返回 None。
/// 与前端 `src/lib/version.ts` 的 parseVersion 语义对称(跨语言各实现一份)。
/// patch 用 u64 以容纳 codex 的 `0.1.2505172116` 时间戳式版本而不溢出。
pub(super) fn parse_semver(v: &str) -> Option<([u64; 3], Vec<String>)> {
    let v = v.trim();
    // `+local` 段命中开发构建形态(git describe `238.g<sha>`,或含 canary /
    // nightly / dev 等开发通道标识,如 Hermes main/canary 自报的
    // `0.22.1+238.g<sha>`)时,版本号可能低于最新 release、内容反而更新,与
    // release 不可比 —— 返回 None,调用方据此保守处理。普通 semver build
    // metadata(如 `1.0.0+linux.1`)按 semver 规范忽略后照常比较。
    if let Some((_, local)) = v.split_once('+') {
        if is_dev_local(local) {
            return None;
        }
    }
    let core_and_pre = v.split('+').next().unwrap_or("");
    let (core, pre) = match core_and_pre.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (core_and_pre, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None; // 多于三段,非法
    }
    let pre_segments: Vec<String> = pre
        .map(|p| p.split('.').map(|s| s.to_string()).collect())
        .unwrap_or_default();
    if pre_segments.iter().any(|segment| segment.is_empty()) {
        return None;
    }
    Some(([major, minor, patch], pre_segments))
}

/// local version 段的开发构建形态:git describe(`238.g<sha>`)或常见开发通道标识
/// (canary / nightly / dev / dirty / snapshot)。普通 semver build metadata
/// (如 `linux.1`)不命中 —— 与前端 `src/lib/version.ts` 的 DEV_LOCAL_RE 语义对称。
static DEV_LOCAL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\d+\.g[0-9a-f]{4,}|(^|\.)(canary|nightly|dev|dirty|snapshot)(\.|$)")
        .expect("Invalid dev-local regex")
});

fn is_dev_local(local: &str) -> bool {
    DEV_LOCAL_RE.is_match(local)
}

/// 比较两个版本号(遵循 semver:主版本三段优先;core 相等时有预发布 < 无预发布;
/// 预发布段逐段比 —— 数字段按数值、数字段 < 非数字段、非数字段按 ASCII、前缀相同
/// 则段更多者更大)。任一无法解析返回 None,调用方据此保守处理。
pub(super) fn compare_semver(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (ac, ap) = parse_semver(a)?;
    let (bc, bp) = parse_semver(b)?;
    for i in 0..3 {
        match ac[i].cmp(&bc[i]) {
            Ordering::Equal => continue,
            other => return Some(other),
        }
    }
    match (ap.is_empty(), bp.is_empty()) {
        (true, true) => return Some(Ordering::Equal),
        (true, false) => return Some(Ordering::Greater),
        (false, true) => return Some(Ordering::Less),
        (false, false) => {}
    }
    for (x, y) in ap.iter().zip(bp.iter()) {
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(xv), Ok(yv)) => xv.cmp(&yv),
            (Ok(_), Err(_)) => Ordering::Less, // 数字段 < 非数字段
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.as_str().cmp(y.as_str()),
        };
        if ord != Ordering::Equal {
            return Some(ord);
        }
    }
    Some(ap.len().cmp(&bp.len()))
}

/// 从一次 registry 请求得到的完整 dist-tags 出发,挑选要展示的"最新版本"。
///
/// 规则:默认就是 `latest`;仅当本地版本已**严格领先** `latest`(说明用户主动在
/// 抢先通道)时,才把 `prerelease_tags` 指向的版本纳入比较,取其中能被解析、且
/// 高于 `latest` 的最高者。无法解析或不高于 latest 的脏 tag 一律落选。
fn pick_latest_version(
    dist_tags: &serde_json::Map<String, serde_json::Value>,
    prerelease_tags: &[&str],
    local_version: Option<&str>,
) -> Option<String> {
    use std::cmp::Ordering;
    let latest = dist_tags.get("latest").and_then(|v| v.as_str())?;

    // 本地是否严格领先 latest;任一无法解析则按"未领先"保守处理(只看 latest)。
    let local_ahead = local_version
        .and_then(|local| compare_semver(local, latest))
        .map(|ord| ord == Ordering::Greater)
        .unwrap_or(false);
    if prerelease_tags.is_empty() || !local_ahead {
        return Some(latest.to_string());
    }

    let mut best = latest.to_string();
    for tag in prerelease_tags {
        if let Some(candidate) = dist_tags.get(*tag).and_then(|v| v.as_str()) {
            if compare_semver(candidate, &best) == Some(Ordering::Greater) {
                best = candidate.to_string();
            }
        }
    }
    Some(best)
}

/// npm 包 dist-tags 专用端点的 URL。
///
/// 该端点的响应体就是 dist-tags 对象本身(几十到几千字节);而 `/{package}` 返回的是
/// 含每个历史版本元数据的完整 packument,codex / opencode / openclaw 这类高频发版的包
/// 已有十几到二十几 MB,一次刷新要下几十 MB(#7339)。scoped 包名的 `/` 按 registry
/// 约定转义成 `%2f`。
fn npm_dist_tags_url(package: &str) -> String {
    format!(
        "https://registry.npmjs.org/-/package/{}/dist-tags",
        package.replace('/', "%2f")
    )
}

/// 拉取 npm 包的完整 dist-tags(单次请求即含 latest/next/beta/...)。
///
/// 与 GitHub / PyPI 两条来源一样套 `LATEST_PROBE_TIMEOUT`:取不到就返回 None,由调用方
/// 显示「未知」,而不是沿用全局客户端的 600s 总超时让卡片一直「加载中」。包不存在时
/// 端点返回 404 与一个 JSON 字符串体,解析成 Map 失败,同样落到 None。
pub(super) async fn fetch_npm_dist_tags(
    client: &reqwest::Client,
    package: &str,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let resp = client
        .get(npm_dist_tags_url(package))
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?;
    resp.json::<serde_json::Map<String, serde_json::Value>>()
        .await
        .ok()
}

/// 查询某 npm 工具要展示的"最新版本":取 `latest`,并在本地版本领先时按工具的
/// 预发布通道(见 `npm_prerelease_tags`)补查 —— 复用同一次 registry 响应,无额外请求。
async fn fetch_npm_latest_for_tool(
    client: &reqwest::Client,
    package: &str,
    tool: &str,
    local_version: Option<&str>,
) -> Option<String> {
    let dist_tags = fetch_npm_dist_tags(client, package).await?;
    if tool == "claude" {
        let channel = tokio::task::spawn_blocking(claude_update_channel)
            .await
            .ok()
            .flatten();
        return pick_claude_latest_version(&dist_tags, channel.as_deref(), local_version);
    }
    pick_latest_version(
        &dist_tags,
        tool_spec(tool).npm_prerelease_tags,
        local_version,
    )
}

fn claude_update_channel() -> Option<String> {
    let text = std::fs::read_to_string(crate::config::get_claude_settings_path()).ok()?;
    let settings: serde_json::Value = serde_json::from_str(&text).ok()?;
    settings
        .get("autoUpdatesChannel")?
        .as_str()
        .map(|channel| channel.trim().to_ascii_lowercase())
}

fn claude_release_channel(channel: Option<&str>) -> &'static str {
    if channel == Some("stable") {
        "stable"
    } else {
        "latest"
    }
}

// Homebrew is resolved from its own formula/cask before reaching this npm path.
// Native installers use the same channel in their release endpoint above.
fn pick_claude_latest_version(
    dist_tags: &serde_json::Map<String, serde_json::Value>,
    channel: Option<&str>,
    local_version: Option<&str>,
) -> Option<String> {
    if claude_release_channel(channel) == "stable" {
        if let Some(stable) = dist_tags.get("stable").and_then(|value| value.as_str()) {
            return Some(stable.to_string());
        }
    }
    pick_latest_version(
        dist_tags,
        tool_spec("claude").npm_prerelease_tags,
        local_version,
    )
}

/// 多来源版本探测（官方原生发布源、GitHub Releases 等）在无代理或受限网络下可能直接超时
/// 或触发限流（见 #10692），既拖慢整个「应用」页刷新又拿不到版本号。先给主源一个短暂的优先窗口；
/// 超出窗口仍未返回（或快速失败）时并发/立即启用备用源，任一先拿到有效版本就立即返回，
/// 且总耗时仍受 `LATEST_PROBE_TIMEOUT` 封顶（避免串联双 15s 拖成 30s）。
const LATEST_PROBE_HEDGE_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

async fn race_first_some<A, B>(first: A, second: B) -> Option<String>
where
    A: std::future::Future<Output = Option<String>>,
    B: std::future::Future<Output = Option<String>>,
{
    tokio::pin!(first);
    tokio::pin!(second);
    tokio::select! {
        biased;
        res = &mut first => {
            if res.is_some() {
                res
            } else {
                second.await
            }
        }
        res = &mut second => {
            if res.is_some() {
                res
            } else {
                first.await
            }
        }
    }
}

async fn hedge_with_fallback<P, F, FutF>(
    primary: P,
    fallback: F,
    hedge_delay: std::time::Duration,
    total_timeout: std::time::Duration,
) -> Option<String>
where
    P: std::future::Future<Output = Option<String>>,
    F: FnOnce() -> FutF,
    FutF: std::future::Future<Output = Option<String>>,
{
    let work = async move {
        tokio::pin!(primary);
        let hedge_sleep = tokio::time::sleep(hedge_delay);
        tokio::pin!(hedge_sleep);

        tokio::select! {
            biased;
            res = &mut primary => {
                if res.is_some() {
                    return res;
                }
                return fallback().await;
            }
            _ = &mut hedge_sleep => {}
        }

        race_first_some(primary, fallback()).await
    };

    tokio::time::timeout(total_timeout, work)
        .await
        .ok()
        .flatten()
}

/// 主源优先、兜底后台预取：主源完整保留 `total_timeout`（绝不提前截断，避免慢网络下
/// 误切滞后兜底或 npm 尚未同步版本引发 ETARGET）。仅当主源快速返回 `None` 时立即执行兜底；
/// 若主源在 `prefetch_delay`（与 hedge 一致为 2s）后仍未返回，则在后台预取兜底但仍继续等待主源，
/// 只有在主源返回 `None` 或总超时耗尽时才采用已预取的兜底结果，总耗时仍受 `total_timeout` 封顶。
async fn prefer_primary_with_late_fallback<P, F, FutF>(
    primary: P,
    fallback: F,
    prefetch_delay: std::time::Duration,
    total_timeout: std::time::Duration,
) -> Option<String>
where
    P: std::future::Future<Output = Option<String>>,
    F: FnOnce() -> FutF,
    FutF: std::future::Future<Output = Option<String>>,
{
    tokio::pin!(primary);
    let total_sleep = tokio::time::sleep(total_timeout);
    tokio::pin!(total_sleep);
    let prefetch_sleep = tokio::time::sleep(prefetch_delay.min(total_timeout));
    tokio::pin!(prefetch_sleep);

    tokio::select! {
        biased;
        res = &mut primary => {
            if res.is_some() {
                return res;
            }
            return tokio::select! {
                biased;
                res = fallback() => res,
                _ = &mut total_sleep => None,
            };
        }
        _ = &mut total_sleep => return None,
        _ = &mut prefetch_sleep => {}
    }

    let fallback_fut = fallback();
    tokio::pin!(fallback_fut);
    let mut fallback_done = false;
    let mut fallback_result: Option<String> = None;

    loop {
        tokio::select! {
            biased;
            res = &mut primary => {
                if res.is_some() {
                    return res;
                }
                if fallback_done {
                    return fallback_result;
                }
                return tokio::select! {
                    biased;
                    res = &mut fallback_fut => res,
                    _ = &mut total_sleep => None,
                };
            }
            res = &mut fallback_fut, if !fallback_done => {
                fallback_done = true;
                fallback_result = res;
            }
            _ = &mut total_sleep => {
                return fallback_result;
            }
        }
    }
}

/// 从 npm dist-tags 中提取非预发布的稳定 `latest` 版本，供各原生安装渠道作为兜底。
fn stable_npm_latest_from_dist_tags(
    dist_tags: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    dist_tags
        .get("latest")
        .and_then(|value| value.as_str())
        .and_then(release_display_version)
        .filter(|version| !version_is_prerelease(version))
}

async fn fetch_npm_stable_latest(client: &reqwest::Client, package: &str) -> Option<String> {
    let dist_tags = fetch_npm_dist_tags(client, package).await?;
    stable_npm_latest_from_dist_tags(&dist_tags)
}

async fn fetch_claude_official_release(
    client: &reqwest::Client,
    channel: Option<&str>,
) -> Option<String> {
    let version = client
        .get(format!(
            "https://downloads.claude.ai/claude-code-releases/{}",
            claude_release_channel(channel)
        ))
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .text()
        .await
        .ok()?;
    release_display_version(version.trim())
}

/// 原生 Claude 安装仅沿 `latest` / `stable` 通道升级，npm 兜底按同名 dist-tag 对齐，
/// 不把 `next` 暴露给原生安装，也不在 `stable` 缺失时静默切回 `latest`。
fn claude_native_npm_fallback_version(
    dist_tags: &serde_json::Map<String, serde_json::Value>,
    channel: Option<&str>,
) -> Option<String> {
    let tag = claude_release_channel(channel);
    dist_tags
        .get(tag)
        .and_then(|value| value.as_str())
        .and_then(release_display_version)
}

async fn fetch_claude_native_latest_version(
    client: &reqwest::Client,
    local: Option<&str>,
) -> Option<String> {
    let channel = tokio::task::spawn_blocking(claude_update_channel)
        .await
        .ok()
        .flatten();
    let channel_ref = channel.as_deref();
    let primary = fetch_claude_official_release(client, channel_ref);
    let fallback = || async move {
        let package = tool_spec("claude").npm_package?;
        let dist_tags = fetch_npm_dist_tags(client, package).await?;
        drop_latest_behind_local(
            claude_native_npm_fallback_version(&dist_tags, channel_ref),
            local,
        )
    };
    hedge_with_fallback(
        primary,
        fallback,
        LATEST_PROBE_HEDGE_DELAY,
        LATEST_PROBE_TIMEOUT,
    )
    .await
}

/// 版本探测请求的请求级超时。全局客户端是给代理转发用的（总超时 600s / 连接 30s），
/// 探测 latest 若沿用它，api.github.com / pypi.org 被阻断或握手后挂起时，Hermes 卡片
/// 与「刷新 / 全部升级」按钮会一直等；探测拿不到就退到下一来源或显示未知即可。
pub(super) const LATEST_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Antigravity CLI 的 installer 和自升级共用的发布清单地址：`manifests/<平台>.json`。
pub(super) const AGY_UPDATER_BASE_URL: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app";

/// Helper function to fetch latest version from GitHub releases
/// Antigravity CLI 的发布清单：`manifests/<平台>.json` 的 `version`。
async fn fetch_agy_latest_version(client: &reqwest::Client) -> Option<String> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "windows",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let url = format!("{AGY_UPDATER_BASE_URL}/manifests/{os}_{arch}.json");
    let resp = client
        .get(&url)
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let json = resp.json::<serde_json::Value>().await.ok()?;
    json.get("version")
        .and_then(|v| v.as_str())
        .and_then(release_display_version)
}

/// Step Code 官方发布清单（与 installer / `step update` 共用）的 `version` 字段。
fn step_release_version_from_json(json: &serde_json::Value) -> Option<String> {
    let raw = json.get("version")?.as_str()?.trim();
    let v = raw.strip_prefix("refs/tags/").unwrap_or(raw);
    release_display_version(
        v.strip_prefix("step-v")
            .or_else(|| v.strip_prefix('v'))
            .unwrap_or(v),
    )
}

async fn fetch_step_latest_version(client: &reqwest::Client) -> Option<String> {
    let resp = client
        .get("https://static-openapi.stepfun.com/stepcode/latest.json")
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    step_release_version_from_json(&resp.json::<serde_json::Value>().await.ok()?)
}

async fn fetch_opencode_v2_installer_version(client: &reqwest::Client) -> Option<String> {
    // The official v2 install script reads its release and package from this endpoint.
    let metadata = client
        .get("https://opencode.ai/update/api/latest/cli/npm")
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json::<serde_json::Value>()
        .await
        .ok()?;
    let version = release_display_version(metadata.get("version")?.as_str()?)?;
    (npm_package_for_version("opencode", Some(&version)) == Some(OPENCODE_V2_NPM_PACKAGE))
        .then_some(version)
}

async fn fetch_opencode_v2_npm_fallback(client: &reqwest::Client) -> Option<String> {
    let version = fetch_npm_stable_latest(client, OPENCODE_V2_NPM_PACKAGE).await?;
    (npm_package_for_version("opencode", Some(&version)) == Some(OPENCODE_V2_NPM_PACKAGE))
        .then_some(version)
}

async fn fetch_opencode_v2_curl_latest_version(
    client: &reqwest::Client,
    local: Option<&str>,
) -> Option<String> {
    hedge_with_fallback(
        fetch_opencode_v2_installer_version(client),
        || async move {
            let npm = async move {
                drop_latest_behind_local(fetch_opencode_v2_npm_fallback(client).await, local)
            };
            let github = async move {
                drop_latest_behind_local(fetch_opencode_v2_release(client).await, local)
            };
            race_first_some(npm, github).await
        },
        LATEST_PROBE_HEDGE_DELAY,
        LATEST_PROBE_TIMEOUT,
    )
    .await
}

async fn fetch_opencode_v2_npm_with_fallback(
    client: &reqwest::Client,
    local: Option<&str>,
) -> Option<String> {
    prefer_primary_with_late_fallback(
        fetch_npm_latest_for_tool(client, OPENCODE_V2_NPM_PACKAGE, "opencode", local),
        || async move { drop_latest_behind_local(fetch_opencode_v2_release(client).await, local) },
        LATEST_PROBE_HEDGE_DELAY,
        LATEST_PROBE_TIMEOUT,
    )
    .await
}

// GitHub's /latest endpoint intentionally stays on the OpenCode 1 release line.
async fn fetch_opencode_v2_release(client: &reqwest::Client) -> Option<String> {
    let releases: Vec<serde_json::Value> = client
        .get("https://api.github.com/repos/anomalyco/opencode/releases?per_page=30")
        .header("User-Agent", "cc-switch")
        .header("Accept", "application/vnd.github+json")
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    opencode_v2_release_version(&releases)
}

fn opencode_v2_release_version(releases: &[serde_json::Value]) -> Option<String> {
    releases
        .iter()
        .filter(|release| {
            release.get("prerelease").and_then(|value| value.as_bool()) == Some(false)
        })
        .filter_map(|release| release.get("tag_name")?.as_str())
        .filter_map(|tag| tag.strip_prefix('v'))
        .filter_map(|version| {
            let (core, pre) = parse_semver(version)?;
            (core[0] >= 2 && pre.is_empty()).then_some((core, version))
        })
        .max_by_key(|(core, _)| *core)
        .map(|(_, version)| version.to_string())
}

/// 原生 Copilot CLI 的 npm 兜底与 GitHub Releases 保持一致：
/// 稳定版只看非预发布的 `latest`；预发布版同时比较 `latest` 与 `prerelease` 取更高者。
fn copilot_native_npm_fallback_version(
    dist_tags: &serde_json::Map<String, serde_json::Value>,
    local_version: Option<&str>,
) -> Option<String> {
    if !local_version.is_some_and(version_is_prerelease) {
        return stable_npm_latest_from_dist_tags(dist_tags);
    }
    ["latest", "prerelease"]
        .into_iter()
        .filter_map(|tag| dist_tags.get(tag)?.as_str())
        .filter_map(release_display_version)
        .max_by(|a, b| compare_semver(a, b).unwrap_or(std::cmp::Ordering::Equal))
}

async fn fetch_copilot_github_release(
    client: &reqwest::Client,
    local_version: Option<&str>,
) -> Option<String> {
    if !local_version.is_some_and(version_is_prerelease) {
        return fetch_github_latest_version(client, "github/copilot-cli").await;
    }
    if let Some(resp) = client
        .get("https://api.github.com/repos/github/copilot-cli/releases?per_page=20")
        .header("User-Agent", "cc-switch")
        .header("Accept", "application/vnd.github+json")
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()
        .and_then(|r| r.error_for_status().ok())
    {
        if let Ok(list) = resp.json::<Vec<serde_json::Value>>().await {
            if let Some(version) = copilot_github_release_version(&list, local_version) {
                return Some(version);
            }
        }
    }
    fetch_github_latest_version(client, "github/copilot-cli").await
}

async fn fetch_copilot_github_latest_version(
    client: &reqwest::Client,
    local_version: Option<&str>,
) -> Option<String> {
    hedge_with_fallback(
        fetch_copilot_github_release(client, local_version),
        || async move {
            let package = tool_spec("copilot").npm_package?;
            let dist_tags = fetch_npm_dist_tags(client, package).await?;
            drop_latest_behind_local(
                copilot_native_npm_fallback_version(&dist_tags, local_version),
                local_version,
            )
        },
        LATEST_PROBE_HEDGE_DELAY,
        LATEST_PROBE_TIMEOUT,
    )
    .await
}

fn copilot_github_release_version(
    releases: &[serde_json::Value],
    local_version: Option<&str>,
) -> Option<String> {
    let include_prerelease = local_version.is_some_and(version_is_prerelease);
    releases
        .iter()
        .filter(|release| release.get("draft").and_then(|v| v.as_bool()) != Some(true))
        .filter(|release| {
            include_prerelease || release.get("prerelease").and_then(|v| v.as_bool()) == Some(false)
        })
        .filter_map(github_release_version_from_json)
        .max_by(|a, b| compare_semver(a, b).unwrap_or(std::cmp::Ordering::Equal))
}

async fn fetch_github_latest_version(client: &reqwest::Client, repo: &str) -> Option<String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = client
        .get(&url)
        .header("User-Agent", "cc-switch")
        .header("Accept", "application/vnd.github+json")
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?;
    let json = resp.json::<serde_json::Value>().await.ok()?;
    github_release_version_from_json(&json)
}

/// 从 GitHub latest release 的 JSON 中提取展示用版本号。
///
/// 优先取 release `name` 里能解析为语义版本的数字，其次才是 `tag_name`（去 `v` 前缀）：
/// Hermes 的 tag 是日历式（`v2026.8.31`），CLI 自报的语义版本 `0.21.0` 只出现在
/// name（"Hermes Agent v0.21.0 (v2026.8.31)"）里。两条路都经 `release_display_version`
/// 过滤——日历式数字若被当成版本号，前端三段解析会成功（2026 > 0）并永久判定
/// "有可用更新"，点升级后版本不变又触发"版本未变"误报；拿不到语义版本宁可返回
/// None，让调用方退到别的来源。限流（403 JSON 只有 message）同样落到 None。
fn github_release_version_from_json(json: &serde_json::Value) -> Option<String> {
    let from_name = json
        .get("name")
        .and_then(|v| v.as_str())
        .and_then(|name| release_display_version(&extract_version(name)));
    from_name.or_else(|| {
        json.get("tag_name")
            .and_then(|v| v.as_str())
            .and_then(|tag| release_display_version(tag.strip_prefix('v').unwrap_or(tag)))
    })
}

/// 只接受能按语义版本解析、且首段不像年份（< 1000）的字符串作展示版本。
fn release_display_version(candidate: &str) -> Option<String> {
    match parse_semver(candidate) {
        Some(([major, ..], _)) if major < 1000 => Some(candidate.to_string()),
        _ => None,
    }
}

/// 兜底来源给出的 latest 若已被本地版本严格超过，则不展示（返回 None）——
/// 展示一个比当前还旧的"最新版本"只会复现用户报告的"最新 < 当前"矛盾。
/// 任一侧无法解析时按"未领先"保守处理，照常展示。
fn drop_latest_behind_local(latest: Option<String>, local_version: Option<&str>) -> Option<String> {
    let latest = latest?;
    let local_leads = local_version
        .and_then(|local| compare_semver(local, &latest))
        .is_some_and(|ord| ord == std::cmp::Ordering::Greater);
    (!local_leads).then_some(latest)
}

async fn fetch_hermes_latest_version(
    client: &reqwest::Client,
    local_version: Option<&str>,
) -> Option<String> {
    prefer_primary_with_late_fallback(
        fetch_github_latest_version(client, "NousResearch/hermes-agent"),
        || async move {
            let pypi = fetch_pypi_latest_version(client, "hermes-agent").await;
            drop_latest_behind_local(pypi, local_version)
        },
        LATEST_PROBE_HEDGE_DELAY,
        LATEST_PROBE_TIMEOUT,
    )
    .await
}

/// Helper function to fetch latest version from PyPI
async fn fetch_pypi_latest_version(client: &reqwest::Client, package: &str) -> Option<String> {
    let url = format!("https://pypi.org/pypi/{package}/json");
    match client.get(&url).timeout(LATEST_PROBE_TIMEOUT).send().await {
        Ok(resp) => {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                json.get("info")
                    .and_then(|info| info.get("version"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            } else {
                None
            }
        }
        Err(_) => None,
    }
}

/// 预编译的版本号正则表达式。末尾的 `(\+[\w.-]+)?` 保留 PEP 440 local version
/// 段(git describe 风格,如 Hermes main/canary 开发构建 `0.22.1+238.g<sha>`),
/// 让前端能据此识别开发构建,避免把"版本号更低但内容更新"误报成"有新版本"。
pub(super) static VERSION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\d+\.\d+\.\d+(-[\w-]+(?:\.[\w-]+)*)?(\+[\w-]+(?:\.[\w-]+)*)?")
        .expect("Invalid version regex")
});

/// WSL 版本探测载荷先打印的哨兵。用户 shell 的启动文件（Ubuntu 的 update-motd、
/// `/etc/bash.bashrc` 的 sudo 提示、nvm 的 `Using Node vX.Y.Z` 等）输出都在它前面，
/// 解析时只看它之后的内容（#7347）。
#[cfg_attr(not(windows), allow(dead_code))]
const VERSION_PROBE_SENTINEL: &str = "__CCSWITCH_VERSION__";

/// 版本探测交给用户 shell 执行的命令：先打哨兵，再跑 `--version`。
/// 不含单引号，可以直接嵌进外层 `'...'`。
#[cfg_attr(not(windows), allow(dead_code))]
fn version_probe_payload(tool: &str) -> String {
    let check = if tool == "step" {
        r#"step --help | grep -F ".stepcode/models.json" >/dev/null && "#
    } else {
        ""
    };
    format!(
        "echo {VERSION_PROBE_SENTINEL}; echo {VERSION_PROBE_SENTINEL} >&2; {check}{tool} --version"
    )
}
/// 取哨兵**最后一次**出现之后的输出。
///
/// 取最后一次：兜底链 `-lic || -lc || -c` 失败重试时会多次打印哨兵。
/// 按子串而非整行查找：OSC 序列可能没有换行、直接粘在哨兵前面。
/// 找不到哨兵（shell 在执行载荷之前就失败）时原样返回，保持原有行为。
#[cfg_attr(not(windows), allow(dead_code))]
fn after_version_sentinel(output: &str) -> &str {
    match output.rfind(VERSION_PROBE_SENTINEL) {
        Some(i) => output[i + VERSION_PROBE_SENTINEL.len()..].trim(),
        None => output,
    }
}

/// 判断 shell 输出是否表示"找不到该命令"。
/// 只认各 shell 的固定格式，避免把工具自身的 `module not found` 之类错误当成没装：
/// bash/zsh `command not found`，dash/sh `<tool>: not found`，fish `Unknown command`。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_shell_command_missing(err: &str, tool: &str) -> bool {
    err.contains("command not found")
        || err.contains(&format!("{tool}: not found"))
        || err.contains("Unknown command")
}

/// 从版本输出中提取纯版本号
pub(super) fn extract_version(raw: &str) -> String {
    VERSION_RE
        .find(raw)
        .map(|m| m.as_str().to_string())
        .unwrap_or_else(|| raw.to_string())
}

/// Display, per-install diagnostics and WSL update verification share one parser.
pub(super) fn parse_tool_version_output(tool: &str, stdout: &str, stderr: &str) -> Option<String> {
    if tool != "opencode" {
        let raw = if stdout.trim().is_empty() {
            stderr
        } else {
            stdout
        };
        return (!raw.trim().is_empty()).then(|| extract_version(raw.trim()));
    }
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*(?:opencode\s+)?v?(\d+\.\d+\.\d+)(.*)$")
            .expect("valid OpenCode version candidate")
    });
    static VALID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z_.-]+)?(?:\+[0-9A-Za-z_.-]+)?$")
            .expect("valid OpenCode version syntax")
    });
    let mut versions = std::collections::BTreeSet::new();
    for line in stdout.lines().chain(stderr.lines()) {
        let Some(captures) = LINE.captures(line) else {
            continue;
        };
        let core = &captures[1];
        let tail = &captures[2];
        let trimmed = tail.trim();
        let version = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("(OpenCode)") {
            core.to_owned()
        } else if tail.chars().next().is_some_and(char::is_whitespace) {
            // Whitespace cannot split a version from its channel/build suffix.
            if trimmed.starts_with('-') || trimmed.starts_with('+') {
                return None;
            }
            // e.g. `22.14.123 (Node.js)` is a diagnostic, not another app version.
            continue;
        } else {
            // Preserve the entire suffix (including malformed Unicode whitespace)
            // until validation; never discard an invalid candidate in mixed output.
            let mut version = format!("{core}{}", tail.trim_end());
            if version.to_ascii_lowercase().ends_with("(opencode)") {
                let prefix = &version[..version.len() - "(OpenCode)".len()];
                if prefix.chars().last().is_some_and(char::is_whitespace) {
                    version = prefix.trim_end().to_owned();
                }
            }
            version
        };
        if !VALID.is_match(&version) {
            return None;
        }
        parse_semver(version.split('+').next()?)?;
        versions.insert(version);
    }
    (versions.len() == 1)
        .then(|| versions.into_iter().next())
        .flatten()
}

/// `step` 在部分开发机 PATH 上会与 Smallstep CLI (`smallstep/cli`) 撞名：
/// Smallstep 的 `--version` 输出 `Smallstep CLI/<ver> (...)`，而 Step Code 输出纯 semver。
/// 拒绝 Smallstep 的输出，避免版本探测、安装枚举与卸载误认。
pub(super) fn is_foreign_tool_version_output(tool: &str, raw: &str) -> bool {
    tool == "step" && raw.to_ascii_lowercase().contains("smallstep")
}

/// 工具未安装时的统一错误文案；WSL 路径会再拼上 `[WSL:{distro}] ` 前缀。
pub(super) const NOT_INSTALLED: &str = "not installed or not executable";

/// 已定位到的可执行文件跑 `--version` 却什么都没输出时的诊断。文件在、拿不到版本，
/// 就是「装了但跑不起来」：安装位置列表照样会列出它，这里若报没装，同一行会既在
/// 「已安装」组里、又显示「未安装」和安装按钮。
pub(super) fn silent_version_probe_detail(status: std::process::ExitStatus) -> String {
    match status.code() {
        Some(0) => "`--version` printed nothing".to_string(),
        Some(code) => format!("`--version` exited with code {code} and printed nothing"),
        None => "`--version` was terminated and printed nothing".to_string(),
    }
}

/// CLI 版本探测结果，跨平台统一各 probe（`try_get_version` /
/// `try_get_version_wsl` / `scan_cli_version`）的返回，进而在 `ToolVersion` 上给出
/// 结构化的 `installed_but_broken` 信号——避免前端靠匹配错误文案反推语义。
///
/// 关键区分"没装"与"装了但 `--version` 自身报错退出"（如工具要求更高的 Node 版本）：
/// 后者必须如实上报、不去别处捞旧版掩盖，否则"升级到新版却跑不起来"会被旧版盖住，
/// 表现为"升级成功但版本号不变"。
pub(super) enum ShellProbe {
    /// 成功拿到版本号
    Found(String),
    /// 可执行存在、但 `--version` 非零退出（携带诊断信息，如 stderr 末尾若干行）
    FoundButFailed(String),
    /// 没找到该命令（携带描述性消息，供 UI 展示）
    NotFound(String),
    /// 路径无法访问等探测错误；不能据此断言已安装或未安装。
    Failed(String),
}

/// 在非 Windows 平台用缓存的宿主环境快照纯 Rust 定位默认入口后直接执行
/// `{launcher} --version`，不再起 `$SHELL -lic "{exe} --version"`。
/// 返回 `(ShellProbe, Option<ResolvedPathDefault>)`，供调用方直接复用定位结果。
///
/// Windows 不走此路径：`cmd /C {tool}` 可能误触发 App Execution Alias /
/// 协议处理器（曾导致 Windows 版整体被禁用），那里改由
/// `probe_path_default_version_with_location` / `scan_cli_version_with_location`
/// 只执行已定位到的真实可执行文件。
#[cfg(not(target_os = "windows"))]
fn try_get_version(tool: &str) -> (ShellProbe, Option<ResolvedPathDefault>) {
    let deadline = CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT));
    let Some(entry) = resolve_path_default_entry(tool, deadline).ok().flatten() else {
        return (ShellProbe::NotFound(NOT_INSTALLED.to_string()), None);
    };

    let located_volta = verified_volta_manager(&entry.launcher).is_some();
    let env = host_env_snapshot();
    // 只有 Volta shim 需要把所在目录前置到 PATH；其余工具沿用登录 shell 的 PATH 顺序，
    // 避免入口目录里并存的旧版 Node 覆盖排在前面的新版 Node。
    let probe_path = if located_volta {
        entry.launcher.parent().map_or_else(
            || env.merged_path.clone(),
            |dir| prepend_search_dir_to_path(dir, &env.merged_path),
        )
    } else {
        env.merged_path.clone()
    };
    let output = run_probe_version_command(&entry.launcher, &probe_path, deadline);

    match output {
        Ok(out) => {
            let stdout = decode_command_output(&out.stdout).trim().to_string();
            let stderr = decode_command_output(&out.stderr).trim().to_string();
            if out.status.success() {
                let raw = if stdout.is_empty() { &stderr } else { &stdout };
                if is_foreign_tool_version_output(tool, raw) {
                    (ShellProbe::NotFound(NOT_INSTALLED.to_string()), None)
                } else if raw.is_empty() {
                    let detail = if located_volta {
                        "The located Volta shim returned no version".into()
                    } else {
                        silent_version_probe_detail(out.status)
                    };
                    (ShellProbe::FoundButFailed(detail), Some(entry))
                } else {
                    let probe = parse_tool_version_output(tool, &stdout, &stderr)
                        .map(ShellProbe::Found)
                        .unwrap_or_else(|| {
                            ShellProbe::FoundButFailed(
                                "Cannot verify the reported OpenCode version.".into(),
                            )
                        });
                    (probe, Some(entry))
                }
            } else {
                // 直接执行已定位的二进制后，非零退出意味着命令存在但 `--version` 失败
                // （包括 exit 127 找不到解释器），须如实上报、不 fallback 掩盖。
                let err = if stderr.is_empty() { stdout } else { stderr };
                if is_foreign_tool_version_output(tool, &err) {
                    (ShellProbe::NotFound(NOT_INSTALLED.to_string()), None)
                } else {
                    let detail = if !err.is_empty() {
                        version_probe_error(&err)
                    } else if located_volta {
                        "The located Volta shim could not run".into()
                    } else {
                        silent_version_probe_detail(out.status)
                    };
                    (ShellProbe::FoundButFailed(detail), Some(entry))
                }
            }
        }
        Err(error) => (
            ShellProbe::FoundButFailed(
                if located_volta || error.starts_with("Command timed out") {
                    error
                } else {
                    format!("failed to launch {}: {error}", entry.launcher.display())
                },
            ),
            Some(entry),
        ),
    }
}
#[cfg(target_os = "windows")]
fn try_get_version_wsl(
    tool: &str,
    distro: &str,
    force_shell: Option<&str>,
    force_shell_flag: Option<&str>,
) -> ShellProbe {
    use std::process::Command;

    // 防御性断言：tool 只能是预定义的值
    debug_assert!(known_tool(tool).is_some(), "unexpected tool name: {tool}");

    // 校验 distro 名称，防止命令注入
    if !is_valid_wsl_distro_name(distro) {
        return ShellProbe::NotFound(format!("[WSL:{distro}] invalid distro name"));
    }

    // 构建 Shell 脚本检测逻辑
    let (shell, flag, cmd) = if let Some(shell) = force_shell {
        // Defensive validation: never allow an arbitrary executable name here.
        if !is_valid_shell(shell) {
            return ShellProbe::NotFound(format!("[WSL:{distro}] invalid shell: {shell}"));
        }
        let shell = shell.rsplit('/').next().unwrap_or(shell);
        let flag = if let Some(flag) = force_shell_flag {
            if !is_valid_shell_flag(flag) {
                return ShellProbe::NotFound(format!("[WSL:{distro}] invalid shell flag: {flag}"));
            }
            flag
        } else {
            default_flag_for_shell(shell)
        };

        (shell.to_string(), flag, version_probe_payload(tool))
    } else {
        if let Some(flag) = force_shell_flag {
            if !is_valid_shell_flag(flag) {
                return ShellProbe::NotFound(format!("[WSL:{distro}] invalid shell flag: {flag}"));
            }
        }
        let cmd = wsl_auto_shell_command(&version_probe_payload(tool), force_shell_flag);

        ("sh".to_string(), "-c", cmd)
    };

    let output = Command::new("wsl.exe")
        .args(["-d", distro, "--", &shell, flag, &cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    match output {
        Ok(out) => {
            let stdout = decode_command_output(&out.stdout).trim().to_string();
            let stderr = decode_command_output(&out.stderr).trim().to_string();
            // 启动文件的输出都在哨兵之前，只看它之后（#7347）
            let payload_out = after_version_sentinel(&stdout).to_string();
            let payload_err = after_version_sentinel(&stderr).to_string();
            if out.status.success() {
                let raw = if payload_out.is_empty() {
                    &payload_err
                } else {
                    &payload_out
                };
                if raw.is_empty() || is_foreign_tool_version_output(tool, raw) {
                    ShellProbe::NotFound(format!("[WSL:{distro}] {NOT_INSTALLED}"))
                } else {
                    parse_tool_version_output(tool, &payload_out, &payload_err)
                        .map(ShellProbe::Found)
                        .unwrap_or_else(|| {
                            ShellProbe::FoundButFailed(
                                "Cannot verify the reported OpenCode version.".into(),
                            )
                        })
                }
            } else {
                let err = if stderr.is_empty() {
                    payload_out
                } else {
                    stderr
                };
                // wsl.exe 透传的退出码不总可靠，故同时用 exit 127 与 shell 的"找不到命令"
                // 文本兜底判别"没装"；其余非零退出视作"装了但 --version 报错"。
                let not_found = err.is_empty()
                    || out.status.code() == Some(127)
                    || is_shell_command_missing(&err, tool)
                    || is_foreign_tool_version_output(tool, &err);
                if not_found {
                    ShellProbe::NotFound(format!("[WSL:{distro}] {NOT_INSTALLED}"))
                } else {
                    ShellProbe::FoundButFailed(format!(
                        "[WSL:{distro}] {}",
                        version_probe_error(&err)
                    ))
                }
            }
        }
        Err(e) => ShellProbe::NotFound(format!("[WSL:{distro}] exec failed: {e}")),
    }
}

/// 非 Windows 平台的 WSL 版本检测存根
/// 注意：此函数实际上不会被调用，因为 `wsl_distro_from_path` 在非 Windows 平台总是返回 None。
/// 保留此函数是为了保持 API 一致性，防止未来重构时遗漏。
#[cfg(not(target_os = "windows"))]
fn try_get_version_wsl(
    _tool: &str,
    _distro: &str,
    _force_shell: Option<&str>,
    _force_shell_flag: Option<&str>,
) -> ShellProbe {
    ShellProbe::NotFound("WSL check not supported on this platform".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_v2_github_fallback_skips_legacy_and_prerelease_tags() {
        let releases = vec![
            serde_json::json!({"tag_name":"v1.19.6","prerelease":false}),
            serde_json::json!({"tag_name":"process-daemon-v3.0.0","prerelease":false}),
            serde_json::json!({"tag_name":"v2.4.0-beta.1","prerelease":true}),
            serde_json::json!({"tag_name":"v2.2.7","prerelease":false}),
            serde_json::json!({"tag_name":"v2.3.2","prerelease":false}),
        ];
        assert_eq!(
            opencode_v2_release_version(&releases).as_deref(),
            Some("2.3.2")
        );
    }

    #[test]
    fn opencode_uses_the_matching_npm_release_line() {
        assert_eq!(
            npm_package_for_version("opencode", Some("1.19.6")),
            Some("opencode-ai")
        );
        assert_eq!(
            npm_package_for_version("opencode", Some("2.3.2")),
            Some(OPENCODE_V2_NPM_PACKAGE)
        );
        assert_eq!(
            npm_package_for_version("opencode", None),
            Some("opencode-ai")
        );
    }

    #[test]
    fn linux_open_code_two_uses_the_package_launcher_for_update_classification() {
        assert!(opencode_manual_update_for_version(
            "linux",
            Some("2.3.2"),
            || { Some(("/usr/bin/opencode".into(), "/opt/opencode/opencode".into())) }
        ));
        assert!(!opencode_manual_update_for_version(
            "linux",
            Some("2.3.2"),
            || {
                Some((
                    "/home/test/.npm/bin/opencode".into(),
                    "/home/test/.npm/lib/node_modules/@opencode/cli/bin/opencode".into(),
                ))
            }
        ));
    }

    #[test]
    fn opencode_display_and_update_parse_only_unambiguous_app_versions() {
        assert_eq!(
            parse_tool_version_output("opencode", "Node 22.14.0\n2.3.2-next.1", "").as_deref(),
            Some("2.3.2-next.1")
        );
        assert_eq!(
            parse_tool_version_output("opencode", "Node 22.14.0", "opencode 2.3.2-next.1")
                .as_deref(),
            Some("2.3.2-next.1")
        );
        assert_eq!(
            parse_tool_version_output("opencode", "22.14.0\n2.3.2-next.1", ""),
            None
        );
        assert_eq!(
            parse_tool_version_output("opencode", "Node 22.14.0", ""),
            None
        );
    }

    #[test]
    fn release_channel_ignores_build_metadata() {
        assert!(!version_is_prerelease("2.3.2+glibc.2.31.0-x64"));
        assert!(!version_is_prerelease("2.3.2+linux-x64"));
        assert!(version_is_prerelease("2.3.2-next.1+nightly"));
    }

    #[test]
    fn version_probe_preserves_hyphenated_prerelease_identifiers() {
        let version = extract_version("opencode 2.3.2--preview.1\nA newer release is available");
        assert_eq!(version, "2.3.2--preview.1");
        assert!(parse_semver(&version).is_some_and(|(_, pre)| !pre.is_empty()));
    }

    #[test]
    fn omp_native_check_uses_the_selected_updaters_result() {
        for (stdout, stderr, expected) in [
            (
                "Current version: 1.0.0\nNew version available: 2.0.0",
                "",
                Some("2.0.0"),
            ),
            (
                "Current channel: canary\nNew version available: 2.0.0-canary.1",
                "",
                Some("2.0.0-canary.1"),
            ),
            ("", "New version available: 2.0.0", Some("2.0.0")),
            ("Already up to date", "", Some("1.0.0")),
            ("Current version: 1.0.0", "unrecognized output", None),
        ] {
            assert_eq!(
                omp_checked_latest_version(stdout, stderr, Some("1.0.0")).as_deref(),
                expected
            );
        }
    }

    #[test]
    fn wsl_prereleases_require_manual_update_even_with_verified_npm_ownership() {
        for version in [
            "1.19.6-beta.1",
            "2.3.2-next.1",
            "2.3.2-next.1+nightly",
            "2.3.2--preview.1+local",
        ] {
            assert!(opencode_manual_update_for_version(
                "wsl",
                Some(version),
                || {
                    Some((
                        "/usr/local/bin/opencode".into(),
                        "/usr/local/lib/node_modules/opencode-ai/bin/opencode".into(),
                    ))
                }
            ));
        }
    }

    #[test]
    fn wsl_open_code_one_requires_verified_npm_ownership_before_offering_update() {
        let launcher = "/home/test/.opencode/bin/opencode";
        assert!(opencode_manual_update_for_version(
            "wsl",
            Some("1.19.6"),
            || { Some((launcher.into(), launcher.into())) }
        ));
        assert!(!opencode_manual_update_for_version(
            "wsl",
            Some("1.19.6"),
            || {
                Some((
                    "/home/test/.npm/bin/opencode".into(),
                    "/home/test/.npm/lib/node_modules/opencode-ai/bin/opencode".into(),
                ))
            }
        ));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn homebrew_releases_match_the_installed_package_and_kind() {
        let info = serde_json::json!({
            "casks": [
                {"token":"claude-code","installed":"2.1.322","version":"2.1.323,checksum"},
                {"token":"uninstalled","installed":null,"version":"9.9.9"}
            ],
            "formulae":[{"name":"opencode","installed":[{"version":"2.3.1"}],"versions":{"stable":"2.3.2"}}]
        });
        assert_eq!(
            super::homebrew_release_version(&info, "cask", "claude-code").as_deref(),
            Some("2.1.323")
        );
        assert_eq!(
            super::homebrew_release_version(&info, "formula", "opencode").as_deref(),
            Some("2.3.2")
        );
        assert!(super::homebrew_release_version(&info, "formula", "claude-code").is_none());
        assert!(super::homebrew_release_version(&info, "cask", "uninstalled").is_none());

        // OpenClaw releases use calendar versions such as 2026.12.1
        let openclaw = serde_json::json!({
            "casks": [],
            "formulae":[{"name":"openclaw-cli","installed":[{"version":"2026.12.1"}],"versions":{"stable":"2026.12.12"}}]
        });
        assert_eq!(
            super::homebrew_release_version(&openclaw, "formula", "openclaw-cli").as_deref(),
            Some("2026.12.12")
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    #[serial_test::serial]
    fn try_get_version_preserves_path_order_for_non_volta_launcher() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let new_bin = dir.path().join("new-bin");
        let old_bin = dir.path().join("old-bin");
        std::fs::create_dir_all(&new_bin).unwrap();
        std::fs::create_dir_all(&old_bin).unwrap();

        let write_exe = |path: &Path, body: &str| {
            std::fs::write(path, body).unwrap();
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).unwrap();
        };

        write_exe(&new_bin.join("node"), "#!/bin/sh\necho 2.3.4\n");
        write_exe(
            &old_bin.join("node"),
            "#!/bin/sh\necho old-node >&2\nexit 1\n",
        );
        write_exe(&old_bin.join("claude"), "#!/bin/sh\nexec node --version\n");

        // 保留继承的 PATH 末尾，避免并发运行的其它测试找不到 sh 等系统命令。
        let joined_path =
            std::env::join_paths([new_bin.clone(), old_bin.clone()].into_iter().chain(
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
            ))
            .unwrap();
        let _env = crate::test_support::EnvVars::new()
            .set("PATH", joined_path)
            .set("HOME", dir.path())
            .set("SHELL", "/bin/sh");
        invalidate_tool_probe_caches();

        let (probe, located) = try_get_version("claude");
        invalidate_tool_probe_caches();

        assert_eq!(
            located.as_ref().map(|entry| entry.launcher.as_path()),
            Some(old_bin.join("claude").as_path())
        );
        match probe {
            ShellProbe::Found(version) => assert_eq!(version, "2.3.4"),
            ShellProbe::FoundButFailed(err) => {
                panic!("expected Found(2.3.4), got FoundButFailed({err})")
            }
            ShellProbe::NotFound(err) => panic!("expected Found(2.3.4), got NotFound({err})"),
            ShellProbe::Failed(err) => panic!("expected Found(2.3.4), got Failed({err})"),
        }
    }

    #[test]
    fn shell_command_missing_and_version_sentinel() {
        for msg in [
            "bash: line 1: claude: command not found",
            "zsh:1: command not found: claude",
            "sh: 1: claude: not found",
            "fish: Unknown command: claude",
        ] {
            assert!(is_shell_command_missing(msg, "claude"), "{msg}");
        }
        assert!(!is_shell_command_missing(
            "Error: Cannot find module 'x'\nmodule not found",
            "claude"
        ));
        assert!(!is_shell_command_missing("config file not found", "claude"));

        assert_eq!(
            version_probe_payload("claude"),
            "echo __CCSWITCH_VERSION__; echo __CCSWITCH_VERSION__ >&2; claude --version"
        );
        let motd = "Welcome to Ubuntu 24.04.4 LTS\n__CCSWITCH_VERSION__\n2.1.270 (Claude Code)";
        assert_eq!(after_version_sentinel(motd), "2.1.270 (Claude Code)");
        assert_eq!(
            after_version_sentinel("__CCSWITCH_VERSION__\nwarn\n__CCSWITCH_VERSION__\n1.2.3"),
            "1.2.3"
        );
        assert_eq!(
            after_version_sentinel(
                "\x1b]1337;RemoteHost=u@198.51.100.23\x07__CCSWITCH_VERSION__\n0.154.0"
            ),
            "0.154.0"
        );
        assert_eq!(after_version_sentinel("__CCSWITCH_VERSION__\n"), "");
        assert_eq!(
            after_version_sentinel("sh: 1: bad: not found"),
            "sh: 1: bad: not found"
        );
    }

    #[cfg(unix)]
    #[test]
    fn wsl_display_version_payload_isolates_both_startup_streams() {
        for stream in ["", " >&2"] {
            let payload = version_probe_payload("opencode");
            let script = format!("printf '22.14.0'; printf '20.1.0' >&2; opencode() {{ printf '2.3.2\\n'{stream}; }}; {payload}");
            let output = std::process::Command::new("sh")
                .args(["-c", &script])
                .output()
                .unwrap();
            assert!(output.status.success());
            let stdout = decode_command_output(&output.stdout);
            let stderr = decode_command_output(&output.stderr);
            assert_eq!(
                parse_tool_version_output(
                    "opencode",
                    after_version_sentinel(&stdout),
                    after_version_sentinel(&stderr)
                )
                .as_deref(),
                Some("2.3.2")
            );
        }
        assert!(
            parse_tool_version_output("opencode", "opencode ２.３.２-beta.1\n2.3.2", "").is_none()
        );
        assert_eq!(
            parse_tool_version_output("opencode", "opencode 2.3.2-beta.1   (OpenCode)", "")
                .as_deref(),
            Some("2.3.2-beta.1")
        );
        for (output, version) in [
            ("opencode 2.3.2+linux-x64  (OpenCode)", "2.3.2+linux-x64"),
            ("opencode 2.3.2-beta.1\t(OpenCode)", "2.3.2-beta.1"),
            ("opencode 2.3.2-beta.1\u{a0}(OpenCode)", "2.3.2-beta.1"),
        ] {
            assert_eq!(
                parse_tool_version_output("opencode", output, "").as_deref(),
                Some(version)
            );
        }
        for diagnostic in ["22.14.0 (Node.js)", "22.14.123 (Node.js)"] {
            assert_eq!(
                parse_tool_version_output("opencode", "2.3.2", diagnostic).as_deref(),
                Some("2.3.2")
            );
        }
        for invalid in [
            "2.3.2-beta.１",
            "2.3.2-beta.é",
            "2.3.2+build.１",
            "2.3.2–beta.1",
            "2.3.2-beta.\u{a0}1",
            "2.3.2\u{a0}-beta.1",
            "2.3.2\u{a0}+linux-x64",
        ] {
            assert!(parse_tool_version_output(
                "opencode",
                &format!("opencode {invalid}\n2.3.2"),
                ""
            )
            .is_none());
        }
    }

    #[test]
    fn version_extraction_and_semver_comparison() {
        use std::cmp::Ordering;

        assert_eq!(extract_version("claude 1.0.20"), "1.0.20");
        assert_eq!(extract_version("v2.3.4-beta.1"), "2.3.4-beta.1");
        assert_eq!(
            extract_version("Hermes Agent v0.22.1+238.g8211bb9 (2026.9.24) · upstream 8211bb96"),
            "0.22.1+238.g8211bb9"
        );
        assert_eq!(extract_version("no version here"), "no version here");

        // Dev builds with git/canary local metadata are incomparable; standard build metadata is ignored.
        assert!(parse_semver("0.22.1+238.g8211bb9").is_none());
        assert!(parse_semver("0.22.1+canary.20261015T070051Z").is_none());
        assert!(compare_semver("0.22.2", "0.22.1+238.g8211bb9").is_none());
        assert_eq!(
            compare_semver("1.0.1", "1.0.0+linux.1"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_semver("2.1.156-beta.1", "2.1.156"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_semver("0.45.0-nightly.1", "0.44.1"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_semver("0.1.2505172116", "0.135.0"),
            Some(Ordering::Less)
        );
        assert_eq!(compare_semver("false", "1.0.0"), None);
    }

    #[test]
    fn step_version_parsing_and_smallstep_disambiguation() {
        assert!(!version_probe_payload("step").contains('\''));
        assert_eq!(
            (extract_version("0.1.0"), extract_version("step-v0.4.2")),
            ("0.1.0".into(), "0.4.2".into())
        );
        assert!(is_foreign_tool_version_output(
            "step",
            "Smallstep CLI/0.27.4 (darwin/arm64)\nRelease Date: 2024-09-12T17:58:23Z"
        ));
        assert!(!is_foreign_tool_version_output("step", "0.4.2"));
        assert!(!is_foreign_tool_version_output("step", "step-v0.4.2"));
        assert!(!is_foreign_tool_version_output(
            "claude",
            "Smallstep CLI/0.27.4"
        ));
        for (v, exp) in [
            ("0.4.2", Some("0.4.2")),
            ("v0.4.2", Some("0.4.2")),
            ("step-v0.4.2", Some("0.4.2")),
            ("refs/tags/step-v0.4.2", Some("0.4.2")),
            ("2026.1.1", None),
        ] {
            let p = serde_json::json!({ "version": v });
            assert_eq!(step_release_version_from_json(&p).as_deref(), exp, "{v}");
        }
        assert_eq!(step_release_version_from_json(&serde_json::json!({})), None);
    }

    #[test]
    fn github_release_version_extracts_semver_and_rejects_calendar_or_errors() {
        for (payload, expected) in [
            (
                serde_json::json!({ "name": "Hermes Agent v0.20.4 (2026.8.18)", "tag_name": "v2026.8.18" }),
                Some("0.20.4"),
            ),
            (
                serde_json::json!({ "name": "Hermes Agent v0.21.0 (v2026.8.31)", "tag_name": "v2026.8.31" }),
                Some("0.21.0"),
            ),
            (
                serde_json::json!({ "name": "August refresh", "tag_name": "v1.18.18" }),
                Some("1.18.18"),
            ),
            (serde_json::json!({ "tag_name": "v1.2.3" }), Some("1.2.3")),
            (
                serde_json::json!({ "name": "Hermes Agent (2026.8.31)", "tag_name": "v2026.8.31" }),
                None,
            ),
            (serde_json::json!({ "tag_name": "v2026.8.16.2" }), None),
            (
                serde_json::json!({ "message": "API rate limit exceeded for 1.2.3.4." }),
                None,
            ),
            (serde_json::json!({}), None),
        ] {
            assert_eq!(
                github_release_version_from_json(&payload).as_deref(),
                expected,
                "{payload}"
            );
        }
    }

    #[test]
    fn drop_latest_behind_local_hides_stale_fallback() {
        let pypi = || Some("0.19.0".to_string());
        assert_eq!(drop_latest_behind_local(pypi(), Some("0.21.0")), None);
        assert_eq!(
            drop_latest_behind_local(pypi(), Some("0.19.0")).as_deref(),
            Some("0.19.0")
        );
        assert_eq!(
            drop_latest_behind_local(pypi(), Some("0.18.2")).as_deref(),
            Some("0.19.0")
        );
        assert_eq!(
            drop_latest_behind_local(pypi(), None).as_deref(),
            Some("0.19.0")
        );
        assert_eq!(
            drop_latest_behind_local(pypi(), Some("unknown")).as_deref(),
            Some("0.19.0")
        );
    }

    #[test]
    fn claude_latest_follows_stable_channel() {
        use serde_json::json;
        let tags = json!({ "latest": "2.1.259", "stable": "2.1.236", "next": "2.1.260" });
        let map = tags.as_object().unwrap();
        assert_eq!(
            pick_claude_latest_version(map, Some("stable"), Some("2.1.236")),
            Some("2.1.236".to_string())
        );
        assert_eq!(
            pick_claude_latest_version(map, None, Some("2.1.236")),
            Some("2.1.259".to_string())
        );
        assert_eq!(
            pick_claude_latest_version(map, Some("latest"), Some("2.1.236")),
            Some("2.1.259".to_string())
        );
        // 没有 stable tag 时回到原规则
        let no_stable = json!({ "latest": "2.1.259" });
        assert_eq!(
            pick_claude_latest_version(no_stable.as_object().unwrap(), Some("stable"), None),
            Some("2.1.259".to_string())
        );
    }

    #[test]
    fn claude_release_channel_only_accepts_supported_tags() {
        assert_eq!(claude_release_channel(Some("stable")), "stable");
        assert_eq!(claude_release_channel(Some("latest")), "latest");
        assert_eq!(claude_release_channel(None), "latest");
        assert_eq!(claude_release_channel(Some("../other")), "latest");
    }

    #[test]
    fn pick_latest_version_respects_prerelease_channels_and_filters_dirty_tags() {
        let tags = serde_json::json!({
            "latest": "2.1.154",
            "next": "2.1.156",
            "stable": "2.1.145"
        });
        let map = tags.as_object().unwrap();
        assert_eq!(
            pick_latest_version(map, &["next"], Some("2.1.156")).as_deref(),
            Some("2.1.156")
        );
        assert_eq!(
            pick_latest_version(map, &["next"], Some("2.1.154")).as_deref(),
            Some("2.1.154")
        );
        assert_eq!(
            pick_latest_version(map, &["next"], Some("2.1.145")).as_deref(),
            Some("2.1.154")
        );
        assert_eq!(
            pick_latest_version(map, &[], Some("2.1.156")).as_deref(),
            Some("2.1.154")
        );
        assert_eq!(
            pick_latest_version(map, &["next"], None).as_deref(),
            Some("2.1.154")
        );

        let dirty = serde_json::json!({ "latest": "0.135.0", "beta": "0.1.2505172116" });
        assert_eq!(
            pick_latest_version(dirty.as_object().unwrap(), &["beta"], Some("0.200.0")).as_deref(),
            Some("0.135.0")
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn scan_cli_version_reports_present_but_silent_executable_as_broken() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temp dir should be created");
        let make_dir = |name: &str, script: Option<&str>| {
            let dir = root.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let tool = dir.join("kimi");
            match script {
                Some(body) => {
                    std::fs::write(&tool, format!("#!/bin/sh\n{body}\n")).unwrap();
                    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755))
                        .unwrap();
                }
                None => std::fs::write(&tool, "").unwrap(),
            }
            dir
        };
        let silent = make_dir("silent", Some("exit 0"));
        let silent_failure = make_dir("silent-failure", Some("exit 3"));
        let not_executable = make_dir("not-executable", None);
        let loud_failure = make_dir("loud-failure", Some("echo boom >&2\nexit 1"));
        let working = make_dir("working", Some("echo 'kimi 1.2.3'"));
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let same_name_dir = root.path().join("same-name-dir");
        std::fs::create_dir_all(same_name_dir.join("kimi")).unwrap();

        let scan = |dirs: &[PathBuf]| scan_cli_version_in("kimi", &ToolSearchPaths::shared(dirs));
        let broken_detail = |paths: &[PathBuf]| match scan(paths) {
            ShellProbe::FoundButFailed(detail) => detail,
            ShellProbe::Found(v) => panic!("expected broken, got version {v}"),
            ShellProbe::NotFound(e) => panic!("expected broken, got not found: {e}"),
            ShellProbe::Failed(e) => panic!("expected broken, got probe failure: {e}"),
        };

        assert!(broken_detail(std::slice::from_ref(&silent)).contains("printed nothing"));
        assert!(broken_detail(std::slice::from_ref(&silent_failure))
            .contains("exited with code 3 and printed nothing"));
        assert!(
            broken_detail(std::slice::from_ref(&not_executable)).starts_with("failed to launch")
        );
        assert_eq!(broken_detail(&[silent.clone(), loud_failure]), "boom");
        // A failed manager path must not hide a working copy later in the search.
        let inaccessible = PathBuf::from("inaccessible\0directory");
        assert!(matches!(
            scan(&[inaccessible, silent, working]),
            ShellProbe::Found(v) if v == "1.2.3"
        ));
        assert!(matches!(
            scan(&[empty, same_name_dir]),
            ShellProbe::NotFound(_)
        ));
    }

    #[test]
    fn qoder_native_installs_and_fallback_version_packages_resolve_without_gaps() {
        let qoder = PathBuf::from("/Users/me/.qoder/bin/qodercli/qodercli");
        let qodercn = PathBuf::from("/Users/me/.qoder-cn/bin/qoderclicn/qoderclicn");
        let npm_qoder = PathBuf::from("/opt/homebrew/bin/qodercli");

        assert!(is_native_npm_installer("qoder", &qoder, &qoder));
        assert!(is_native_npm_installer("qodercn", &qodercn, &qodercn));
        assert!(!is_native_npm_installer("qoder", &npm_qoder, &npm_qoder));

        assert_eq!(
            npm_package_for_version("qoder", Some("1.0.0")),
            Some("@qoder-ai/qodercli")
        );
        assert_eq!(
            npm_package_for_version("qodercn", Some("1.0.0")),
            Some("@qodercn-ai/qoderclicn")
        );

        // Unrecognized / Scoop / Bun / pnpm channels fall back to the version-appropriate npm package.
        assert_eq!(
            fallback_npm_package("opencode", Some("2.1.0")),
            Some(OPENCODE_V2_NPM_PACKAGE)
        );
        assert_eq!(
            fallback_npm_package("opencode", Some("1.2.3")),
            Some("opencode-ai")
        );
        assert_eq!(
            fallback_npm_package("claude", Some("2.0.0")),
            Some("@anthropic-ai/claude-code")
        );
        assert_eq!(
            fallback_npm_package("codex", Some("0.100.0")),
            Some("@openai/codex")
        );
        assert_eq!(fallback_npm_package("hermes", Some("0.20.0")), None);
        assert_eq!(fallback_npm_package("agy", Some("1.0.0")), None);
        assert_eq!(fallback_npm_package("unknown-tool", Some("1.0.0")), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn standard_curl_install_matches_windows_native_claude_versions_dir() {
        let versions_dir = crate::config::get_home_dir().join(".local/share/claude/versions");
        if versions_dir.exists() {
            if let Ok(canon) = versions_dir.canonicalize() {
                assert!(is_standard_curl_install("claude", &canon.join("2.1.0")));
            }
        }
        let sandbox = tempfile::tempdir().unwrap();
        let fake = sandbox.path().join("claude.exe");
        std::fs::write(&fake, b"").unwrap();
        assert!(!is_standard_curl_install("claude", &fake));
    }

    #[test]
    fn macos_codex_desktop_fallback_only_runs_when_standalone_cli_is_absent() {
        assert!(should_fallback_to_macos_codex_desktop("codex", None, false));
        assert!(!should_fallback_to_macos_codex_desktop(
            "codex",
            Some("0.98.0"),
            false
        ));
        assert!(!should_fallback_to_macos_codex_desktop("codex", None, true));
        assert!(!should_fallback_to_macos_codex_desktop(
            "claude", None, false
        ));
    }

    #[test]
    fn copilot_prerelease_version_strips_trailing_dot_and_checks_prerelease_releases() {
        assert_eq!(
            extract_version(
                "GitHub Copilot CLI 1.0.128-2.\nRun 'copilot update' to check for updates."
            ),
            "1.0.128-2"
        );
        assert_eq!(extract_version("GitHub Copilot CLI 1.0.128."), "1.0.128");
        assert!(parse_semver("1.0.128-2.").is_none());
        assert!(version_is_prerelease("1.0.128-2"));
        assert!(matches!(
            compare_semver("1.0.129-1", "1.0.128-2"),
            Some(std::cmp::Ordering::Greater)
        ));

        let releases = vec![
            serde_json::json!({"name":"1.0.129-1","prerelease":true,"tag_name":"v1.0.129-1"}),
            serde_json::json!({"name":"1.0.129-0","prerelease":true,"tag_name":"v1.0.129-0"}),
            serde_json::json!({"name":"1.0.128","prerelease":false,"tag_name":"v1.0.128"}),
            serde_json::json!({"name":"1.0.128-2","prerelease":true,"tag_name":"v1.0.128-2"}),
        ];
        assert_eq!(
            copilot_github_release_version(&releases, Some("1.0.127")).as_deref(),
            Some("1.0.128")
        );
        assert_eq!(
            copilot_github_release_version(&releases, Some("1.0.128-2")).as_deref(),
            Some("1.0.129-1")
        );
    }

    #[test]
    #[serial_test::serial]
    fn installation_supports_update_check_follows_verified_ownership() {
        let temp = tempfile::tempdir().unwrap();
        let home = crate::test_support::TempUserHome::new();

        // External unmanaged package managers only check for updates when documented
        // on the current platform (to surface the manual Update Guide button), and stay
        // skipped when undocumented.
        let platform = current_install_platform();
        for (tool, rel, version, source) in [
            (
                "claude",
                "Microsoft/WinGet/Links/claude.exe",
                "1.0.0",
                "winget",
            ),
            (
                "opencode",
                "Microsoft/WinGet/Links/opencode.exe",
                "2.4.0",
                "winget",
            ),
            (
                "mcode",
                "Microsoft/WinGet/Links/mcode.exe",
                "1.0.0",
                "winget",
            ),
            ("opencode", "chocolatey/bin/opencode.exe", "2.4.0", "choco"),
            ("claude", "chocolatey/bin/claude.exe", "1.0.0", "choco"),
            ("hermes", ".nix-profile/bin/hermes", "1.0.0", "nix"),
            (
                "opencode",
                ".local/share/mise/installs/opencode/2.4.0/bin/opencode",
                "2.4.0",
                "mise",
            ),
            (
                "claude",
                ".local/share/mise/installs/claude/2.0.0/bin/claude",
                "2.0.0",
                "mise",
            ),
        ] {
            let p = temp.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"MZ\x90\x00").unwrap();
            let expected = tool_documents_install_channel(tool, source, platform);
            assert_eq!(
                installation_supports_update_check(tool, &p, &p, Some(version)),
                expected,
                "unexpected update check support for {tool}@{version} via {source} on {platform}"
            );
        }

        // A relative opt/local/bin path is not an active MacPorts /opt/local prefix.
        let fake_macports = temp.path().join("opt/local/bin/gemini");
        std::fs::create_dir_all(fake_macports.parent().unwrap()).unwrap();
        std::fs::write(&fake_macports, b"MZ\x90\x00").unwrap();
        assert!(!installation_supports_update_check(
            "gemini",
            &fake_macports,
            &fake_macports,
            Some("1.0.0")
        ));

        // Unrecognized system binary / custom script & local node_modules/.bin
        let custom = temp.path().join("custom/tools/gemini");
        std::fs::create_dir_all(custom.parent().unwrap()).unwrap();
        std::fs::write(&custom, "#!/bin/sh\n").unwrap();
        assert!(!installation_supports_update_check(
            "gemini",
            &custom,
            &custom,
            Some("0.13.0")
        ));

        let local_bin = temp.path().join("proj/node_modules/.bin/copilot");
        std::fs::create_dir_all(local_bin.parent().unwrap()).unwrap();
        std::fs::write(&local_bin, "#!/bin/sh\n").unwrap();
        assert!(!installation_supports_update_check(
            "copilot",
            &local_bin,
            &local_bin,
            Some("1.0.0")
        ));

        // Bun owns this copy even though the install catalog does not list Bun for mcode
        let bun_root = home.path().join(".bun");
        let bun_bin = bun_root.join("bin");
        let bun_global = bun_root.join("install/global");
        std::fs::create_dir_all(&bun_bin).unwrap();
        std::fs::create_dir_all(bun_global.join("node_modules/@minimax-ai/code")).unwrap();
        std::fs::write(
            bun_bin.join(if cfg!(windows) { "bun.exe" } else { "bun" }),
            b"MZ\x90\x00",
        )
        .unwrap();
        let mcode_bun = bun_bin.join(if cfg!(windows) { "mcode.exe" } else { "mcode" });
        let mcode_bun_real = bun_global.join("node_modules/@minimax-ai/code/cli.js");
        std::fs::write(&mcode_bun, b"MZ\x90\x00").unwrap();
        std::fs::write(&mcode_bun_real, "").unwrap();
        std::fs::write(
            bun_global.join("node_modules/@minimax-ai/code/package.json"),
            r#"{"name":"@minimax-ai/code","version":"1.0.0","bin":{"mcode":"cli.js"}}"#,
        )
        .unwrap();
        std::fs::write(
            bun_global.join("package.json"),
            r#"{"dependencies":{"@minimax-ai/code":"1.0.0"}}"#,
        )
        .unwrap();
        assert!(installation_supports_update_check(
            "mcode",
            &mcode_bun,
            &mcode_bun_real.canonicalize().unwrap(),
            Some("1.0.0")
        ));

        // Custom npm prefix for documented tool (copilot) with sibling npm
        let npm_prefix = temp.path().join("custom-npm");
        let (npm_bin, npm_modules, npm_cmd) = if cfg!(windows) {
            (
                npm_prefix.clone(),
                npm_prefix.join("node_modules/@github/copilot"),
                npm_prefix.join("npm.cmd"),
            )
        } else {
            (
                npm_prefix.join("bin"),
                npm_prefix.join("lib/node_modules/@github/copilot"),
                npm_prefix.join("bin/npm"),
            )
        };
        std::fs::create_dir_all(&npm_bin).unwrap();
        std::fs::create_dir_all(&npm_modules).unwrap();
        std::fs::write(&npm_cmd, "").unwrap();
        let copilot_launcher = npm_bin.join(if cfg!(windows) {
            "copilot.cmd"
        } else {
            "copilot"
        });
        let copilot_real = npm_modules.join("index.js");
        std::fs::write(&copilot_real, "// copilot").unwrap();
        std::fs::write(
            &copilot_launcher,
            "@echo off\r\n\"%~dp0\\node_modules\\@github\\copilot\\index.js\" %*\r\n",
        )
        .unwrap();
        std::fs::write(
            npm_modules.join("package.json"),
            r#"{"name":"@github/copilot","version":"1.0.0"}"#,
        )
        .unwrap();
        assert!(installation_supports_update_check(
            "copilot",
            &copilot_launcher,
            &npm_modules.canonicalize().unwrap().join("index.js"),
            Some("1.0.0")
        ));

        // Official documented hermes script installation
        let hermes = home
            .path()
            .join(".hermes/hermes-agent/venv")
            .join(if cfg!(windows) {
                "Scripts/hermes.exe"
            } else {
                "bin/hermes"
            });
        std::fs::create_dir_all(hermes.parent().unwrap()).unwrap();
        std::fs::write(&hermes, "hermes").unwrap();
        assert!(installation_supports_update_check(
            "hermes",
            &hermes,
            &hermes,
            Some("0.20.0")
        ));

        #[cfg(target_os = "windows")]
        {
            // Hermes' default Windows location; `venv/Scripts` must not read as pip
            let hermes = temp
                .path()
                .join("AppData/Local/hermes/hermes-agent/venv/Scripts/hermes.exe");
            std::fs::create_dir_all(hermes.parent().unwrap()).unwrap();
            std::fs::write(&hermes, b"MZ\x90\x00").unwrap();
            assert!(installation_supports_update_check(
                "hermes",
                &hermes,
                &hermes,
                Some("1.0.0")
            ));

            // An opencode.exe in an arbitrary directory has no known owner
            let custom_oc = temp.path().join("custom/opencode.exe");
            std::fs::create_dir_all(custom_oc.parent().unwrap()).unwrap();
            std::fs::write(&custom_oc, b"MZ\x90\x00").unwrap();
            assert!(!installation_supports_update_check(
                "opencode",
                &custom_oc,
                &custom_oc,
                Some("2.3.1")
            ));

            // Scoop owns both, whether or not the install catalog lists it
            let shims = temp.path().join("scoop/shims");
            std::fs::create_dir_all(&shims).unwrap();
            std::fs::write(shims.join("scoop.cmd"), "").unwrap();

            let claude_scoop = shims.join("claude.exe");
            std::fs::write(&claude_scoop, b"MZ\x90\x00").unwrap();
            std::fs::write(
                shims.join("claude.shim"),
                "path = C:\\Users\\me\\scoop\\apps\\claude-code\\current\\claude.exe\n",
            )
            .unwrap();
            assert!(installation_supports_update_check(
                "claude",
                &claude_scoop,
                &claude_scoop,
                Some("2.1.0")
            ));

            let omp_scoop = shims.join("omp.exe");
            std::fs::write(&omp_scoop, b"MZ\x90\x00").unwrap();
            std::fs::write(
                shims.join("omp.shim"),
                "path = C:\\Users\\me\\scoop\\apps\\oh-my-pi\\current\\omp.exe\n",
            )
            .unwrap();
            assert!(installation_supports_update_check(
                "omp",
                &omp_scoop,
                &omp_scoop,
                Some("14.0.0")
            ));

            // Verified Windows Copilot per-user MSI supports update checks (to surface Update Guide),
            // while an unrecognized custom copilot.exe stays skipped.
            let local_root = temp.path().join("localappdata");
            let _env = crate::test_support::EnvVars::new().set("LOCALAPPDATA", &local_root);
            let msi = local_root.join("GitHubCopilotCLI").join("copilot.exe");
            std::fs::create_dir_all(msi.parent().unwrap()).unwrap();
            std::fs::write(&msi, b"MZ\x90\x00").unwrap();
            assert!(installation_supports_update_check(
                "copilot",
                &msi,
                &msi.canonicalize().unwrap(),
                Some("1.0.128-2")
            ));

            let custom_copilot = temp.path().join("custom/copilot.exe");
            std::fs::create_dir_all(custom_copilot.parent().unwrap()).unwrap();
            std::fs::write(&custom_copilot, b"MZ\x90\x00").unwrap();
            assert!(!installation_supports_update_check(
                "copilot",
                &custom_copilot,
                &custom_copilot,
                Some("1.0.100")
            ));
        }

        // OpenCode Desktop bundled CLI sidecar must never trigger remote update checks.
        let opencode_desktop_dir = temp.path().join("Programs/@opencode-aidesktop");
        let opencode_sidecar = opencode_desktop_dir.join("resources/opencode-cli.exe");
        std::fs::create_dir_all(opencode_sidecar.parent().unwrap()).unwrap();
        std::fs::write(opencode_desktop_dir.join("OpenCode.exe"), b"MZ\x90\x00").unwrap();
        std::fs::write(&opencode_sidecar, b"MZ\x90\x00").unwrap();
        assert!(!installation_supports_update_check(
            "opencode",
            &opencode_sidecar,
            &opencode_sidecar,
            Some("2.5.1")
        ));

        let opencode_v26_dir = temp.path().join("Programs/ai.opencode.desktop");
        let opencode_v26_sidecar = opencode_v26_dir.join("opencode-cli.exe");
        std::fs::create_dir_all(&opencode_v26_dir).unwrap();
        std::fs::write(opencode_v26_dir.join("opencode-desktop.exe"), b"MZ\x90\x00").unwrap();
        std::fs::write(&opencode_v26_sidecar, b"MZ\x90\x00").unwrap();
        assert!(!installation_supports_update_check(
            "opencode",
            &opencode_v26_sidecar,
            &opencode_v26_sidecar,
            Some("2.6.4")
        ));

        let opencode_mac_bundle = temp.path().join("OpenCode.app");
        let opencode_mac_sidecar = opencode_mac_bundle.join("Contents/Resources/opencode-cli");
        std::fs::create_dir_all(opencode_mac_sidecar.parent().unwrap()).unwrap();
        std::fs::write(opencode_mac_bundle.join("Contents/Info.plist"), "<plist/>").unwrap();
        std::fs::write(&opencode_mac_sidecar, b"#!/bin/sh\n").unwrap();
        assert!(!installation_supports_update_check(
            "opencode",
            &temp.path().join("usr/local/bin/opencode"),
            &opencode_mac_sidecar,
            Some("2.6.4")
        ));

        let opencode_linux_prefix = temp.path().join("usr");
        let opencode_linux_sidecar = opencode_linux_prefix.join("share/opencode/opencode-cli");
        std::fs::create_dir_all(opencode_linux_prefix.join("bin")).unwrap();
        std::fs::create_dir_all(opencode_linux_sidecar.parent().unwrap()).unwrap();
        std::fs::write(opencode_linux_prefix.join("bin/opencode"), b"").unwrap();
        std::fs::write(&opencode_linux_sidecar, b"").unwrap();
        assert!(!installation_supports_update_check(
            "opencode",
            &opencode_linux_sidecar,
            &opencode_linux_sidecar,
            Some("2.6.4")
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn hedge_with_fallback_prefers_fast_primary_without_calling_fallback() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let fallback_called = AtomicBool::new(false);
        let result = hedge_with_fallback(
            async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                Some("2.1.352".to_string())
            },
            || {
                fallback_called.store(true, Ordering::SeqCst);
                async { Some("2.1.350".to_string()) }
            },
            Duration::from_secs(2),
            Duration::from_secs(15),
        )
        .await;

        assert_eq!(result.as_deref(), Some("2.1.352"));
        assert!(!fallback_called.load(Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn hedge_with_fallback_immediately_falls_back_when_primary_fails_fast() {
        use std::time::Duration;

        let start = tokio::time::Instant::now();
        let result = hedge_with_fallback(
            async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                None
            },
            || async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Some("2.1.352".to_string())
            },
            Duration::from_secs(2),
            Duration::from_secs(15),
        )
        .await;

        assert_eq!(result.as_deref(), Some("2.1.352"));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn hedge_with_fallback_returns_fallback_when_primary_stalls() {
        use std::time::Duration;

        let start = tokio::time::Instant::now();
        let result = hedge_with_fallback(
            async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Some("2.1.352".to_string())
            },
            || async {
                tokio::time::sleep(Duration::from_millis(900)).await;
                Some("2.1.352".to_string())
            },
            Duration::from_secs(2),
            Duration::from_secs(15),
        )
        .await;

        assert_eq!(result.as_deref(), Some("2.1.352"));
        assert_eq!(start.elapsed(), Duration::from_millis(2900));
    }

    #[tokio::test(start_paused = true)]
    async fn hedge_with_fallback_waits_for_slow_primary_if_fallback_fails() {
        use std::time::Duration;

        let result = hedge_with_fallback(
            async {
                tokio::time::sleep(Duration::from_secs(4)).await;
                Some("2.1.352".to_string())
            },
            || async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                None
            },
            Duration::from_secs(2),
            Duration::from_secs(15),
        )
        .await;

        assert_eq!(result.as_deref(), Some("2.1.352"));
    }

    #[tokio::test(start_paused = true)]
    async fn hedge_with_fallback_caps_total_time_when_both_stall() {
        use std::time::Duration;

        let start = tokio::time::Instant::now();
        let result = hedge_with_fallback(
            async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Some("2.1.352".to_string())
            },
            || async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Some("2.1.350".to_string())
            },
            Duration::from_secs(2),
            Duration::from_secs(15),
        )
        .await;

        assert_eq!(result, None);
        assert_eq!(start.elapsed(), Duration::from_secs(15));
    }

    #[test]
    fn claude_native_npm_fallback_matches_official_channel() {
        let tags = serde_json::json!({
            "latest": "2.1.352",
            "stable": "2.1.345",
            "next": "2.1.360"
        });
        let map = tags.as_object().unwrap();
        assert_eq!(
            claude_native_npm_fallback_version(map, None).as_deref(),
            Some("2.1.352")
        );
        assert_eq!(
            claude_native_npm_fallback_version(map, Some("latest")).as_deref(),
            Some("2.1.352")
        );
        assert_eq!(
            claude_native_npm_fallback_version(map, Some("stable")).as_deref(),
            Some("2.1.345")
        );
        assert_eq!(
            claude_native_npm_fallback_version(map, Some("next")).as_deref(),
            Some("2.1.352")
        );

        let no_stable = serde_json::json!({ "latest": "2.1.352" });
        assert_eq!(
            claude_native_npm_fallback_version(no_stable.as_object().unwrap(), Some("stable")),
            None
        );

        let bad_tag = serde_json::json!({ "latest": "2026.12.18" });
        assert_eq!(
            claude_native_npm_fallback_version(bad_tag.as_object().unwrap(), None),
            None
        );
    }

    #[tokio::test(start_paused = true)]
    async fn race_first_some_returns_first_non_none_result() {
        use std::time::Duration;

        let res = race_first_some(
            async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                None
            },
            async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Some("0.178.0".to_string())
            },
        )
        .await;
        assert_eq!(res.as_deref(), Some("0.178.0"));

        let fast_second = race_first_some(
            async {
                tokio::time::sleep(Duration::from_secs(10)).await;
                Some("0.177.0".to_string())
            },
            async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                Some("0.178.0".to_string())
            },
        )
        .await;
        assert_eq!(fast_second.as_deref(), Some("0.178.0"));

        let both_none = race_first_some(async { None }, async { None }).await;
        assert_eq!(both_none, None);
    }

    #[test]
    fn stable_npm_latest_and_copilot_native_fallback_match_release_channels() {
        let stable = serde_json::json!({ "latest": "0.178.0", "beta": "0.179.0-beta.1" });
        assert_eq!(
            stable_npm_latest_from_dist_tags(stable.as_object().unwrap()).as_deref(),
            Some("0.178.0")
        );

        let prerelease_only = serde_json::json!({ "latest": "0.3.0-rc.3" });
        assert_eq!(
            stable_npm_latest_from_dist_tags(prerelease_only.as_object().unwrap()),
            None
        );

        let calendar = serde_json::json!({ "latest": "2026.12.14" });
        assert_eq!(
            stable_npm_latest_from_dist_tags(calendar.as_object().unwrap()),
            None
        );

        let copilot_tags = serde_json::json!({
            "latest": "1.0.128",
            "prerelease": "1.0.129-2",
            "unstable": "1.0.130-1.unstable"
        });
        let map = copilot_tags.as_object().unwrap();
        assert_eq!(
            copilot_native_npm_fallback_version(map, Some("1.0.127")).as_deref(),
            Some("1.0.128")
        );
        assert_eq!(
            copilot_native_npm_fallback_version(map, None).as_deref(),
            Some("1.0.128")
        );
        assert_eq!(
            copilot_native_npm_fallback_version(map, Some("1.0.128-2")).as_deref(),
            Some("1.0.129-2")
        );

        let newer_stable = serde_json::json!({
            "latest": "1.0.130",
            "prerelease": "1.0.129-2"
        });
        assert_eq!(
            copilot_native_npm_fallback_version(
                newer_stable.as_object().unwrap(),
                Some("1.0.129-1")
            )
            .as_deref(),
            Some("1.0.130")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn prefer_primary_with_late_fallback_never_preempts_slow_primary() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        // Fast primary (< 2s) skips fallback completely.
        let fallback_called = AtomicBool::new(false);
        let fast = prefer_primary_with_late_fallback(
            async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Some("2.6.1".to_string())
            },
            || {
                fallback_called.store(true, Ordering::SeqCst);
                async { Some("2.7.0".to_string()) }
            },
            LATEST_PROBE_HEDGE_DELAY,
            LATEST_PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(fast.as_deref(), Some("2.6.1"));
        assert!(!fallback_called.load(Ordering::SeqCst));

        // Slow primary (12s, within 15s total budget) still wins even though fallback finishes at 2.2s.
        let start = tokio::time::Instant::now();
        let slow_primary = prefer_primary_with_late_fallback(
            async {
                tokio::time::sleep(Duration::from_secs(12)).await;
                Some("1.0.6".to_string())
            },
            || async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Some("0.19.0".to_string())
            },
            LATEST_PROBE_HEDGE_DELAY,
            LATEST_PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(slow_primary.as_deref(), Some("1.0.6"));
        assert_eq!(start.elapsed(), Duration::from_secs(12));

        // Fast failure immediately falls back.
        let start = tokio::time::Instant::now();
        let fast_fail = prefer_primary_with_late_fallback(
            async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                None
            },
            || async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Some("2.6.1".to_string())
            },
            LATEST_PROBE_HEDGE_DELAY,
            LATEST_PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(fast_fail.as_deref(), Some("2.6.1"));
        assert_eq!(start.elapsed(), Duration::from_millis(300));

        // Primary stalled beyond 15s still gets a slow fallback (> 5s, e.g. 8s) because
        // background prefetch starts at 2s (finishing at 10s, well within the 15s budget).
        let start = tokio::time::Instant::now();
        let stalled_primary = prefer_primary_with_late_fallback(
            async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Some("1.0.6".to_string())
            },
            || async {
                tokio::time::sleep(Duration::from_secs(8)).await;
                Some("2.6.1".to_string())
            },
            LATEST_PROBE_HEDGE_DELAY,
            LATEST_PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(stalled_primary.as_deref(), Some("2.6.1"));
        assert_eq!(start.elapsed(), Duration::from_secs(15));

        // Primary failing at 5s reuses the in-flight fallback started at 2s (finishing at 10s,
        // not 5s + 8s = 13s).
        let start = tokio::time::Instant::now();
        let late_fail = prefer_primary_with_late_fallback(
            async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                None
            },
            || async {
                tokio::time::sleep(Duration::from_secs(8)).await;
                Some("2.6.1".to_string())
            },
            LATEST_PROBE_HEDGE_DELAY,
            LATEST_PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(late_fail.as_deref(), Some("2.6.1"));
        assert_eq!(start.elapsed(), Duration::from_secs(10));

        // Both stalled beyond 15s return None at 15s.
        let start = tokio::time::Instant::now();
        let both_stalled = prefer_primary_with_late_fallback(
            async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Some("1.0.6".to_string())
            },
            || async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Some("0.19.0".to_string())
            },
            LATEST_PROBE_HEDGE_DELAY,
            LATEST_PROBE_TIMEOUT,
        )
        .await;
        assert_eq!(both_stalled, None);
        assert_eq!(start.elapsed(), Duration::from_secs(15));
    }

    #[test]
    fn grok_unified_version_detection() {
        assert!(is_grok_unified_version(Some("2.0.31")));
        assert!(!is_grok_unified_version(Some("1.0.122")));
        assert!(!is_grok_unified_version(None));

        let temp = tempfile::tempdir().unwrap();
        let grok_bin = temp.path().join(".grok").join("bin");
        std::fs::create_dir_all(&grok_bin).unwrap();
        let grok_exe = grok_bin.join("grok.exe");
        std::fs::write(&grok_exe, b"MZ\x90\x00legacy-1.0.122").unwrap();

        // Stock 1.x install without agent-host markers stays on legacy npm feed.
        assert!(!is_grok_unified_install(
            &grok_exe,
            &grok_exe,
            Some("1.0.122")
        ));
        assert!(!is_grok_unified_install(&grok_exe, &grok_exe, None));

        // 2.x version or agent-host download path uses unified feed.
        assert!(is_grok_unified_install(
            &grok_exe,
            &grok_exe,
            Some("2.0.31")
        ));
        let agent_host_dl = temp
            .path()
            .join(".grok")
            .join("downloads")
            .join("agent-host-2.0.31-macos-aarch64");
        assert!(is_grok_unified_install(
            &temp.path().join(".local/bin/grok"),
            &agent_host_dl,
            Some("1.0.122")
        ));
        assert!(is_grok_unified_install(
            &temp.path().join(".local/bin/grok"),
            &agent_host_dl,
            None
        ));

        // Sibling agent-host.version alone identifies unified install when entry info is absent.
        std::fs::write(grok_bin.join("agent-host.version"), "2.0.31\n").unwrap();
        assert!(is_grok_unified_install(&grok_exe, &grok_exe, None));

        // Coexisting sibling agent-host markers must not misroute a known 1.x entry.
        let agent_host_exe = grok_bin.join("agent-host.exe");
        std::fs::write(&agent_host_exe, b"MZ\x90\x00unified-2.0.31").unwrap();
        assert!(!is_grok_unified_install(
            &grok_exe,
            &grok_exe,
            Some("1.0.122")
        ));
        // Even without local version, non-matching bytes next to agent-host.exe stay on legacy.
        assert!(!is_grok_unified_install(&grok_exe, &grok_exe, None));
        // Legacy explicit target paths stay on legacy even with agent-host.version beside bin/grok.
        let legacy_dl = temp
            .path()
            .join(".grok")
            .join("downloads")
            .join("grok-macos-aarch64");
        assert!(!is_grok_unified_install(&grok_exe, &legacy_dl, None));
        assert!(!is_grok_unified_install(
            &grok_exe,
            &grok_bin.join("grok-1.0.122"),
            None
        ));

        // Matching bytes with sibling agent-host.exe identifies a unified Windows copy.
        std::fs::write(&grok_exe, b"MZ\x90\x00unified-2.0.31").unwrap();
        assert!(is_grok_unified_install(&grok_exe, &grok_exe, None));
    }
}
