use super::*;

#[cfg(target_os = "windows")]
#[test]
fn volta_extended_paths_reject_unpaired_surrogates_before_normalization() {
    use std::os::windows::ffi::OsStringExt;
    let mut units: Vec<u16> = r"\\?\C:\Volta\".encode_utf16().collect();
    units.push(0xd800);
    let invalid = PathBuf::from(std::ffi::OsString::from_wide(&units));
    let valid = Path::new(r"C:\Volta\bin\volta.exe");
    assert!(render_volta_update_command("@github/copilot", valid, &invalid).is_none());
    assert!(
        render_volta_update_command("@github/copilot", &invalid, Path::new(r"C:\Volta")).is_none()
    );
}

#[cfg(unix)]
#[test]
fn volta_non_unicode_paths_decline_automatic_updates() {
    use std::os::unix::ffi::OsStringExt;
    let invalid = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/volta-\xff".to_vec()));
    let valid = Path::new("/tmp/volta/bin/volta");
    assert!(render_volta_update_command("@github/copilot", valid, &invalid).is_none());
    assert!(
        render_volta_update_command("@github/copilot", &invalid, Path::new("/tmp/volta")).is_none()
    );
    assert!(
        render_volta_update_command("@github/copilot", valid, Path::new("/tmp/volta")).is_some()
    );
}

#[cfg(unix)]
#[test]
fn pi_shell_release_receipt_requires_matching_package_and_target() {
    let temp = tempfile::tempdir().unwrap();
    let agent = temp.path().join("custom-agent");
    let bin = agent.join("bin");
    let install = agent.join("install");
    let modules = install.join("releases/1.6.1/node_modules");
    let package = modules.join("@earendil-works/pi-coding-agent");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(package.join("dist")).unwrap();
    std::fs::create_dir_all(modules.join(".bin")).unwrap();
    let launcher = bin.join("pi");
    std::fs::write(&launcher, PI_RELEASE_SHELL_LAUNCHER).unwrap();
    std::fs::write(
        install.join("managed-install.json"),
        r#"{"kind":"pi-managed-install","schemaVersion":1,"layout":"releases-v1"}"#,
    )
    .unwrap();
    std::fs::write(install.join("current-version"), "1.6.1\n").unwrap();
    let manifest = package.join("package.json");
    std::fs::write(
        &manifest,
        r#"{"name":"@earendil-works/pi-coding-agent","version":"1.6.1"}"#,
    )
    .unwrap();
    let cli = package.join("dist/cli.js");
    std::fs::write(&cli, "fixture payload").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    let link = modules.join(".bin/pi");
    std::os::unix::fs::symlink(&cli, &link).unwrap();
    assert!(is_pi_managed_install(launcher.to_str().unwrap()));
    let modified = PI_RELEASE_SHELL_LAUNCHER.replace(
        "pi_release_bin=$pi_release_dir/node_modules/.bin/pi",
        "pi_release_bin=/outside/pi",
    );
    std::fs::write(&launcher, modified).unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::write(
        &launcher,
        PI_RELEASE_SHELL_LAUNCHER.replace(
            "# Node.js installed",
            "# Updated comment: Node.js installed",
        ),
    )
    .unwrap();
    assert!(is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::write(
        &launcher,
        PI_RELEASE_SHELL_LAUNCHER.replace(
            "pi_agent_dir=${pi_bin_dir%/*}",
            "\u{a0}pi_agent_dir=${pi_bin_dir%/*}",
        ),
    )
    .unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::write(&launcher, PI_RELEASE_SHELL_LAUNCHER).unwrap();
    let alias = temp.path().join("alias");
    std::os::unix::fs::symlink(&launcher, &alias).unwrap();
    assert!(is_pi_managed_install(alias.to_str().unwrap()));
    let same_agent_alias = agent.join("cli");
    std::os::unix::fs::symlink(&bin, &same_agent_alias).unwrap();
    assert!(is_pi_managed_install(
        same_agent_alias.join("pi").to_str().unwrap()
    ));
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    let alias_root = temp.path().join("alias-root");
    std::fs::create_dir_all(&alias_root).unwrap();
    std::os::unix::fs::symlink(&bin, alias_root.join("bin")).unwrap();
    let directory_alias = alias_root.join("bin/pi");
    assert!(!is_pi_managed_install(directory_alias.to_str().unwrap()));
    std::fs::write(bin.join("pi-launcher.js"), "// leftover from old installer").unwrap();
    assert!(!is_pi_managed_install(directory_alias.to_str().unwrap()));
    assert!(is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::remove_file(bin.join("pi-launcher.js")).unwrap();
    assert!(
        selected_tool_update_command("pi", &directory_alias, &launcher, false, None, None)
            .is_none()
    );
    assert!(!tool_discovery::additional_script_install(
        "pi",
        &directory_alias,
        &launcher
    ));
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let unmanaged = temp.path().join("unmanaged/bin/pi");
    std::fs::create_dir_all(unmanaged.parent().unwrap()).unwrap();
    std::fs::write(&unmanaged, PI_RELEASE_SHELL_LAUNCHER).unwrap();
    std::fs::remove_file(&launcher).unwrap();
    std::os::unix::fs::symlink(&unmanaged, &launcher).unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::remove_file(&launcher).unwrap();
    std::fs::write(&launcher, PI_RELEASE_SHELL_LAUNCHER).unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    let external_install = temp.path().join("external-install");
    std::fs::rename(&install, &external_install).unwrap();
    std::os::unix::fs::symlink(&external_install, &install).unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::remove_file(&install).unwrap();
    std::fs::rename(external_install, &install).unwrap();
    let borrowed = temp.path().join("borrowed-package.json");
    std::fs::copy(&manifest, &borrowed).unwrap();
    std::fs::remove_file(&manifest).unwrap();
    std::os::unix::fs::symlink(&borrowed, &manifest).unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::remove_file(&manifest).unwrap();
    std::fs::copy(borrowed, &manifest).unwrap();
    let inst = ToolInstallation {
        path: launcher.to_string_lossy().into_owned(),
        real: launcher.clone(),
        source: "curl".into(),
        version: Some("1.6.1".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        is_path_default: true,
    };
    let plan = plan_selected_tool_update("pi", &inst).unwrap();
    assert_eq!(plan.source, "curl");
    assert!(plan.command.ends_with(" update") && !plan.command.contains("npm"));
    std::fs::write(install.join("current-version"), "../outside").unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::write(install.join("current-version"), "1.6.1").unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::write(install.join("current-version"), " 1.6.1\n").unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::write(
        install.join("current-version"),
        format!("1.6.1\n{}", "ignored trailing data".repeat(40)),
    )
    .unwrap();
    assert!(is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::write(install.join("current-version"), "1.6.1\n").unwrap();
    std::fs::write(&manifest, r#"{"name":"unrelated","version":"1.6.1"}"#).unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::write(
        &manifest,
        r#"{"name":"@earendil-works/pi-coding-agent","version":"1.6.1"}"#,
    )
    .unwrap();
    let external = temp.path().join("external-package");
    std::fs::create_dir_all(external.join("dist")).unwrap();
    std::fs::copy(&manifest, external.join("package.json")).unwrap();
    std::fs::write(external.join("dist/cli.js"), "external payload").unwrap();
    std::fs::remove_dir_all(&package).unwrap();
    std::os::unix::fs::symlink(&external, &package).unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    std::fs::remove_file(&package).unwrap();
    std::fs::create_dir_all(package.join("dist")).unwrap();
    std::fs::copy(external.join("package.json"), &manifest).unwrap();
    std::fs::write(&cli, "fixture payload").unwrap();
    std::fs::remove_file(&link).unwrap();
    let outside = temp.path().join("unrelated");
    std::fs::write(&outside, "unrelated payload").unwrap();
    std::os::unix::fs::symlink(outside, link).unwrap();
    assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
}

#[test]
fn volta_update_package_respects_runtime_and_known_release_line() {
    assert!(tool_version::volta_package_for_version("omp", Some("19.2.1")).is_none());
    assert!(tool_version::volta_package_for_version("opencode", None).is_none());
    assert!(tool_version::volta_package_for_version("opencode", Some("broken")).is_none());
    assert_eq!(
        tool_version::volta_package_for_version("opencode", Some("2.4.2")),
        Some(OPENCODE_V2_NPM_PACKAGE)
    );
    assert_eq!(
        tool_version::volta_package_for_version("opencode", Some("1.19.6")),
        Some("opencode-ai")
    );
}

#[cfg(unix)]
#[test]
fn volta_shim_symlink_uses_its_template_manager() {
    let temp = tempfile::tempdir().unwrap();
    let template = temp.path().join("Cellar/volta/2.0.2/bin");
    let bin = temp.path().join("custom-data/bin");
    std::fs::create_dir_all(&template).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(template.join("volta-shim"), b"MZshim").unwrap();
    std::fs::write(template.join("volta"), "fixture manager").unwrap();
    let launcher = bin.join("copilot");
    std::os::unix::fs::symlink(template.join("volta-shim"), &launcher).unwrap();
    assert_eq!(
        verified_volta_manager(&launcher),
        Some(std::fs::canonicalize(template.join("volta")).unwrap())
    );
    let inst = ToolInstallation {
        path: launcher.to_string_lossy().into_owned(),
        real: template.join("volta-shim"),
        source: "volta".into(),
        version: Some("0.0.400".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        is_path_default: true,
    };
    let plan = plan_selected_tool_update("copilot", &inst).unwrap();
    assert_eq!(plan.source, "volta");
    let UpdateCommand::Anchored(command) = resolve_update_command("copilot", &[inst]) else {
        panic!("Missing template manager route");
    };
    assert!(!command.contains(&format!(
        "VOLTA_HOME={}",
        shell_single_quote(bin.parent().unwrap().to_str().unwrap())
    )));
    assert!(command.contains(&shell_single_quote(
        std::fs::canonicalize(template.join("volta"))
            .unwrap()
            .to_str()
            .unwrap()
    )));
}

#[cfg(target_os = "windows")]
#[test]
fn volta_windows_launch_failure_is_not_success() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("custom/bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["copilot.exe", "volta-shim.exe", "volta.exe"] {
        std::fs::write(bin.join(name), b"MZnot an executable").unwrap();
    }
    let launcher = bin.join("copilot.exe");
    let inst = ToolInstallation {
        path: launcher.to_string_lossy().into_owned(),
        real: launcher,
        source: "volta".into(),
        version: None,
        runnable: true,
        error: None,
        exited_with_error: false,
        is_path_default: true,
    };
    let UpdateCommand::Anchored(command) = resolve_update_command("copilot", &[inst]) else {
        panic!("No fixture route");
    };
    let encoded = command.split_whitespace().last().unwrap();
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", encoded])
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "failed manager launch was reported as success: {output:?}"
    );
}

#[test]
fn volta_native_copilot_keeps_its_verified_manager_route() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("tools(v2)’/custom-toolchain/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let native = bin.join(if cfg!(windows) {
        "copilot.exe"
    } else {
        "copilot"
    });
    let volta = bin.join(if cfg!(windows) { "volta.exe" } else { "volta" });
    std::fs::write(&native, b"MZ\0\0").unwrap();
    let shim = bin.join(if cfg!(windows) {
        "volta-shim.exe"
    } else {
        "volta-shim"
    });
    std::fs::write(&shim, b"MZ\0\0").unwrap();
    std::fs::write(&volta, "fixture manager").unwrap();
    std::fs::write(
        bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
        "wrong fallback",
    )
    .unwrap();
    let inst = ToolInstallation {
        path: native.to_string_lossy().into_owned(),
        real: native,
        source: "volta".into(),
        version: Some("0.0.400".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        is_path_default: true,
    };
    let UpdateCommand::Anchored(command) =
        resolve_update_command("copilot", std::slice::from_ref(&inst))
    else {
        panic!("Volta route was lost")
    };
    #[cfg(target_os = "windows")]
    let command = {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let bytes = STANDARD
            .decode(command.split_whitespace().last().unwrap())
            .unwrap();
        String::from_utf16(
            &bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
        .unwrap()
    };
    assert!(command.contains("install"));
    assert!(command.contains("@github/copilot") && !command.contains("npm"));
    assert!(!command.contains(&format!(
        "VOLTA_HOME={}",
        shell_single_quote(bin.parent().unwrap().to_str().unwrap())
    )));
    #[cfg(target_os = "windows")]
    assert!(command.contains("$ErrorActionPreference = 'Stop'"));
    #[cfg(not(target_os = "windows"))]
    assert!(command.contains(&shell_single_quote(volta.to_str().unwrap())));
    assert!(verified_volta_manager(Path::new(&inst.path)).is_some());
    // A standalone binary beside a genuine manager is not a Volta shim.
    std::fs::write(&inst.real, b"MZstandalone vendor binary").unwrap();
    assert!(verified_volta_manager(Path::new(&inst.path)).is_none());
    assert!(matches!(
        resolve_update_command("copilot", std::slice::from_ref(&inst)),
        UpdateCommand::Unmanaged
    ));
    std::fs::write(&inst.real, b"MZ\0\0").unwrap();
    let unrelated = temp.path().join("volta/.local/bin/copilot");
    std::fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
    std::fs::write(
        unrelated
            .parent()
            .unwrap()
            .join(if cfg!(windows) { "volta.exe" } else { "volta" }),
        "unrelated manager",
    )
    .unwrap();
    assert!(verified_volta_manager(&unrelated).is_none());
    std::fs::remove_file(volta).unwrap();
    assert!(matches!(
        resolve_update_command("copilot", &[inst]),
        UpdateCommand::Unmanaged
    ));
}

#[test]
fn native_copilot_does_not_fall_back_to_a_sibling_npm() {
    let temp = tempfile::tempdir().unwrap();
    let native = temp.path().join(if cfg!(windows) {
        "copilot.exe"
    } else {
        "copilot"
    });
    std::fs::write(&native, b"MZ\0\0").unwrap();
    std::fs::write(
        temp.path()
            .join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
        "fixture npm",
    )
    .unwrap();
    let inst = ToolInstallation {
        path: native.to_string_lossy().into_owned(),
        real: native,
        source: "system".into(),
        version: Some("0.0.400".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        is_path_default: true,
    };
    assert!(matches!(
        resolve_update_command("copilot", &[inst]),
        UpdateCommand::Unmanaged
    ));
}

#[cfg(unix)]
#[test]
fn pi_update_keeps_metacharacters_in_the_selected_launcher_literal() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("pi$HOME;not-a-command");
    std::fs::write(&bin, "#!/bin/sh\nprintf '%s' \"$1\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let command = anchored_official_update_command("pi", bin.to_str().unwrap()).unwrap();
    let output = std::process::Command::new("/bin/bash")
        .args(["-c", &command])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"update");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn confirmed_upgrade_rejects_a_changed_default_installation() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    let installation = |prefix: &Path, is_path_default| ToolInstallation {
        path: prefix.join("bin/gemini").to_str().unwrap().into(),
        real: prefix.join("Cellar/gemini-cli/1.0.0/bin/gemini"),
        version: Some("1.0.0".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: "homebrew".into(),
        is_path_default,
    };
    let mut installs = [installation(&first, true), installation(&second, false)];
    assert_eq!(
        resolve_update_command("gemini", &installs),
        UpdateCommand::Unmanaged
    );
    for prefix in [&first, &second] {
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::write(prefix.join("bin/brew"), "#!/bin/sh\n").unwrap();
    }
    let command = match resolve_update_command("gemini", &installs) {
        UpdateCommand::Anchored(command) => command,
        other => panic!("Expected an anchored command, got {other:?}"),
    };
    let confirmed = update_confirmation_token("gemini", &command, &installs);
    assert_eq!(
        checked_update_command("gemini", &installs, Some(&confirmed)),
        Ok(command)
    );
    assert!(checked_update_command("gemini", &installs, None).is_err());
    installs[0].is_path_default = false;
    installs[1].is_path_default = true;
    assert!(checked_update_command("gemini", &installs, Some(&confirmed)).is_err());
    assert!(checked_update_command("gemini", &installs[1..], Some(&confirmed)).is_err());
}

#[test]
fn wsl_opencode_requires_a_verified_npm_owner() {
    let entry = Path::new("/home/test/.local/bin/opencode");
    assert!(opencode_update_is_manual(
        "wsl",
        Some((entry, Path::new("/opt/distro/opencode")))
    ));
    assert!(!opencode_update_is_manual(
        "wsl",
        Some((
            entry,
            Path::new("/home/test/.local/lib/node_modules/@opencode/cli/bin/opencode")
        ))
    ));
}

#[cfg(unix)]
#[test]
fn antigravity_cask_uses_homebrew_including_auto_updating_casks() {
    let root = tempfile::tempdir().unwrap();
    let brew = root.path().join("bin/brew");
    std::fs::create_dir_all(brew.parent().unwrap()).unwrap();
    std::fs::write(&brew, "").unwrap();
    let real = root.path().join("Caskroom/antigravity-cli/1.0/bin/agy");
    let launcher = root.path().join("bin/agy");
    let (source, command) =
        selected_tool_update_command("agy", &launcher, &real, false, None, None).unwrap();
    assert_eq!(source, "homebrew");
    assert!(command.contains(" upgrade --cask --greedy 'antigravity-cli'"));
    assert!(command.starts_with(&shell_single_quote(brew.to_str().unwrap())));
    assert!(!command.contains("agy update"));
}

#[cfg(unix)]
#[test]
fn omp_updater_resolves_the_selected_copy_before_the_path_default() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let chosen = root.path().join("chosen 'quoted/omp");
    let default = root.path().join("default/omp");
    for entry in [&chosen, &default] {
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(entry, "#!/bin/sh\ncommand -v omp\n").unwrap();
        std::fs::set_permissions(entry, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let command = omp_native_update_command(chosen.to_str().unwrap(), root.path()).unwrap();
    let path = format!(
        "{}:{}",
        default.parent().unwrap().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let output = std::process::Command::new("sh")
        .args(["-c", &command])
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        chosen.to_str().unwrap()
    );
}

#[cfg(windows)]
#[test]
fn windows_omp_legacy_preserves_bun_but_never_executes_a_standalone_preview() {
    let root = tempfile::tempdir().unwrap();
    let launcher = root.path().join(".bun/bin/omp.exe");
    let package = root
        .path()
        .join(".bun/install/global/node_modules/@oh-my-pi/pi-coding-agent");
    std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&package).unwrap();
    let real = package.join("cli.js");
    std::fs::write(&real, "// Bun CLI").unwrap();
    let install = ToolInstallation {
        path: launcher.to_string_lossy().into_owned(),
        real,
        version: Some("1.0.0".into()),
        source: "bun".into(),
        runnable: true,
        error: None,
        exited_with_error: false,
        is_path_default: true,
    };
    assert!(plan_selected_tool_update("omp", &install).is_none());
    for present in [false, true] {
        if present {
            std::fs::write(&launcher, b"MZfixture").unwrap();
        }
        assert!(
            checked_update_command("omp", std::slice::from_ref(&install), None)
                .unwrap()
                .contains("update")
        );
    }
    let mut native = install;
    native.path = root
        .path()
        .join("native/omp.exe")
        .to_string_lossy()
        .into_owned();
    native.source = "system".into();
    native.real = PathBuf::from(&native.path);
    for present in [false, true] {
        if present {
            std::fs::create_dir_all(native.real.parent().unwrap()).unwrap();
            std::fs::write(&native.real, b"MZfixture").unwrap();
        }
        assert!(checked_update_command("omp", std::slice::from_ref(&native), None).is_err());
    }
}

#[test]
fn native_omp_process_has_literal_argv_and_no_shell_length_limit() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home ^%PATH% '‘’“”");
    let launcher = home.join(if cfg!(windows) { "omp.exe" } else { "omp" });
    let inherited = std::ffi::OsString::from("x".repeat(9000));
    let command = omp_native_update_process(&launcher, &home, &inherited).unwrap();
    assert_eq!(command.get_program(), launcher.as_os_str());
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        [std::ffi::OsStr::new("update")]
    );
    assert_eq!(command.get_current_dir(), Some(home.as_path()));
    let path = command
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .unwrap()
        .1
        .unwrap();
    assert!(path.to_string_lossy().ends_with(&"x".repeat(9000)));
}

#[cfg(windows)]
#[test]
fn windows_omp_update_preserves_literal_percent_and_selected_path() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home ^%PATH% '‘’“”");
    let chosen = home.join("chosen%PATH%").join("omp.exe");
    let default = root.path().join("Tools & Utilities");
    std::fs::create_dir_all(chosen.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&default).unwrap();
    // The WSL2 nightly deliberately puts TEMP/TMP on a UNC share. MSVC's
    // manifest linker needs native storage; execution below still uses UNC.
    let native_build = [
        std::env::var_os("RUNNER_TEMP").map(PathBuf::from),
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Temp")),
        std::env::var_os("SystemRoot").map(|p| PathBuf::from(p).join("Temp")),
    ]
    .into_iter()
    .flatten()
    .map(|path| windows_shell_compatible_path(&path))
    .filter(|path| path.is_absolute() && !path.to_string_lossy().starts_with("\\\\"))
    .find_map(|path| {
        tempfile::Builder::new()
            .prefix("ccs_omp_native_")
            .tempdir_in(path)
            .ok()
    })
    .expect("a writable native Windows temporary directory is required for the fixture compiler");
    let source = native_build.path().join("fixture.rs");
    let executable = native_build.path().join("omp.exe");
    std::fs::write(
        &source,
        r#"fn main() {
            println!("{}", std::env::current_exe().unwrap().display());
            println!("{}", std::env::current_dir().unwrap().display());
            println!("{}", std::env::var("PATH").unwrap());
            std::process::exit(7);
        }"#,
    )
    .unwrap();
    let compiler =
        std::process::Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .arg(&source)
            .arg("-o")
            .arg(&executable)
            .current_dir(native_build.path())
            .env("TEMP", native_build.path())
            .env("TMP", native_build.path())
            .output()
            .unwrap();
    assert!(compiler.status.success(), "{compiler:?}");
    std::fs::copy(&executable, &chosen).unwrap();
    let quoted_default = format!("\"{}\"", default.display());
    let path = format!(
        "{};{}",
        quoted_default,
        std::env::var("PATH").unwrap_or_default()
    );
    let output = omp_native_update_process(&chosen, &home, std::ffi::OsStr::new(&path))
        .unwrap()
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<_> = stdout.lines().collect();
    let normalized = |path: &Path| {
        windows_shell_compatible_path(path)
            .to_string_lossy()
            .to_ascii_lowercase()
    };
    assert_eq!(normalized(Path::new(lines[0])), normalized(&chosen));
    assert_eq!(normalized(Path::new(lines[1])), normalized(&home));
    assert!(lines[2].starts_with(&format!("{};", chosen.parent().unwrap().display())));
    assert!(lines[2].contains(&quoted_default));
}

#[cfg(unix)]
#[test]
fn linked_npm_native_omp_keeps_its_verified_package_owner() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("linked-package");
    let prefix = root.path().join("prefix");
    let launcher = prefix.join("bin/omp");
    let real = package.join("omp");
    let owner = prefix.join("lib/node_modules/@oh-my-pi/pi-coding-agent");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    std::fs::create_dir_all(owner.parent().unwrap()).unwrap();
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"@oh-my-pi/pi-coding-agent","version":"1.0.0"}"#,
    )
    .unwrap();
    std::fs::write(&real, b"\x7fELFfixture").unwrap();
    symlink(&package, &owner).unwrap();
    symlink(&real, &launcher).unwrap();
    let npm = prefix.join("bin/npm");
    std::fs::write(&npm, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    let real = real.canonicalize().unwrap();
    assert!(npm_global_package("omp", &launcher, &real, false).is_some());
    assert!(!is_omp_standalone_install(&launcher, &real));
    let (source, command) =
        selected_tool_update_command("omp", &launcher, &real, false, None, None).unwrap();
    assert_eq!(source, "npm");
    assert!(command.contains("@oh-my-pi/pi-coding-agent@latest"));
    assert!(command.contains("--prefix"), "{command}");
    let project_link = root.path().join("project/node_modules/.bin/omp");
    std::fs::create_dir_all(project_link.parent().unwrap()).unwrap();
    symlink(&real, &project_link).unwrap();
    assert!(npm_global_package("omp", &project_link, &real, false).is_none());
    assert!(!is_omp_standalone_install(&project_link, &real));
    assert!(selected_tool_update_command("omp", &project_link, &real, false, None, None).is_none());
    let proxy = root.path().join("proxy/bin/omp");
    std::fs::create_dir_all(proxy.parent().unwrap()).unwrap();
    symlink(&project_link, &proxy).unwrap();
    assert!(!is_omp_standalone_install(&proxy, &real));
    std::fs::remove_file(&proxy).unwrap();
    symlink(&launcher, &proxy).unwrap();
    assert!(!is_omp_standalone_install(&proxy, &real));
    std::fs::remove_file(&proxy).unwrap();
    symlink("../../prefix/bin/omp", &proxy).unwrap();
    assert!(!is_omp_standalone_install(&proxy, &real));
    let directory_proxy = root.path().join("directory-proxy");
    symlink(project_link.parent().unwrap(), &directory_proxy).unwrap();
    assert!(!is_omp_standalone_install(
        &directory_proxy.join("omp"),
        &real
    ));
}

#[test]
fn distro_omp_binaries_do_not_use_standalone_release_metadata() {
    for path in [
        "/usr/bin/omp",
        "/usr/lib/omp/omp",
        "/bin/omp",
        "/usr/share/omp/omp",
    ] {
        assert!(omp_distro_owned_path(Path::new(path)));
    }
    for path in ["/usr/local/bin/omp", "/home/me/custom/bin/omp"] {
        assert!(!omp_distro_owned_path(Path::new(path)));
    }
}

#[test]
fn omp_binary_release_detection_supports_custom_installer_directories() {
    let root = tempfile::tempdir().unwrap();
    for (directory, expected) in [
        (".local/bin", true),
        ("custom/bin", true),
        ("Cellar/omp/1/bin", false),
        ("lib/node_modules/omp", false),
        ("AppData/Local/mise/installs/omp/bin", false),
        ("nix/store/omp/bin", false),
        ("scoop/shims", false),
        ("scoop/apps/oh-my-pi/current", false),
    ] {
        let entry = root
            .path()
            .join(directory)
            .join(if cfg!(windows) { "omp.exe" } else { "omp" });
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, b"\x7fELFfixture").unwrap();
        let real = entry.canonicalize().unwrap();
        assert_eq!(
            is_omp_standalone_install(&entry, &real),
            expected,
            "{directory}"
        );
        if expected {
            for extension in ["bunx", "shim"] {
                std::fs::write(entry.with_extension(extension), b"manager shim metadata").unwrap();
                assert!(!is_omp_standalone_install(&entry, &real));
                std::fs::remove_file(entry.with_extension(extension)).unwrap();
            }
        }
        if expected {
            let install = ToolInstallation {
                path: entry.to_string_lossy().into_owned(),
                real: real.clone(),
                version: Some("1.0.0".into()),
                source: "system".into(),
                runnable: true,
                error: None,
                exited_with_error: false,
                is_path_default: false,
            };
            let plan = plan_selected_tool_update("omp", &install)
                .expect("secondary native copy must have a reviewed update plan");
            assert_eq!(plan.path, install.path);
            assert_eq!(plan.real_path, real.to_string_lossy());
            assert_eq!(plan.source, "curl");
            assert!(plan.command.contains(entry.to_str().unwrap()));
            assert!(!plan.command.contains("--stable") && !plan.command.contains("--canary"));
        }
        std::fs::write(&entry, b"#!/bin/sh\n").unwrap();
        assert!(!is_omp_standalone_install(&entry, &real));
    }
}

#[cfg(unix)]
#[test]
fn selected_npm_updates_match_the_reviewed_package_and_repair_mode() {
    let fixture = tempfile::tempdir().unwrap();
    let bin = fixture.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("npm"), "").unwrap();

    for (tool, package, repair) in [
        ("codex", "@openai/codex", true),
        ("opencode", OPENCODE_V2_NPM_PACKAGE, false),
        ("openclaw", "openclaw", false),
    ] {
        let package_dir = fixture.path().join("lib/node_modules").join(package);
        std::fs::create_dir_all(&package_dir).unwrap();
        std::fs::write(
            package_dir.join("package.json"),
            serde_json::json!({"name": package, "version": "2.0.0"}).to_string(),
        )
        .unwrap();
        let script = package_dir.join("cli.js");
        std::fs::write(&script, "").unwrap();
        let launcher = bin.join(tool);
        std::os::unix::fs::symlink(&script, &launcher).unwrap();
        let real = script.canonicalize().unwrap();
        let (_, command) =
            selected_tool_update_command(tool, &launcher, &real, repair, None, None).unwrap();
        if tool == "openclaw" {
            assert!(command.contains("update --yes"));
            let (_, pinned) = selected_tool_update_command(
                tool,
                &launcher,
                &real,
                false,
                Some("2026.12.1"),
                None,
            )
            .unwrap();
            assert!(pinned.contains("--tag '2026.12.1'"));
            assert!(!pinned.contains("install -g"));
            continue;
        }
        assert!(command.contains(&format!("{package}@latest")));
        let (_, pinned) =
            selected_tool_update_command(tool, &launcher, &real, repair, Some("2.1.4"), None)
                .unwrap();
        assert!(pinned.contains(&format!("{package}@2.1.4")));
        assert!(!pinned.contains(&format!("{package}@latest")));

        if repair {
            assert!(command.contains("/lib/node_modules/@openai/.cc-switch-codex-repair.XXXXXXXX"));
            let probe = command.find(r#""$probe/bin/codex" --version"#).unwrap();
            let uninstall = command.find("uninstall -g --prefix").unwrap();
            assert!(probe < uninstall);
            assert!(command[probe..uninstall].contains("&&"));
            assert_eq!(command.matches("--prefix").count(), 3);
            assert!(command[uninstall..].contains(r#"--offline --cache "$probe/cache""#));
        } else {
            assert!(command.contains("--allow-scripts=@opencode/cli"));
            assert!(!command.contains("--allow-scripts=opencode-ai"));
        }
    }
}

#[test]
fn pi_managed_install_anchors_to_self_update() {
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join(".pi/agent/bin");
    let install_dir = dir.path().join(".pi/agent/install");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&install_dir).unwrap();

    let entry_name = if cfg!(target_os = "windows") {
        "pi.cmd"
    } else {
        "pi"
    };
    let entry = bin_dir.join(entry_name);
    std::fs::write(&entry, "#!/bin/sh\n").unwrap();
    std::fs::write(bin_dir.join("pi-launcher.js"), "// launcher\n").unwrap();
    std::fs::write(
        install_dir.join("managed-install.json"),
        "\u{feff}{\"kind\":\"pi-managed-install\",\"schemaVersion\":1,\"layout\":\"releases-v1\"}",
    )
    .unwrap();

    let entry_str = entry.to_string_lossy().to_string();
    assert!(is_pi_managed_install(&entry_str));

    let inst = ToolInstallation {
        path: entry_str.clone(),
        version: Some("1.5.2".to_string()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: infer_install_source(&entry).to_string(),
        is_path_default: true,
        real: entry.clone(),
    };
    let expected = anchored_official_update_command("pi", &entry_str).unwrap();
    assert_eq!(
        resolve_update_command("pi", &[inst]),
        UpdateCommand::Anchored(expected.clone())
    );
    assert!(expected.ends_with(" update") && !expected.contains("npm"));

    #[cfg(unix)]
    {
        let alias_root = dir.path().join("legacy-alias");
        std::fs::create_dir_all(&alias_root).unwrap();
        std::os::unix::fs::symlink(&bin_dir, alias_root.join("bin")).unwrap();
        let alias = alias_root.join("bin/pi");
        assert!(is_pi_managed_install(alias.to_str().unwrap()));
        assert!(tool_discovery::additional_script_install(
            "pi", &alias, &entry
        ));
        assert!(selected_tool_update_command("pi", &alias, &entry, false, None, None).is_some());
    }

    // Preserve the legacy parser's single-BOM acceptance boundary.
    std::fs::write(
        install_dir.join("managed-install.json"),
        "\u{feff}\u{feff}{\"kind\":\"pi-managed-install\"}",
    )
    .unwrap();
    assert!(!is_pi_managed_install(&entry_str));

    // Wrong kind or missing launcher/metadata must not match.
    std::fs::write(
        install_dir.join("managed-install.json"),
        r#"{"kind":"other"}"#,
    )
    .unwrap();
    assert!(!is_pi_managed_install(&entry_str));

    std::fs::write(
        install_dir.join("managed-install.json"),
        r#"{"kind":"pi-managed-install"}"#,
    )
    .unwrap();
    std::fs::remove_file(bin_dir.join("pi-launcher.js")).unwrap();
    assert!(!is_pi_managed_install(&entry_str));
}

#[test]
#[serial_test::serial]
fn opencode_desktop_cli_is_unmanaged_only_when_default() {
    let install = |path: &str, source: &str, is_path_default: bool| ToolInstallation {
        path: path.to_string(),
        version: Some("1.0.0".to_string()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: source.to_string(),
        is_path_default,
        real: Path::new(path).to_path_buf(),
    };

    assert_eq!(
        resolve_update_command(
            "opencode",
            &[install("desktop/opencode-cli.exe", "desktop", true)]
        ),
        UpdateCommand::Unmanaged
    );

    let desktop = install("desktop/opencode-cli.exe", "desktop", false);
    let prefix = tempfile::tempdir().unwrap();
    let bin = if cfg!(windows) {
        prefix.path().to_owned()
    } else {
        prefix.path().join("bin")
    };
    std::fs::create_dir_all(&bin).unwrap();
    let launcher = bin.join(if cfg!(windows) {
        "opencode.cmd"
    } else {
        "opencode"
    });
    std::fs::write(&launcher, "").unwrap();
    std::fs::write(bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }), "").unwrap();
    let standalone = install(launcher.to_str().unwrap(), "npm", true);
    let UpdateCommand::Anchored(command) =
        resolve_update_command("opencode", &[desktop, standalone])
    else {
        panic!("expected an update anchored to the standalone installation");
    };
    assert!(command.contains(bin.to_str().unwrap()));
    assert!(!command.contains("opencode-cli.exe"));

    let home = crate::test_support::TempUserHome::new();
    let agy_bin = home
        .path()
        .join(".gemini")
        .join("bin")
        .join(if cfg!(windows) { "agy.exe" } else { "agy" });
    std::fs::create_dir_all(agy_bin.parent().unwrap()).unwrap();
    std::fs::write(&agy_bin, b"MZ\x90\x00").unwrap();
    assert!(
        plan_selected_tool_update("agy", &install(agy_bin.to_str().unwrap(), "desktop", true))
            .is_none()
    );

    let home = crate::test_support::TempUserHome::new();
    let agy_bin = home
        .path()
        .join(".gemini")
        .join("bin")
        .join(if cfg!(windows) { "agy.exe" } else { "agy" });
    std::fs::create_dir_all(agy_bin.parent().unwrap()).unwrap();
    std::fs::write(&agy_bin, b"MZ\x90\x00").unwrap();
    assert!(
        plan_selected_tool_update("agy", &install(agy_bin.to_str().unwrap(), "desktop", true))
            .is_none()
    );
}

#[test]
fn all_tools_lifecycle_invariants() {
    let requested = vec![
        "unsupported".to_string(),
        "grok".to_string(),
        "pi".to_string(),
    ];
    let normalized = normalize_requested_tools(&requested);
    assert!(normalized.contains(&"grok") && normalized.contains(&"pi"));
    assert!(!normalized.contains(&"unsupported"));

    for tool in TOOLS.iter() {
        let id = tool.id;
        let posix_install = posix_install_command_for(id);
        assert!(!posix_install.is_empty(), "{id}: empty POSIX install");
        let posix_primary = posix_install.split("||").next().unwrap_or_default();
        assert!(
            !posix_primary.contains('|'),
            "{id}: POSIX installer must not depend on pipefail pipe: {posix_install}"
        );
        assert!(
            !posix_install.contains("pip"),
            "{id}: POSIX install must not invoke pip: {posix_install}"
        );

        let update = static_fallback_command(id);
        assert!(!update.is_empty(), "{id}: empty update fallback");
        #[cfg(not(target_os = "windows"))]
        assert!(
            !update.contains("pip"),
            "{id}: update fallback must not invoke pip: {update}"
        );

        #[cfg(not(target_os = "windows"))]
        let shell = LifecycleCommandShell::Posix;
        #[cfg(target_os = "windows")]
        let shell = LifecycleCommandShell::WindowsBatch;

        if !prefers_official_update(id, shell) && !matches!(id, "hermes" | "agy") {
            assert!(
                !update.starts_with(&format!("{id} update"))
                    && !update.starts_with(&format!("{id} upgrade")),
                "{id}: unsupported self-update leaked into fallback: {update}"
            );
        }

        #[cfg(target_os = "windows")]
        {
            let win_install = static_fallback_command_for(id, ToolLifecycleAction::Install);
            assert!(!win_install.is_empty(), "{id}: empty Windows install");
            if id == "hermes" {
                assert!(
                    !update.contains("call powershell"),
                    "hermes powershell fallback must not use batch `call`: {update}"
                );
            }
            for cmd in [&win_install, &update] {
                if cmd.contains("powershell") {
                    let (prefix, _) = cmd.split_once("-EncodedCommand ").unwrap_or_else(|| {
                        panic!("{id}: PowerShell installer must use -EncodedCommand: {cmd}")
                    });
                    assert!(
                        !prefix.contains("-Command") && !prefix.contains("pip"),
                        "{id}: PowerShell prefix invalid: {cmd}"
                    );
                } else {
                    assert!(
                        !cmd.contains("pip"),
                        "{id}: Windows command must not invoke pip: {cmd}"
                    );
                }
            }
            for action in [ToolLifecycleAction::Install, ToolLifecycleAction::Update] {
                let wsl = wsl_tool_action_shell_command(id, action)
                    .unwrap_or_else(|| panic!("{id}: missing WSL command"));
                assert!(
                    !wsl.contains("powershell")
                        && !wsl.contains("|| call ")
                        && !wsl.contains("pip"),
                    "{id}: WSL command leaked Windows syntax or pip: {wsl}"
                );
            }
        }
    }
}

#[test]
fn parent_dir_extracts_rightmost_separator() {
    for (input, expected) in [
        ("/Users/me/.volta/bin/codex", "/Users/me/.volta/bin"),
        (
            r"C:\Users\me\AppData\Local\Volta\bin\codex.exe",
            r"C:\Users\me\AppData\Local\Volta\bin",
        ),
        (
            r"C:\Users\me/Code/openclaw\codex.cmd",
            r"C:\Users\me/Code/openclaw",
        ),
        ("codex", ""),
        ("/codex", ""),
        (r"\codex", ""),
    ] {
        assert_eq!(parent_dir(input), expected, "{input}");
    }
}

#[test]
fn installer_root_detection() {
    // Kimi native installer root
    assert_eq!(
        kimi_native_install_root(
            "/home/me/.kimi-code/bin/kimi",
            "/home/me/.kimi-code/bin/kimi"
        )
        .as_deref(),
        Some("/home/me/.kimi-code")
    );
    assert_eq!(
        kimi_native_install_root("/home/me/.local/bin/kimi", "/opt/kimi/bin/kimi").as_deref(),
        Some("/opt/kimi")
    );
    assert_eq!(
        kimi_native_install_root(
            r"C:\Users\sc\.kimi-code\bin\kimi.exe",
            r"\\?\C:\Users\sc\.kimi-code\bin\kimi.exe"
        )
        .as_deref(),
        Some(r"C:\Users\sc\.kimi-code")
    );
    assert_eq!(
            kimi_native_install_root(
                "/home/me/.nvm/versions/node/v22.19.0/bin/kimi",
                "/home/me/.nvm/versions/node/v22.19.0/lib/node_modules/@moonshot-ai/kimi-code/dist/main.mjs"
            ),
            None
        );
    assert_eq!(
        kimi_native_install_root(
            r"C:\Users\sc\AppData\Roaming\npm\kimi.cmd",
            r"\\?\C:\Users\sc\AppData\Roaming\npm\kimi.cmd"
        ),
        None
    );
    #[cfg(not(target_os = "windows"))]
    assert_eq!(
        kimi_installer_update_command("/home/me/my kimi"),
        format!("KIMI_INSTALL_DIR='/home/me/my kimi' {KIMI_INSTALL_UNIX}")
    );

    // MiniMax Code installer root candidate & layout
    assert_eq!(
        mcode_install_root_candidate("/opt/bin/bin/mcode", McodeLayout::Posix),
        "/opt/bin"
    );
    assert_eq!(
        mcode_install_root_candidate(r"C:\Users\me\bin\mcode.cmd", McodeLayout::Windows),
        r"C:\Users\me\bin"
    );
    assert_eq!(
        mcode_script_install_root(
            "/Users/me/.local/bin/mcode",
            "/Users/me/.minimax-code/bin/mcode",
            McodeLayout::Posix,
        )
        .as_deref(),
        Some("/Users/me/.minimax-code")
    );
    assert_eq!(
        mcode_script_install_root(
            r"C:\Users\me\.minimax-code\mcode.cmd",
            r"C:\Users\me\.minimax-code\mcode.cmd",
            McodeLayout::Windows,
        )
        .as_deref(),
        Some(r"C:\Users\me\.minimax-code")
    );
    assert_eq!(
        mcode_script_install_root(
            "/opt/homebrew/bin/mcode",
            "/opt/homebrew/lib/node_modules/@minimax-ai/code/cli.js",
            McodeLayout::Posix,
        ),
        None
    );
    assert_eq!(
        mcode_script_install_root(
            "/Users/me/.minimax/bin/mcode",
            "/Users/me/.minimax/bin/mcode",
            McodeLayout::Posix,
        ),
        None
    );
}

#[test]
fn codebuddy_lifecycle_metadata_uses_self_update_with_npm_fallback() {
    let requested = vec!["unsupported".to_string(), "codebuddy".to_string()];
    assert_eq!(normalize_requested_tools(&requested), vec!["codebuddy"]);
    let spec = tool_spec("codebuddy");
    assert_eq!(spec.display_name, "CodeBuddy CLI");
    assert_eq!(spec.npm_package, Some("@tencent-ai/codebuddy-code"));
    let npm = "npm i -g @tencent-ai/codebuddy-code@latest";
    // No dependency runs an install script, so npm 12 needs no `--allow-scripts`.
    assert_eq!(spec.npm_install_command().as_deref(), Some(npm));
    // `codebuddy update` never prompts and exits 1 when it cannot update.
    assert_eq!(spec.official_update_args, Some("update"));

    assert_eq!(
        tool_action_shell_command_for_shell(
            "codebuddy",
            ToolLifecycleAction::Install,
            LifecycleCommandShell::Posix,
        )
        .as_deref(),
        Some(npm)
    );
    assert_eq!(
        tool_action_shell_command_for_shell(
            "codebuddy",
            ToolLifecycleAction::Update,
            LifecycleCommandShell::Posix,
        )
        .as_deref(),
        Some(format!("codebuddy update || {npm}").as_str())
    );
    assert_eq!(
        tool_action_shell_command_for_shell(
            "codebuddy",
            ToolLifecycleAction::Update,
            LifecycleCommandShell::WindowsBatch,
        )
        .as_deref(),
        Some(format!("codebuddy update || call {npm}").as_str())
    );
}

#[test]
fn codex_standalone_detection() {
    assert_eq!(
        codex_standalone_install(
            "/Users/me/.local/bin/codex",
            "/Users/me/.codex/packages/standalone/releases/0.157.0-aarch64-apple-darwin/bin/codex",
        ),
        Some(CodexStandaloneInstall {
            install_dir: "/Users/me/.local/bin".to_string(),
            codex_home: Some("/Users/me/.codex".to_string()),
        })
    );
    // Windows `\\?\` & `\\?\UNC\` verbatim prefixes are restored before passing to installer.
    assert_eq!(
        codex_standalone_install(
            r"C:\Users\Me\AppData\Local\Programs\OpenAI\Codex\bin\codex.exe",
            r"\\?\C:\Users\Me\.Codex\Packages\Standalone\releases\0.157.0-x86_64-pc-windows-msvc\bin\codex.exe",
        ),
        Some(CodexStandaloneInstall {
            install_dir: r"C:\Users\Me\AppData\Local\Programs\OpenAI\Codex\bin".to_string(),
            codex_home: Some(r"C:\Users\Me\.Codex".to_string()),
        })
    );
    assert_eq!(
        codex_standalone_install(
            r"\\server\share\bin\codex.exe",
            r"\\?\UNC\server\share\cx\packages\standalone\current\bin\codex.exe",
        )
        .and_then(|install| install.codex_home),
        Some(r"\\server\share\cx".to_string())
    );
    let default_win_bin = r"C:\Users\me\AppData\Local\Programs\OpenAI\Codex\bin\codex.exe";
    assert_eq!(
        codex_standalone_install(default_win_bin, default_win_bin),
        Some(CodexStandaloneInstall {
            install_dir: r"C:\Users\me\AppData\Local\Programs\OpenAI\Codex\bin".to_string(),
            codex_home: None,
        })
    );
    for (bin, real) in [
        (
            "/Users/me/.nvm/versions/node/v22.19.0/bin/codex",
            "/Users/me/.nvm/versions/node/v22.19.0/lib/node_modules/@openai/codex/bin/codex.js",
        ),
        (
            "/opt/homebrew/bin/codex",
            "/opt/homebrew/Caskroom/codex/0.157.0/bin/codex",
        ),
        (
            "/Users/me/.local/bin/codex",
            "/Users/me/.codex/packages/app-server-daemon/current/bin/codex",
        ),
        (
            r"C:\Users\me\AppData\Roaming\npm\codex.cmd",
            r"C:\Users\me\AppData\Roaming\npm\codex.cmd",
        ),
    ] {
        assert_eq!(codex_standalone_install(bin, real), None, "{bin}");
    }
}

#[cfg(unix)]
mod wsl_login_shell_payload_cases {
    use super::super::*;

    fn run(shell: &str, home: &std::path::Path, command: &str) -> String {
        run_with_flag(shell, home, command, None)
    }

    fn run_with_flag(
        shell: &str,
        home: &std::path::Path,
        command: &str,
        flag: Option<&str>,
    ) -> String {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(wsl_login_shell_payload(command, flag))
            .env("SHELL", shell)
            .env("HOME", home)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run sh");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn bash_reads_login_profile_so_nvm_path_is_visible() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(".bash_profile"),
            "export CCS_MARK=from_rc\n",
        )
        .unwrap();
        assert_eq!(
            run("/bin/bash", home.path(), "echo \"$CCS_MARK\""),
            "from_rc"
        );
    }

    #[test]
    fn unknown_shells_keep_plain_sh() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".profile"), "export CCS_MARK=from_rc\n").unwrap();
        assert_eq!(
            run("/usr/bin/fish", home.path(), "echo \"[$CCS_MARK]\""),
            "[]"
        );
    }

    #[test]
    fn single_quotes_in_command_survive() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(run("/bin/sh", home.path(), "echo 'a b'"), "a b");
        assert!(!wsl_login_shell_payload("x", None).contains('"'));
    }

    #[test]
    fn command_with_quotes_and_dollars_reaches_inner_shell_intact() {
        // 安装命令常带单引号和 $（如 bash -c 'tmp=$(mktemp) ...'），要原样交给内层 shell
        let home = tempfile::tempdir().unwrap();
        assert_eq!(
            run(
                "/bin/sh",
                home.path(),
                "v=inner; sh -c 'echo \"[$0]\"' \"$v\""
            ),
            "[inner]"
        );
    }

    #[test]
    fn explicit_flag_overrides_login_default() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(".bash_profile"),
            "export CCS_MARK=from_rc\n",
        )
        .unwrap();
        assert_eq!(
            run_with_flag("/bin/bash", home.path(), "echo \"[$CCS_MARK]\"", Some("-c")),
            "[]"
        );
    }
}

#[cfg(not(target_os = "windows"))]
#[test]
fn opencode_v2_npm_upgrade_keeps_the_selected_package() {
    let bin = "/home/test/.nvm/versions/node/v24/bin/opencode";
    let real = "/home/test/.nvm/versions/node/v24/lib/node_modules/@opencode/cli/bin/opencode";
    let command = anchored_command_from_paths("opencode", bin, real).unwrap();
    assert!(command.contains("npm_config_allow_scripts=@opencode/cli"));
    assert!(command.contains("npm i -g @opencode/cli@latest"));
    assert!(!command.contains("opencode-ai"));
}

/// `.shim` 解析：scoop 复制的 shim.exe 与它同名同目录的那份文本文件。清单覆盖
/// 引号 / 无引号、CRLF、BOM、`args =` 行、scoop 根目录自身含 `apps` 段、app 名与
/// 命令名不同，以及认不出的形态（认不出必须返回 None，不许猜）。
#[test]
fn scoop_app_parsed_from_shim_text() {
    let cases: [(&str, Option<&str>); 12] = [
        // scoop 当前写法：一行 `path = "<真身>"`，引号内经 current junction 指向版本目录
        (
            "path = \"D:\\settings\\Scoop\\apps\\claude-code\\current\\claude.exe\"\r\n",
            Some("claude-code"),
        ),
        // PowerShell 5.1 的 Set-Content -Encoding UTF8 会带 BOM（旧版本 scoop）
        (
            "\u{feff}path = \"C:\\scoop\\apps\\codex\\current\\codex.exe\"\r\n",
            Some("codex"),
        ),
        // `scoop shim add` / 带参数的 shim 会多一行 `args = ...`
        (
            "path = \"C:/scoop/apps/pi-coding-agent/current/pi.exe\"\r\nargs = --foo\r\n",
            Some("pi-coding-agent"),
        ),
        // 无引号
        (
            "path = D:\\scoop\\apps\\oh-my-pi\\current\\omp.exe\n",
            Some("oh-my-pi"),
        ),
        // app 名与命令名不同（实测 opencode2 / oh-my-pi / claude-code）
        (
            "path = \"D:\\scoop\\apps\\opencode2\\current\\opencode.exe\"\r\n",
            Some("opencode2"),
        ),
        // scoop 根目录自己就叫 apps：只能认 `<app>` 后紧跟 current 的那个窗口
        (
            "path = \"D:\\apps\\Scoop\\apps\\oh-my-pi\\current\\omp.exe\"\r\n",
            Some("oh-my-pi"),
        ),
        // 目录形态（shim 指向 current 本身）
        (
            "path = \"D:\\scoop\\apps\\gemini-cli\\current\"\r\n",
            Some("gemini-cli"),
        ),
        // 版本目录 / NO_JUNCTION 布局：没有 current 段，认不出就交回既有判定
        (
            "path = \"D:\\scoop\\apps\\codex\\0.170.0\\codex.exe\"\r\n",
            None,
        ),
        // npm 全局包的入口：不是 scoop app
        (
            "path = \"C:\\Users\\me\\AppData\\Roaming\\npm\\codex.cmd\"\r\n",
            None,
        ),
        // scoop 自带 node 下 npm i -g 的入口：解析只能说「文件属于 apps\nodejs24」，
        // 真正拦住它的是 `scoop_shim_app` 要求同名 `.shim` 存在（见 fs 测试）。
        (
            "path = \"D:\\scoop\\apps\\nodejs24\\current\\bin\\dsh.cmd\"\r\n",
            Some("nodejs24"),
        ),
        // 只有 args 行 / 空内容
        ("args = --foo\r\n", None),
        ("", None),
    ];
    for (text, expected) in cases {
        assert_eq!(
            scoop_app_from_shim_text(text).as_deref(),
            expected,
            "{text:?}"
        );
    }
    // `pathology = x` 不能当成 path 行
    assert_eq!(scoop_app_from_shim_text("pathology = x\n"), None);
}

#[cfg(target_os = "windows")]
mod windows {
    use super::super::*;

    fn setup_sibling(
        subdir: &str,
        entry: &str,
        siblings: &[&str],
    ) -> (tempfile::TempDir, std::path::PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let sub = if subdir.is_empty() {
            dir.path().to_path_buf()
        } else {
            dir.path().join(subdir)
        };
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(entry), "").unwrap();
        for s in siblings {
            std::fs::write(sub.join(s), "").unwrap();
        }
        let bin_path = sub.join(entry).to_string_lossy().to_string();
        (dir, sub, bin_path)
    }

    #[test]
    fn win_quote_path_for_batch_handles_metacharacters_and_percent() {
        for (input, expected) in [
            (r"C:\Users\me\npm.cmd", r"C:\Users\me\npm.cmd"),
            (
                r"C:\Program Files\nodejs\npm.cmd",
                r#""C:\Program Files\nodejs\npm.cmd""#,
            ),
            (r"C:\Tools&Dev\npm.cmd", r#""C:\Tools&Dev\npm.cmd""#),
            (r"C:\Foo(x86)\npm.cmd", r#""C:\Foo(x86)\npm.cmd""#),
            (r"C:\foo^bar\npm.cmd", r#""C:\foo^bar\npm.cmd""#),
            // `%` 经历 .bat + call 两轮展开须 4 倍转义，且纯 `%` 路径不额外加引号
            (r"C:\path%foo%\npm.cmd", r"C:\path%%%%foo%%%%\npm.cmd"),
            (r"C:\my %dir%\npm.cmd", r#""C:\my %%%%dir%%%%\npm.cmd""#),
        ] {
            assert_eq!(win_quote_path_for_batch(input), expected, "{input}");
        }
    }

    #[test]
    fn sibling_bin_with_ext_respects_extension_priority() {
        let dir = tempfile::tempdir().unwrap();
        let npm_cmd = dir.path().join("npm.cmd");
        let npm_exe = dir.path().join("npm.exe");
        let volta_exe = dir.path().join("volta.exe");
        std::fs::write(&npm_cmd, "").unwrap();
        std::fs::write(&npm_exe, "").unwrap();
        std::fs::write(&volta_exe, "").unwrap();

        let codex = dir.path().join("codex.cmd").to_string_lossy().to_string();
        assert_eq!(
            sibling_bin_with_ext(&codex, "npm", &["cmd", "exe"]).as_deref(),
            Some(npm_cmd.to_string_lossy().as_ref())
        );
        assert_eq!(
            sibling_bin_with_ext(&codex, "volta", &["exe", "cmd"]).as_deref(),
            Some(volta_exe.to_string_lossy().as_ref())
        );
        assert!(sibling_bin_with_ext(&codex, "pnpm", &["cmd", "exe"]).is_none());
        assert!(sibling_bin_with_ext("codex.cmd", "npm", &["cmd"]).is_none());
    }

    #[test]
    fn windows_anchored_upgrade_channels() {
        let (_dir, sub, bin_path) = setup_sibling("Volta", "codex.cmd", &["volta.exe"]);
        let volta = win_quote_path_for_batch(&format!("{}\\volta.exe", sub.to_string_lossy()));
        assert_eq!(
            anchored_command_from_paths("codex", &bin_path, &bin_path).as_deref(),
            Some(format!("{volta} install @openai/codex").as_str())
        );

        let (_dir, sub, bin_path) = setup_sibling("pnpm", "opencode.cmd", &["pnpm.cmd"]);
        let pnpm = win_quote_path_for_batch(&format!("{}\\pnpm.cmd", sub.to_string_lossy()));
        assert_eq!(
            anchored_command_from_paths("opencode", &bin_path, &bin_path).as_deref(),
            Some(format!("{pnpm} add -g opencode-ai@latest").as_str())
        );
        // OpenCode 2 的 shim 指向 @opencode/cli；装 opencode-ai 会被 pnpm 静默顶掉入口。
        std::fs::write(
            &bin_path,
            "@\"%~dp0\\global\\5\\node_modules\\@opencode\\cli\\bin\\opencode.exe\" %*",
        )
        .unwrap();
        assert_eq!(
            anchored_command_from_paths("opencode", &bin_path, &bin_path).as_deref(),
            Some(format!("{pnpm} add -g @opencode/cli@latest").as_str())
        );

        let (_dir, sub, bin_path) = setup_sibling("v22.19.0", "mcode.cmd", &["npm.cmd"]);
        let npm = win_quote_path_for_batch(&format!("{}\\npm.cmd", sub.to_string_lossy()));
        assert_eq!(
            anchored_command_from_paths("mcode", &bin_path, &bin_path).as_deref(),
            Some(
                format!(
                    "{npm} i -g @minimax-ai/code@latest{}",
                    tool_spec("mcode").npm_install_args
                )
                .as_str()
            )
        );

        // Standalone CLI without sibling manager falls back to self-update only.
        let (_dir, _sub, bin_path) = setup_sibling("", "claude.cmd", &[]);
        assert_eq!(
            anchored_command_from_paths("claude", &bin_path, &bin_path).as_deref(),
            Some(format!("{} update", win_quote_path_for_batch(&bin_path)).as_str())
        );

        // Grok native uses PowerShell fallback without `|| call` or npm.
        let (_dir, _sub, bin_path) = setup_sibling(".grok/bin", "grok.exe", &["npm.cmd"]);
        let grok = anchored_command_from_paths("grok", &bin_path, &bin_path).unwrap();
        assert_eq!(
            grok,
            format!(
                "{} update || {}",
                win_quote_path_for_batch(&bin_path),
                grok_install_windows_command()
            )
        );
        assert!(!grok.contains("|| call") && !grok.contains("npm"), "{grok}");
    }

    #[test]
    fn windows_installer_update_commands_escape_single_quotes() {
        let (_dir, sub, bin_path) =
            setup_sibling(".minimax-code", "mcode.cmd", &["mcode.ps1", "npm.cmd"]);
        let mcode = anchored_command_from_paths("mcode", &bin_path, &bin_path).unwrap();
        assert_eq!(
            mcode,
            mcode_installer_update_command(&sub.to_string_lossy())
        );
        assert!(!mcode.contains("npm"), "{mcode}");

        let mcode_quoted = mcode_installer_update_command(r"C:\Users\o'brien\.minimax-code");
        let expected_mcode = powershell_encoded_command(
                "$env:MCODE_INSTALL_DIR = 'C:\\Users\\o''brien\\.minimax-code'; irm https://filecdn.minimax.chat/public/install.ps1 | iex",
            );
        assert_eq!(
            mcode_quoted.split_once("-EncodedCommand ").map(|(_, e)| e),
            Some(expected_mcode.as_str())
        );

        let codex_bin = r"C:\Users\o'brien\AppData\Local\Programs\OpenAI\Codex\bin\codex.exe";
        let codex_real = r"\\?\C:\Users\o'brien\.codex\packages\standalone\releases\0.157.0-x86_64-pc-windows-msvc\bin\codex.exe";
        let codex = anchored_command_from_paths("codex", codex_bin, codex_real).unwrap();
        let expected_codex = powershell_encoded_command(
                "$env:CODEX_NON_INTERACTIVE = '1'; $env:CODEX_INSTALL_DIR = 'C:\\Users\\o''brien\\AppData\\Local\\Programs\\OpenAI\\Codex\\bin'; $env:CODEX_HOME = 'C:\\Users\\o''brien\\.codex'; irm https://chatgpt.com/codex/install.ps1 | iex",
            );
        assert_eq!(
            codex.split_once("-EncodedCommand ").map(|(_, e)| e),
            Some(expected_codex.as_str())
        );
        assert!(!codex.contains("npm"), "{codex}");
    }

    #[test]
    fn windows_full_batch_line_for_percent_path_uses_quadruple_escape() {
        let (_dir, sub, bin_path) = setup_sibling("path%foo%", "codex.cmd", &["npm.cmd"]);
        let anchored = anchored_command_from_paths("codex", &bin_path, &bin_path).unwrap();
        let batch_line = format!("call {anchored}");
        let npm_full = format!("{}\\npm.cmd", sub.to_string_lossy());
        assert_eq!(
            batch_line,
            format!(
                "call {} i -g @openai/codex@latest",
                win_quote_path_for_batch(&npm_full)
            )
        );
        assert!(batch_line.contains("%%%%foo%%%%"), "{batch_line}");
        assert!(!batch_line.contains("path%foo%"), "{batch_line}");
    }

    /// 造一个 scoop 布局：`<root>\shims\<cmd>.exe`（MZ 头，等同 scoop 复制的 shim.exe）
    /// 加同名的 `.shim` 与 sibling `npm.cmd`（scoop 的 node app 会留下它）。scoop 只给
    /// exe 目标写 `.shim`（lib/core.ps1 的 shim 函数），内容一行 `path = "<真身>"`，
    /// 真身形如 `<root>\apps\<app>\current\<cmd>.exe`。
    fn setup_scoop_shim(
        app: &str,
        cmd: &str,
        with_scoop_cli: bool,
    ) -> (tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let shims = dir.path().join("shims");
        std::fs::create_dir_all(&shims).unwrap();
        let launcher = shims.join(format!("{cmd}.exe"));
        std::fs::write(&launcher, [0x4d, 0x5a, 0x90, 0x00]).unwrap();
        let target = dir
            .path()
            .join("apps")
            .join(app)
            .join("current")
            .join(format!("{cmd}.exe"));
        std::fs::write(
            shims.join(format!("{cmd}.shim")),
            format!("path = \"{}\"\r\n", target.display()),
        )
        .unwrap();
        std::fs::write(shims.join("npm.cmd"), "").unwrap();
        let scoop = shims.join("scoop.cmd");
        if with_scoop_cli {
            std::fs::write(&scoop, "").unwrap();
        }
        (
            dir,
            launcher.to_string_lossy().to_string(),
            scoop.to_string_lossy().to_string(),
        )
    }

    fn tool_install(path: &str) -> ToolInstallation {
        ToolInstallation {
            path: path.to_string(),
            version: Some("1.0.0".to_string()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: infer_install_source(Path::new(path)).to_string(),
            is_path_default: true,
            real: Path::new(path).to_path_buf(),
        }
    }

    /// #9789：scoop 渠道必须走 `scoop update <app>`。app 名取自 `.shim` 的真身路径
    /// （claude → claude-code、omp → oh-my-pi），不能从命令名猜；有 official_update
    /// 的工具（claude / omp）不得先跑自更新——它们的自更新本质是 npm i -g。
    /// 安装清单没列 scoop 的工具（omp / pi / kimi 等）同样要能升级。
    #[test]
    fn scoop_channel_updates_through_scoop_not_npm() {
        for (tool, app) in [
            ("claude", "claude-code"),
            ("opencode", "opencode"),
            ("omp", "oh-my-pi"),
            ("pi", "pi-coding-agent"),
            ("kimi", "kimi-code"),
            ("agy", "antigravity-cli"),
            ("copilot", "copilot-cli"),
            ("qoder", "qoder-cli"),
            ("grok", "grok-cli"),
        ] {
            let (_dir, bin, scoop) = setup_scoop_shim(app, tool, true);
            let expected = format!("{} update {app}", win_quote_path_for_batch(&scoop));
            assert_eq!(
                anchored_command_from_paths(tool, &bin, &bin).as_deref(),
                Some(expected.as_str()),
                "{tool}"
            );
            assert_eq!(
                resolve_update_command(tool, &[tool_install(&bin)]),
                UpdateCommand::Anchored(expected),
                "{tool}"
            );
        }
    }

    #[test]
    fn scoop_selected_plan_updates_through_scoop_and_blocks_missing_cli() {
        let (_dir, bin, scoop) = setup_scoop_shim("claude-code", "claude", true);
        let plan = plan_selected_tool_update("claude", &tool_install(&bin)).unwrap();
        assert_eq!(plan.source, "scoop");
        assert_eq!(
            plan.command,
            format!("{} update claude-code", win_quote_path_for_batch(&scoop))
        );

        let (_dir, missing_bin, _scoop) = setup_scoop_shim("claude-code", "claude", false);
        assert!(plan_selected_tool_update("claude", &tool_install(&missing_bin)).is_none());

        let (_dir, omp_bin, scoop) = setup_scoop_shim("oh-my-pi", "omp", true);
        let plan = plan_selected_tool_update("omp", &tool_install(&omp_bin)).unwrap();
        assert_eq!(
            plan.command,
            format!("{} update oh-my-pi", win_quote_path_for_batch(&scoop))
        );
    }

    /// codex 没有 official_update：修前会直接落到 sibling npm（#7650 的回潮）。
    #[test]
    fn scoop_channel_updates_codex_through_scoop_not_npm() {
        let (_dir, bin, scoop) = setup_scoop_shim("codex", "codex", true);
        let command = resolve_update_command("codex", &[tool_install(&bin)]);
        let expected = format!("{} update codex", win_quote_path_for_batch(&scoop));
        assert_eq!(command, UpdateCommand::Anchored(expected.clone()));
        assert!(!expected.contains("npm"), "{expected}");
    }

    /// #7650 的护栏不能被削弱：认出是 scoop 但 `scoop.cmd` 不在时，既不回 npm
    /// 也不跑自更新，仍然走 unmanaged 提示（不执行）。
    #[test]
    fn scoop_owned_without_scoop_cli_stays_unmanaged() {
        for tool in ["claude", "codex", "omp"] {
            let (_dir, bin, _scoop) = setup_scoop_shim("claude-code", "claude", false);
            assert_eq!(
                resolve_update_command(tool, &[tool_install(&bin)]),
                UpdateCommand::Unmanaged,
                "{tool}"
            );
        }
    }

    /// 没有 `.shim` 的原生可执行文件（哪怕整个目录叫 scoop）仍按 #7650 跳过，
    /// 不能因为路径里带 `/scoop/` 就当成 scoop app。
    #[test]
    fn native_install_without_shim_stays_unmanaged() {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir
            .path()
            .join("scoop")
            .join("apps")
            .join("gemini-cli")
            .join("current");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let bin = bin_dir.join("gemini.exe");
        std::fs::write(&bin, [0x4d, 0x5a, 0x90, 0x00]).unwrap();
        assert_eq!(
            resolve_update_command("gemini", &[tool_install(bin.to_string_lossy().as_ref())]),
            UpdateCommand::Unmanaged
        );
    }

    /// scoop 自带 node 里 `npm i -g` 装的 CLI 只有 `.cmd`、没有 `.shim`：渠道判成
    /// scoop 也只说明「node 装在 scoop 里」，升级仍锚定 sibling npm（#9789 的硬约束）。
    #[test]
    fn npm_global_inside_scoop_node_keeps_npm_channel() {
        let (_dir, _sub, bin) =
            setup_sibling("scoop/apps/nodejs24/current/bin", "dsh.cmd", &["npm.cmd"]);
        let command = resolve_update_command("dsh", &[tool_install(&bin)]);
        assert!(
            matches!(
                &command,
                UpdateCommand::Anchored(c)
                    if c.contains("npm") && c.contains("i -g @deepseek-ai/dsh@latest")
            ),
            "{command:?}"
        );
    }

    #[test]
    fn wsl_action_line_quotes_unix_installer_without_pipefail() {
        let line = build_wsl_tool_action_line("Ubuntu", HERMES_INSTALL_UNIX, None, None)
            .expect("valid WSL command line");
        // --exec 跳过 WSL 默认 shell，载荷里的 $ 不会被提前展开（#8110）
        assert!(
            line.starts_with("wsl.exe -d Ubuntu --exec sh -c "),
            "{line}"
        );

        let explicit =
            build_wsl_tool_action_line("Ubuntu", HERMES_INSTALL_UNIX, Some("bash"), None)
                .expect("valid WSL command line");
        assert!(
            explicit.starts_with("wsl.exe -d Ubuntu --exec bash -lic "),
            "{explicit}"
        );
        assert!(!line.contains("| bash") && line.contains(" -o $tmp && bash $tmp"));
    }
}

#[test]
fn pnpm_only_claude_upgrades_via_pnpm_not_claude_update_or_npm() {
    let write_fixture_pnpm = |dir: &Path, script_body: &str| {
        #[cfg(windows)]
        {
            let path = dir.join("pnpm.cmd");
            std::fs::write(&path, format!("{script_body}\r\n")).unwrap();
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("pnpm");
            std::fs::write(&path, format!("#!/bin/sh\n{script_body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    };
    let version_script = |version: &str| {
        #[cfg(windows)]
        {
            format!("@echo {version}")
        }
        #[cfg(not(windows))]
        {
            format!("echo {version}")
        }
    };
    let failing_script = || {
        #[cfg(windows)]
        {
            "@exit /b 1"
        }
        #[cfg(not(windows))]
        {
            "exit 1"
        }
    };

    // pnpm 10 (without pnpm-workspace.yaml) uses global/5/.pnpm/... and adds --allow-build.
    let temp = tempfile::tempdir().unwrap();
    let pnpm_home = temp.path().join("pnpm10");
    let pnpm_layout = pnpm_home.join("global/5");
    let claude_pkg = pnpm_layout.join("node_modules/@anthropic-ai/claude-code");
    let opencode_pkg = pnpm_layout.join("node_modules/opencode-ai");
    let codex_pkg = pnpm_layout.join("node_modules/@openai/codex");
    std::fs::create_dir_all(&claude_pkg).unwrap();
    std::fs::create_dir_all(&opencode_pkg).unwrap();
    std::fs::create_dir_all(&codex_pkg).unwrap();
    std::fs::write(
                pnpm_layout.join("package.json"),
                r#"{"dependencies":{"@anthropic-ai/claude-code":"2.1.341","opencode-ai":"1.19.5","@openai/codex":"0.50.0"}}"#,
            )
            .unwrap();
    std::fs::write(
        claude_pkg.join("package.json"),
        r#"{"name":"@anthropic-ai/claude-code","version":"2.1.341"}"#,
    )
    .unwrap();
    std::fs::write(
        opencode_pkg.join("package.json"),
        r#"{"name":"opencode-ai","version":"1.19.5"}"#,
    )
    .unwrap();
    std::fs::write(
        codex_pkg.join("package.json"),
        r#"{"name":"@openai/codex","version":"0.50.0"}"#,
    )
    .unwrap();
    let real_cli = claude_pkg.join("cli.js");
    let real_oc = opencode_pkg.join("bin/opencode");
    let real_codex = codex_pkg.join("bin/codex.js");
    std::fs::create_dir_all(real_oc.parent().unwrap()).unwrap();
    std::fs::create_dir_all(real_codex.parent().unwrap()).unwrap();
    std::fs::write(&real_cli, "console.log('claude')").unwrap();
    std::fs::write(&real_oc, "console.log('opencode')").unwrap();
    std::fs::write(&real_codex, "console.log('codex')").unwrap();
    write_fixture_pnpm(&pnpm_home, &version_script("10.34.10"));

    let claude_launcher = pnpm_home.join(if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    });
    std::fs::write(
                &claude_launcher,
                r#"@"%basedir%\global\5\.pnpm\@anthropic-ai+claude-code@2.1.341\node_modules\@anthropic-ai\claude-code\cli.js" %*"#,
            )
            .unwrap();
    let claude_inst = ToolInstallation {
        path: claude_launcher.to_string_lossy().into_owned(),
        real: claude_launcher.canonicalize().unwrap(),
        version: Some("2.1.341".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: "pnpm".into(),
        is_path_default: true,
    };
    let plan = plan_selected_tool_update_for_version("claude", &claude_inst, Some("2.1.350"))
        .expect("pnpm 10 claude update plan");
    assert_eq!(plan.source, "pnpm");
    assert!(
        plan.command.contains(
            "add -g --allow-build=@anthropic-ai/claude-code @anthropic-ai/claude-code@2.1.350"
        ) || plan.command.contains(
            "add -g --allow-build=@anthropic-ai/claude-code '@anthropic-ai/claude-code@2.1.350'"
        ),
        "{}",
        plan.command
    );
    assert!(!plan.command.contains("claude update"), "{}", plan.command);
    assert!(!plan.command.contains("npm "), "{}", plan.command);
    assert_eq!(
        resolve_update_command("claude", std::slice::from_ref(&claude_inst)),
        UpdateCommand::Anchored(plan.command.replace("2.1.350", "latest"))
    );

    let oc_launcher = pnpm_home.join(if cfg!(windows) {
        "opencode.cmd"
    } else {
        "opencode"
    });
    std::fs::write(
                &oc_launcher,
                r#"@"%basedir%\global\5\.pnpm\opencode-ai@1.19.5\node_modules\opencode-ai\bin\opencode" %*"#,
            )
            .unwrap();
    let oc_inst = ToolInstallation {
        path: oc_launcher.to_string_lossy().into_owned(),
        real: oc_launcher.canonicalize().unwrap(),
        version: Some("1.19.5".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: "pnpm".into(),
        is_path_default: true,
    };
    let oc_plan = plan_selected_tool_update_for_version("opencode", &oc_inst, Some("1.19.6"))
        .expect("pnpm 10 opencode update plan");
    assert!(
        oc_plan
            .command
            .contains("add -g --allow-build=opencode-ai opencode-ai@1.19.6")
            || oc_plan
                .command
                .contains("add -g --allow-build=opencode-ai 'opencode-ai@1.19.6'"),
        "{}",
        oc_plan.command
    );

    let codex_launcher = pnpm_home.join(if cfg!(windows) { "codex.cmd" } else { "codex" });
    std::fs::write(
                &codex_launcher,
                r#"@"%basedir%\global\5\.pnpm\@openai+codex@0.50.0\node_modules\@openai\codex\bin\codex.js" %*"#,
            )
            .unwrap();
    let codex_inst = ToolInstallation {
        path: codex_launcher.to_string_lossy().into_owned(),
        real: codex_launcher.canonicalize().unwrap(),
        version: Some("0.50.0".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: "pnpm".into(),
        is_path_default: true,
    };

    // pnpm 9 does not recognize --allow-build, so omit it.
    write_fixture_pnpm(&pnpm_home, &version_script("9.15.4"));
    let v9_plan = plan_selected_tool_update_for_version("claude", &claude_inst, Some("2.1.350"))
        .expect("pnpm 9 claude update plan");
    assert!(
        !v9_plan.command.contains("--allow-build"),
        "{}",
        v9_plan.command
    );
    assert!(
        v9_plan
            .command
            .contains("add -g @anthropic-ai/claude-code@2.1.350")
            || v9_plan
                .command
                .contains("add -g '@anthropic-ai/claude-code@2.1.350'"),
        "{}",
        v9_plan.command
    );

    // When pnpm --version probe fails, refuse auto-upgrade for build-script packages
    // rather than dropping --allow-build; packages without build scripts still upgrade.
    write_fixture_pnpm(&pnpm_home, failing_script());
    assert!(
        plan_selected_tool_update_for_version("claude", &claude_inst, Some("2.1.350")).is_none()
    );
    assert_eq!(
        resolve_update_command("claude", std::slice::from_ref(&claude_inst)),
        UpdateCommand::Unmanaged
    );
    assert!(plan_selected_tool_update_for_version("opencode", &oc_inst, Some("1.19.6")).is_none());
    assert_eq!(
        resolve_update_command("opencode", std::slice::from_ref(&oc_inst)),
        UpdateCommand::Unmanaged
    );
    let codex_plan = plan_selected_tool_update_for_version("codex", &codex_inst, Some("0.51.0"))
        .expect("non-build-script package should still upgrade if probe fails");
    assert_eq!(codex_plan.source, "pnpm");
    assert!(
        codex_plan.command.contains("add -g @openai/codex@0.51.0")
            || codex_plan.command.contains("add -g '@openai/codex@0.51.0'"),
        "{}",
        codex_plan.command
    );

    // pnpm 11/12 layout: launchers live in <PNPM_HOME>/bin and store in symlinked global/v11/<hash>.
    let v11_home = temp.path().join("pnpm11");
    let v11_bin = v11_home.join("bin");
    let v11_dir = v11_home.join("global/v11");
    let v11_hash = v11_dir.join("abc123def");
    #[cfg(unix)]
    let v11_store = {
        let target = temp.path().join("pnpm11-store/abc123def");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&v11_dir).unwrap();
        std::os::unix::fs::symlink(&target, &v11_hash).unwrap();
        target
    };
    #[cfg(not(unix))]
    let v11_store = {
        std::fs::create_dir_all(&v11_hash).unwrap();
        v11_hash.clone()
    };
    let v11_pkg = v11_store.join("node_modules/@anthropic-ai/claude-code");
    std::fs::create_dir_all(&v11_bin).unwrap();
    std::fs::create_dir_all(&v11_pkg).unwrap();
    std::fs::write(
        v11_store.join("package.json"),
        r#"{"dependencies":{"@anthropic-ai/claude-code":"2.1.341"}}"#,
    )
    .unwrap();
    std::fs::write(
        v11_pkg.join("package.json"),
        r#"{"name":"@anthropic-ai/claude-code","version":"2.1.341"}"#,
    )
    .unwrap();
    let v11_real = v11_pkg.join("cli.js");
    std::fs::write(&v11_real, "console.log('claude')").unwrap();
    write_fixture_pnpm(&v11_bin, &version_script("11.29.1"));
    let v11_launcher = v11_bin.join(if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    });
    std::fs::write(
                &v11_launcher,
                r#"@"%basedir%\..\global\v11\abc123def\.pnpm\@anthropic-ai+claude-code@2.1.341\node_modules\@anthropic-ai\claude-code\cli.js" %*"#,
            )
            .unwrap();
    let v11_inst = ToolInstallation {
        path: v11_launcher.to_string_lossy().into_owned(),
        real: v11_launcher.canonicalize().unwrap(),
        version: Some("2.1.341".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: "pnpm".into(),
        is_path_default: false,
    };
    let v11_plan = plan_selected_tool_update_for_version("claude", &v11_inst, Some("2.1.350"))
        .expect("pnpm 11/12 claude update plan");
    assert_eq!(v11_plan.source, "pnpm");
    assert!(
        v11_plan
            .command
            .contains(&format!("PNPM_HOME={}", v11_home.display()))
            || v11_plan
                .command
                .contains(&format!("PNPM_HOME='{}'", v11_home.display())),
        "{}",
        v11_plan.command
    );
    assert!(
        v11_plan.command.contains(&v11_bin.display().to_string()),
        "{}",
        v11_plan.command
    );
    assert!(
        v11_plan
            .command
            .contains("--allow-build=@anthropic-ai/claude-code"),
        "{}",
        v11_plan.command
    );
    assert_eq!(
        resolve_update_command("claude", &[v11_inst]),
        UpdateCommand::Anchored(v11_plan.command.replace("2.1.350", "latest"))
    );
}

#[cfg(not(target_os = "windows"))]
#[test]
fn probe_pnpm_path_merges_login_shell_path_for_gui_launches() {
    let path = probe_pnpm_path(
        Path::new("/pnpm/bin"),
        std::ffi::OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin"),
        Some("/opt/homebrew/bin:/nvm/bin:/usr/bin"),
    );
    assert_eq!(
        path,
        std::ffi::OsStr::new("/pnpm/bin:/opt/homebrew/bin:/nvm/bin:/usr/bin:/bin:/usr/sbin:/sbin")
    );
}

#[test]
fn yarn_global_command_includes_prefix_when_launcher_is_in_bin() {
    let temp = tempfile::tempdir().unwrap();
    let prefix = temp.path().join("yarn-prefix");
    let launcher = prefix.join("bin").join(if cfg!(windows) {
        "opencode.cmd"
    } else {
        "opencode"
    });
    let yarn = temp
        .path()
        .join(if cfg!(windows) { "yarn.cmd" } else { "yarn" });
    let global_dir = temp.path().join("yarn-global");
    let cmd = render_yarn_global_command(&global_dir, &launcher, &yarn, "global add x")
        .expect("yarn command");
    assert!(cmd.contains("--global-folder"), "{cmd}");
    assert!(
        cmd.contains(&format!("--prefix {}", prefix.display()))
            || cmd.contains(&format!("--prefix '{}'", prefix.display()))
            || cmd.contains(&format!("--prefix \"{}\"", prefix.display())),
        "{cmd}"
    );
}

#[test]
fn npm_prerelease_copy_updates_only_to_a_pinned_prerelease() {
    assert!(pinned_prerelease_update(
        Some("0.2.1-rc.5"),
        Some("0.3.0-rc.4")
    ));
    assert!(!pinned_prerelease_update(Some("0.2.1-rc.5"), Some("0.3.0")));
    assert!(!pinned_prerelease_update(Some("0.2.1"), Some("0.3.0-rc.4")));
    assert!(!pinned_prerelease_update(Some("0.2.1-rc.5"), None));

    let temp = tempfile::tempdir().unwrap();
    let package = "@deepseek-ai/dsh";
    let prefix = temp.path().join("prefix");
    let bin = if cfg!(windows) {
        prefix.clone()
    } else {
        prefix.join("bin")
    };
    let pkg_dir = if cfg!(windows) {
        prefix.join("node_modules").join(package)
    } else {
        prefix.join("lib/node_modules").join(package)
    };
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        serde_json::json!({"name": package, "version": "0.2.1-rc.5"}).to_string(),
    )
    .unwrap();
    let entry_js = pkg_dir.join("cli.js");
    std::fs::write(&entry_js, "console.log('ok')").unwrap();
    let launcher = bin.join(if cfg!(windows) {
        format!("{}.cmd", super::super::tool_executable("dsh"))
    } else {
        super::super::tool_executable("dsh").to_string()
    });
    std::fs::write(
        &launcher,
        format!("@\"%~dp0\\node_modules\\{package}\\cli.js\" %*\r\n"),
    )
    .unwrap();
    std::fs::write(
        bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
        "fixture npm",
    )
    .unwrap();
    let real = if cfg!(windows) {
        launcher.canonicalize().unwrap()
    } else {
        entry_js.canonicalize().unwrap()
    };
    let inst = ToolInstallation {
        path: launcher.to_string_lossy().into_owned(),
        real,
        version: Some("0.2.1-rc.5".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: "npm".into(),
        is_path_default: true,
    };

    // Unpinned @latest and a stable target could leave the prerelease channel.
    assert!(plan_selected_tool_update("dsh", &inst).is_none());
    assert!(plan_selected_tool_update_for_version("dsh", &inst, Some("0.3.0")).is_none());
    assert_eq!(
        resolve_update_command("dsh", std::slice::from_ref(&inst)),
        UpdateCommand::Unmanaged
    );

    let plan = plan_selected_tool_update_for_version("dsh", &inst, Some("0.3.0-rc.4"))
        .expect("a pinned prerelease target is plannable");
    assert_eq!(plan.source, "npm");
    assert_eq!(plan.target_version.as_deref(), Some("0.3.0-rc.4"));
    assert!(
        plan.command.contains("@deepseek-ai/dsh@0.3.0-rc.4"),
        "{}",
        plan.command
    );
    assert!(!plan.command.contains("@latest"), "{}", plan.command);
}

#[test]
fn custom_npm_prefix_updates_in_place_without_sibling_npm() {
    let temp = tempfile::tempdir().unwrap();
    for (tool, package) in [
        ("copilot", "@github/copilot"),
        ("gemini", "@google/gemini-cli"),
        ("codex", "@openai/codex"),
        ("claude", "@anthropic-ai/claude-code"),
        ("dsh", "@deepseek-ai/dsh"),
        ("codebuddy", "@tencent-ai/codebuddy-code"),
        ("qoder", "@qoder-ai/qodercli"),
    ] {
        let prefix = temp.path().join("custom tools").join(tool);
        let bin = if cfg!(windows) {
            prefix.clone()
        } else {
            prefix.join("bin")
        };
        let pkg_dir = if cfg!(windows) {
            prefix.join("node_modules").join(package)
        } else {
            prefix.join("lib/node_modules").join(package)
        };
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            serde_json::json!({"name": package, "version": "1.0.0"}).to_string(),
        )
        .unwrap();
        let entry_js = pkg_dir.join("cli.js");
        std::fs::write(&entry_js, "console.log('ok')").unwrap();
        let launcher = bin.join(if cfg!(windows) {
            format!("{}.cmd", super::super::tool_executable(tool))
        } else {
            super::super::tool_executable(tool).to_string()
        });
        std::fs::write(
            &launcher,
            format!("@\"%~dp0\\node_modules\\{package}\\cli.js\" %*\r\n"),
        )
        .unwrap();
        let real = if cfg!(windows) {
            launcher.canonicalize().unwrap()
        } else {
            entry_js.canonicalize().unwrap()
        };
        let inst = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real,
            version: Some("1.0.0".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "npm".into(),
            is_path_default: true,
        };
        let has_host_npm = locate_default_tool(
            "npm",
            CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
        )
        .is_ok();
        if has_host_npm {
            let plan = plan_selected_tool_update(tool, &inst)
                .unwrap_or_else(|| panic!("{tool} custom prefix plan should exist"));
            assert_eq!(plan.source, "npm");
            assert!(
                plan.command.contains("--prefix"),
                "{tool}: {}",
                plan.command
            );
            assert!(
                plan.command.contains(&prefix.display().to_string()),
                "{tool}: {}",
                plan.command
            );
            assert_eq!(
                resolve_update_command(tool, std::slice::from_ref(&inst)),
                UpdateCommand::Anchored(plan.command)
            );
        } else {
            assert_eq!(
                resolve_update_command(tool, std::slice::from_ref(&inst)),
                UpdateCommand::Unmanaged
            );
        }

        // Also verify with a sibling npm present so the --prefix path is guaranteed
        // even in minimal environments without a host npm on PATH.
        std::fs::write(
            bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
            "fixture npm",
        )
        .unwrap();
        let sibling_plan = plan_selected_tool_update(tool, &inst).unwrap();
        assert!(sibling_plan.command.contains("--prefix"));
        assert!(sibling_plan.command.contains(&prefix.display().to_string()));
        assert_eq!(
            resolve_update_command(tool, &[inst]),
            UpdateCommand::Anchored(sibling_plan.command)
        );
    }
}

#[test]
fn unmanaged_external_managers_and_custom_scripts_stay_unmanaged() {
    let temp = tempfile::tempdir().unwrap();
    let script = temp.path().join(if cfg!(windows) {
        "custom/copilot.cmd"
    } else {
        "custom/copilot"
    });
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, "echo custom").unwrap();
    for source in ["winget", "choco", "nix", "macports", "desktop", "system"] {
        let inst = ToolInstallation {
            path: script.to_string_lossy().into_owned(),
            real: script.clone(),
            version: Some("1.0.0".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: source.into(),
            is_path_default: true,
        };
        assert_eq!(
            resolve_update_command("copilot", &[inst]),
            UpdateCommand::Unmanaged,
            "source={source}"
        );
    }

    let local_bin = temp.path().join("proj/node_modules/.bin/copilot.cmd");
    std::fs::create_dir_all(local_bin.parent().unwrap()).unwrap();
    std::fs::write(&local_bin, "echo local").unwrap();
    let local_inst = ToolInstallation {
        path: local_bin.to_string_lossy().into_owned(),
        real: local_bin.clone(),
        version: Some("1.0.0".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: "npm".into(),
        is_path_default: true,
    };
    assert_eq!(
        resolve_update_command("copilot", &[local_inst]),
        UpdateCommand::Unmanaged
    );
}

#[test]
fn selected_tool_update_command_covers_script_and_native_updaters() {
    let temp = tempfile::tempdir().unwrap();

    let grok = temp
        .path()
        .join(".grok/bin")
        .join(if cfg!(windows) { "grok.exe" } else { "grok" });
    std::fs::create_dir_all(grok.parent().unwrap()).unwrap();
    std::fs::write(&grok, b"MZ\x90\x00").unwrap();
    let (source, cmd) =
        selected_tool_update_command("grok", &grok, &grok, false, None, None).unwrap();
    assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
    assert!(cmd.contains("update"), "{cmd}");

    let mcode_root = temp.path().join(".minimax-code");
    let mcode_launcher = if cfg!(windows) {
        mcode_root.join("mcode.cmd")
    } else {
        mcode_root.join("bin/mcode")
    };
    std::fs::create_dir_all(mcode_launcher.parent().unwrap()).unwrap();
    std::fs::write(&mcode_launcher, "echo mcode").unwrap();
    let (source, cmd) =
        selected_tool_update_command("mcode", &mcode_launcher, &mcode_launcher, false, None, None)
            .unwrap();
    assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
    assert_eq!(
        cmd,
        mcode_installer_update_command(&mcode_root.to_string_lossy())
    );

    let hermes = temp
        .path()
        .join(".hermes/hermes-agent/venv/bin")
        .join(if cfg!(windows) {
            "hermes.exe"
        } else {
            "hermes"
        });
    std::fs::create_dir_all(hermes.parent().unwrap()).unwrap();
    std::fs::write(&hermes, "hermes").unwrap();
    let (source, cmd) =
        selected_tool_update_command("hermes", &hermes, &hermes, false, None, None).unwrap();
    assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
    assert!(cmd.contains("update"), "{cmd}");

    let openclaw = temp.path().join(".openclaw/bin").join(if cfg!(windows) {
        "openclaw.cmd"
    } else {
        "openclaw"
    });
    std::fs::create_dir_all(openclaw.parent().unwrap()).unwrap();
    std::fs::write(&openclaw, "openclaw").unwrap();
    let (source, cmd) =
        selected_tool_update_command("openclaw", &openclaw, &openclaw, false, None, None).unwrap();
    assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
    assert!(cmd.contains("update --yes"), "{cmd}");

    let qoder = temp
        .path()
        .join(".qoder/bin/qodercli")
        .join(if cfg!(windows) {
            "qodercli.exe"
        } else {
            "qodercli"
        });
    std::fs::create_dir_all(qoder.parent().unwrap()).unwrap();
    std::fs::write(&qoder, b"MZ\x90\x00").unwrap();
    let (source, cmd) =
        selected_tool_update_command("qoder", &qoder, &qoder, false, None, None).unwrap();
    assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
    assert!(cmd.contains("update"), "{cmd}");
}

#[test]
#[serial_test::serial]
fn updates_follow_verified_ownership_not_the_install_catalog() {
    let temp = tempfile::tempdir().unwrap();
    let home = crate::test_support::TempUserHome::new();

    // The install catalog does not list Bun for mcode, but Bun verifiably owns this copy.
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
    let mcode_real = bun_global.join("node_modules/@minimax-ai/code/cli.js");
    std::fs::write(&mcode_bun, b"MZ\x90\x00").unwrap();
    std::fs::write(&mcode_real, "").unwrap();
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
    let mcode_inst = ToolInstallation {
        path: mcode_bun.to_string_lossy().into_owned(),
        real: mcode_real.canonicalize().unwrap(),
        version: Some("1.0.0".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: "bun".into(),
        is_path_default: true,
    };
    let plan = plan_selected_tool_update("mcode", &mcode_inst).unwrap();
    assert_eq!(plan.source, "bun");
    assert!(plan.command.contains("@minimax-ai/code@latest"));
    assert_eq!(
        resolve_update_command("mcode", std::slice::from_ref(&mcode_inst)),
        UpdateCommand::Anchored(plan.command)
    );

    // A source label alone proves nothing: without the manager's own records
    // there is no command that would update this copy in place.
    let dummy = temp.path().join("bin/tool");
    std::fs::create_dir_all(dummy.parent().unwrap()).unwrap();
    std::fs::write(&dummy, "#!/bin/sh\n").unwrap();
    let mut cases = vec![
        ("mcode", "pnpm"),
        ("mcode", "yarn"),
        ("dsh", "yarn"),
        ("copilot", "vite"),
        ("omp", "scoop"),
        ("claude", "winget"),
        ("opencode", "choco"),
        ("gemini", "macports"),
        ("hermes", "nix"),
        ("opencode", "mise"),
        ("copilot", "msi"),
        ("claude", "msi"),
        ("codex", "msi"),
    ];
    if cfg!(windows) {
        cases.push(("openclaw", "bun"));
    }
    for (tool, source) in cases {
        let inst = ToolInstallation {
            path: dummy.to_string_lossy().into_owned(),
            real: dummy.clone(),
            version: Some("1.0.0".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: source.into(),
            is_path_default: true,
        };
        assert_eq!(
            resolve_update_command(tool, std::slice::from_ref(&inst)),
            UpdateCommand::Unmanaged,
            "expected Unmanaged for {tool} via {source}"
        );
        assert!(
            plan_selected_tool_update(tool, &inst).is_none(),
            "expected no plan for {tool} via {source}"
        );
    }
}

#[cfg(not(target_os = "windows"))]
#[test]
fn homebrew_updates_every_tool_it_owns() {
    for (tool, entry, kind, token) in [
        (
            "pi",
            "Cellar/pi-coding-agent/1.0/bin/pi",
            "formula",
            "pi-coding-agent",
        ),
        (
            "openclaw",
            "Cellar/openclaw-cli/1.0/bin/openclaw",
            "formula",
            "openclaw-cli",
        ),
        (
            "hermes",
            "Cellar/hermes-agent/1.0/bin/hermes",
            "formula",
            "hermes-agent",
        ),
        (
            "kimi",
            "Cellar/kimi-code/1.0/bin/kimi",
            "formula",
            "kimi-code",
        ),
        ("grok", "Caskroom/grok-build/1.0/grok", "cask", "grok-build"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let brew = root.join("bin/brew");
        let real = root.join(entry);
        let launcher = root.join("bin").join(tool);
        std::fs::create_dir_all(brew.parent().unwrap()).unwrap();
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&brew, "").unwrap();
        std::fs::write(&real, b"\x7fELF").unwrap();
        std::os::unix::fs::symlink(&real, &launcher).unwrap();
        let inst = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            source: infer_install_source_for_install(tool, &launcher, &real).into(),
            real: real.clone(),
            version: Some("1.0.0".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            is_path_default: true,
        };
        assert_eq!(
            resolve_update_command(tool, &[inst]),
            UpdateCommand::Anchored(format!(
                "{} upgrade --{kind} {}",
                shell_single_quote(brew.to_str().unwrap()),
                shell_single_quote(token)
            )),
            "{tool}"
        );
        assert!(
            tool_version::installation_supports_update_check(tool, &launcher, &real, Some("1.0.0")),
            "{tool}"
        );
    }
}

/// 官方安装方式里有几种看不出来源（`system`）：Hermes 脚本写的转发脚本、Linux 的 agy、
/// git 方式装的 OpenClaw。它们自带的 update 原地替换，要能升级；其余认不出的入口仍然
/// 不升级，否则裸 `npm i -g` 会在别处装出第二份。
#[cfg(not(target_os = "windows"))]
#[test]
#[serial_test::serial]
fn unrecognized_launchers_update_only_through_their_own_updater() {
    let home = crate::test_support::TempUserHome::new();
    let bin = home.path().canonicalize().unwrap().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let hermes = format!(
        "#!/bin/sh\nexec {}/.hermes/hermes-agent/.hermes/bin/hermes \"$@\"\n",
        home.path().display()
    );
    for (tool, body, update) in [
        ("hermes", hermes.as_bytes(), Some("update")),
        ("agy", b"\x7fELF".as_slice(), Some("update")),
        (
            "openclaw",
            b"#!/bin/sh\nexec node ~/openclaw/dist/entry.js \"$@\"\n",
            Some("update --yes"),
        ),
        ("codex", b"#!/bin/sh\nexec other \"$@\"\n", None),
        ("gemini", b"#!/bin/sh\nexec other \"$@\"\n", None),
        ("claude", b"#!/bin/sh\nexec other \"$@\"\n", None),
    ] {
        let launcher = bin.join(tool);
        std::fs::write(&launcher, body).unwrap();
        let source = infer_install_source_for_install(tool, &launcher, &launcher);
        assert_eq!(source, if tool == "hermes" { "curl" } else { "system" });
        let inst = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real: launcher.clone(),
            version: Some("1.0.0".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: source.into(),
            is_path_default: true,
        };
        match (resolve_update_command(tool, &[inst]), update) {
            (UpdateCommand::Anchored(command), Some(update)) => {
                assert!(command.ends_with(&format!("/{tool} {update}")), "{command}")
            }
            (UpdateCommand::Unmanaged, None) => {}
            (other, _) => panic!("{tool}: {other:?}"),
        }
        assert_eq!(
            tool_version::installation_supports_update_check(
                tool,
                &launcher,
                &launcher,
                Some("1.0.0")
            ),
            update.is_some(),
            "{tool}"
        );
    }

    // Grok's npm postinstall unpacks a versioned binary next to its link.
    let grok_bin = home.path().canonicalize().unwrap().join(".grok/bin");
    std::fs::create_dir_all(&grok_bin).unwrap();
    let real = grok_bin.join("grok-1.0.92");
    let launcher = grok_bin.join("grok");
    std::fs::write(&real, b"\x7fELF").unwrap();
    std::os::unix::fs::symlink(&real, &launcher).unwrap();
    assert!(tool_version::installation_supports_update_check(
        "grok",
        &launcher,
        &real,
        Some("1.0.92")
    ));
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::serial]
fn windows_copilot_msi_stays_unmanaged_without_update_plan() {
    let temp = tempfile::tempdir().unwrap();
    let _env = crate::test_support::EnvVars::new().set("LOCALAPPDATA", temp.path());
    let exe = temp.path().join("GitHubCopilotCLI").join("copilot.exe");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"MZ\x90\x00").unwrap();
    let real = exe.canonicalize().unwrap();
    let inst = ToolInstallation {
        path: exe.to_string_lossy().into_owned(),
        real,
        version: Some("1.0.100".into()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: infer_install_source_for_install("copilot", &exe, &exe).into(),
        is_path_default: true,
    };
    assert_eq!(inst.source, "msi");
    assert!(plan_selected_tool_update("copilot", &inst).is_none());
    assert!(selected_tool_update_command("copilot", &exe, &inst.real, false, None, None).is_none());
    assert_eq!(
        resolve_update_command("copilot", &[inst]),
        UpdateCommand::Unmanaged
    );
}

#[test]
fn selected_official_update_command_quotes_special_chars_and_strips_verbatim_prefix() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(not(target_os = "windows"))]
    {
        let openclaw = temp.path().join("dir(v2)$x/.openclaw/bin/openclaw");
        std::fs::create_dir_all(openclaw.parent().unwrap()).unwrap();
        std::fs::write(&openclaw, "#!/bin/sh\n").unwrap();
        let (source, cmd) =
            selected_tool_update_command("openclaw", &openclaw, &openclaw, false, None, None)
                .unwrap();
        assert_eq!(source, "curl");
        assert_eq!(
            cmd,
            format!(
                "{} update --yes",
                shell_single_quote(openclaw.to_str().unwrap())
            )
        );
    }
    #[cfg(target_os = "windows")]
    {
        let openclaw = temp.path().join(".openclaw/bin/openclaw.cmd");
        std::fs::create_dir_all(openclaw.parent().unwrap()).unwrap();
        std::fs::write(&openclaw, "@echo off\r\n").unwrap();
        let canonical_openclaw = openclaw.canonicalize().unwrap();
        let canonical_real = canonical_openclaw.clone();
        let (source, cmd) = selected_tool_update_command(
            "openclaw",
            &canonical_openclaw,
            &canonical_real,
            false,
            None,
            None,
        )
        .unwrap();
        assert_eq!(source, "powershell");
        assert!(!cmd.contains(r"\\?\"), "verbatim prefix leaked: {cmd}");
        assert!(cmd.ends_with(" update --yes"), "{cmd}");

        let mcode_root = temp.path().join(".minimax-code");
        let mcode_launcher = mcode_root.join("mcode.cmd");
        std::fs::create_dir_all(&mcode_root).unwrap();
        std::fs::write(&mcode_launcher, "@echo off\r\n").unwrap();
        let canonical_mcode = mcode_launcher.canonicalize().unwrap();
        let clean_root = windows_shell_compatible_path(canonical_mcode.parent().unwrap());
        let (source, cmd) = selected_tool_update_command(
            "mcode",
            &canonical_mcode,
            &canonical_mcode,
            false,
            None,
            None,
        )
        .unwrap();
        assert_eq!(source, "powershell");
        assert_eq!(
            cmd,
            mcode_installer_update_command(&clean_root.to_string_lossy())
        );
    }
}

#[test]
fn quote_path_if_spaced_quotes_posix_shell_metacharacters_and_keeps_safe_paths_bare() {
    for safe in [
        "/opt/homebrew/bin/brew",
        "/Users/me/.nvm/versions/node/v22.23.3/bin/npm",
        "/home/user/.local/share/pnpm/@anthropic-ai/bin+1/claude",
    ] {
        assert_eq!(quote_path_if_spaced(safe), safe, "{safe}");
    }

    for (unsafe_path, expected) in [
        ("", "''"),
        ("/Users/my name/bin/npm", "'/Users/my name/bin/npm'"),
        ("/Users/me/tools(dev)/npm", "'/Users/me/tools(dev)/npm'"),
        ("/Users/me/$HOME/npm", "'/Users/me/$HOME/npm'"),
        ("/Users/me/$(id)/npm", "'/Users/me/$(id)/npm'"),
        ("/Users/me/a&b;c/npm", "'/Users/me/a&b;c/npm'"),
        ("/Users/me/o'reilly/npm", r#"'/Users/me/o'"'"'reilly/npm'"#),
        ("~user/bin/npm", "'~user/bin/npm'"),
        ("/Users/测试/bin/npm", "'/Users/测试/bin/npm'"),
    ] {
        assert_eq!(quote_path_if_spaced(unsafe_path), expected, "{unsafe_path}");
    }
}
