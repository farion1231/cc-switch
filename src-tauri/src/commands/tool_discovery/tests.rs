use super::*;

#[test]
fn only_an_inaccessible_tool_directory_makes_absence_uncertain() {
    // An invalid path reliably fails metadata even when tests run as root.
    let bad_dir = PathBuf::from("inaccessible\0directory");
    let shared = ToolSearchPaths::shared(std::slice::from_ref(&bad_dir));
    assert!(matches!(
        scan_cli_version_in("claude", &shared),
        ShellProbe::NotFound(_)
    ));
    let (installs, _, error) = locate_tool_installations_in("claude", shared, Ok(None), None);
    assert!(installs.is_empty());
    assert!(error.is_none());

    let mut grok = ToolSearchPaths::default();
    grok.add_dedicated(bad_dir.clone());
    // The same directory on PATH must not lose its installer provenance.
    extend_from_cli_path_env(&mut grok.dirs, Some(bad_dir.into_os_string()));
    let probe = scan_cli_version_in("grok", &grok);
    assert!(matches!(probe, ShellProbe::Failed(error) if error.contains("Failed to inspect")));
    let (installs, _, error) = locate_tool_installations_in("grok", grok, Ok(None), None);
    assert!(installs.is_empty());
    assert!(error.unwrap().contains("Failed to inspect"));

    // ERROR_UNTRUSTED_MOUNT_POINT must never take the missing-file branch.
    assert!(!path_is_missing(&std::io::Error::from_raw_os_error(448)));
}

#[test]
fn dedicated_paths_exclude_other_tools_and_shared_manager_directories() {
    let home = crate::config::get_home_dir();
    let grok_bin = home.join(".grok").join("bin");
    let grok = tool_install_search_paths("grok");
    assert!(grok.dedicated.contains(&grok_bin));
    let mut claude = tool_install_search_paths("claude");
    extend_from_cli_path_env(&mut claude.dirs, Some(grok_bin.clone().into_os_string()));
    assert!(claude.dirs.contains(&grok_bin));
    assert!(!claude.dedicated.contains(&grok_bin));
    assert!(!claude.dedicated.contains(&home.join(".local").join("bin")));
    assert!(!claude.dedicated.contains(&home.join(".bun").join("bin")));
}

#[test]
fn readable_installations_survive_directory_errors_and_login_shell_timeouts() {
    let root = tempfile::tempdir().unwrap();
    let executable = root
        .path()
        .join(if cfg!(windows) { "grok.exe" } else { "grok" });
    std::fs::write(&executable, "").unwrap();
    for selected in [None, Some(executable.as_path())] {
        let mut paths = ToolSearchPaths::default();
        paths.add_dedicated(PathBuf::from("inaccessible\0directory"));
        paths.dirs.insert(root.path().to_path_buf());
        let (installs, default, error) = locate_tool_installations_in(
            "grok",
            paths,
            Err("Command timed out after 10s".into()),
            selected,
        );
        assert_eq!(installs.len(), 1);
        assert_eq!(installs[0].path, executable);
        assert!(!installs[0].is_path_default);
        assert!(default.is_none());
        assert!(error.is_none());
    }

    let (installs, _, error) = locate_tool_installations_in(
        "grok",
        ToolSearchPaths::default(),
        Err("Command timed out after 10s".into()),
        None,
    );
    assert!(installs.is_empty());
    assert!(error.is_none());
}

#[test]
fn absent_files_and_same_name_directories_remain_absent() {
    let root = tempfile::tempdir().unwrap();
    assert!(!tool_path_is_file(&root.path().join("missing")).unwrap());
    for candidate in tool_executable_candidates("grok", root.path()) {
        std::fs::create_dir_all(candidate).unwrap();
    }
    let mut paths = ToolSearchPaths::default();
    paths.add_dedicated(root.path().to_path_buf());
    assert!(matches!(
        scan_cli_version_in("grok", &paths),
        ShellProbe::NotFound(_)
    ));
    let (installs, _, error) = locate_tool_installations_in("grok", paths, Ok(None), None);
    assert!(installs.is_empty());
    assert!(error.is_none());
}

#[test]
fn agy_runtime_version_probe_uses_background_process_protections() {
    use std::ffi::OsStr;
    let command = agy_version_probe_command(Path::new("/fixture/agy.exe"));
    assert_eq!(command.get_args().collect::<Vec<_>>(), ["--version"]);
    assert!(command.get_envs().any(|(key, value)| {
        key == "AGY_CLI_DISABLE_AUTO_UPDATE" && value == Some(OsStr::new("true"))
    }));
    assert_eq!(
        command.get_current_dir(),
        Some(std::env::temp_dir().as_path())
    );
    #[cfg(windows)]
    {
        assert!(command.get_envs().any(|(key, value)| {
            key == "NoDefaultCurrentDirectoryInExePath" && value == Some(OsStr::new("1"))
        }));
        assert!(command.get_envs().any(|(key, value)| {
            key.to_str()
                .is_some_and(|key| key.eq_ignore_ascii_case("PATH"))
                && value == Some(OsStr::new(""))
        }));
    }
}

#[cfg(unix)]
#[test]
fn agy_runtime_version_probe_runs_with_updates_disabled_and_respects_deadlines() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("agy");
    std::fs::write(
        &bin,
        "#!/bin/sh\n[ \"$AGY_CLI_DISABLE_AUTO_UPDATE\" = true ] && [ \"$1\" = --version ]\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(agy_installation_is_runnable(&bin, None));
    assert!(!agy_installation_is_runnable(
        &bin,
        CommandDeadline::from_timeout(Some(std::time::Duration::ZERO))
    ));

    std::fs::write(&bin, "#!/bin/sh\nexec /bin/sleep 10\n").unwrap();
    let started = std::time::Instant::now();
    assert!(!agy_installation_is_runnable(
        &bin,
        CommandDeadline::from_timeout(Some(std::time::Duration::from_millis(100)))
    ));
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
}

#[cfg(unix)]
#[test]
fn disabled_cli_is_skipped_even_when_a_symlink_points_to_it() {
    let temp = tempfile::tempdir().unwrap();
    let dirs: Vec<_> = ["default", "alias", "other"]
        .iter()
        .map(|name| temp.path().join(name))
        .collect();
    for dir in &dirs {
        std::fs::create_dir(dir).unwrap();
    }
    let default = dirs[0].join("codex");
    let other = dirs[2].join("codex");
    std::fs::write(&default, b"default").unwrap();
    std::fs::write(&other, b"other").unwrap();
    std::os::unix::fs::symlink(&default, dirs[1].join("codex")).unwrap();
    let real_default = std::fs::canonicalize(&default).unwrap();
    let entry = ResolvedPathDefault {
        launcher: default.clone(),
        real: real_default.clone(),
    };
    let real_other = std::fs::canonicalize(&other).unwrap();
    assert_eq!(
        locate_enabled_tool_in(
            "codex",
            None,
            std::slice::from_ref(&real_default),
            Some(entry.clone()),
            &dirs,
            |_| true,
        )
        .unwrap(),
        other
    );
    use std::os::unix::fs::PermissionsExt;
    for (path, script) in [
        (&default, "#!/bin/sh\nexit 1\n"),
        (&other, "#!/bin/sh\nprintf '2.0.0\\n'\n"),
    ] {
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        locate_enabled_tool_in("codex", None, &[], Some(entry.clone()), &dirs, |path| {
            cli_installation_is_runnable(path, None)
        },)
        .unwrap(),
        other
    );
    assert!(matches!(
        locate_enabled_tool_in(
            "codex",
            None,
            std::slice::from_ref(&real_default),
            None,
            &dirs,
            |_| false,
        ),
        Err(CliLookupError::Unrunnable)
    ));
    assert!(matches!(
        locate_enabled_tool_in(
            "codex",
            None,
            std::slice::from_ref(&real_default),
            None,
            &[],
            |_| true,
        ),
        Err(CliLookupError::Missing)
    ));
    assert!(matches!(
        locate_enabled_tool_in("codex", None, &[], None, &dirs, |_| true),
        Err(CliLookupError::Ambiguous)
    ));
    assert!(matches!(
        locate_enabled_tool_in(
            "codex",
            None,
            &[real_default.clone(), real_other],
            Some(entry),
            &dirs,
            |_| true,
        ),
        Err(CliLookupError::Disabled)
    ));
}

/// 探测 helper 正常路径：spawn（含 pre_exec setsid）能启动、输出能捕获。
#[cfg(not(target_os = "windows"))]
#[test]
fn probe_version_command_captures_healthy_tool_output() {
    let out = run_probe_version_command(
        Path::new("/bin/echo"),
        std::ffi::OsStr::new(""),
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .expect("probe of /bin/echo should succeed");
    assert!(out.status.success());
}

#[test]
fn legacy_kimi_native_update_reruns_the_installer() {
    let install = |path: &str, version: &str| ToolInstallation {
        path: path.to_string(),
        version: Some(version.to_string()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: infer_install_source(Path::new(path)).to_string(),
        is_path_default: true,
        real: PathBuf::from(path),
    };
    let (path, root) = if cfg!(target_os = "windows") {
        (
            r"C:\Users\sc\.kimi-code\bin\kimi.exe",
            r"C:\Users\sc\.kimi-code",
        )
    } else {
        ("/home/me/.kimi-code/bin/kimi", "/home/me/.kimi-code")
    };

    // 0.43.0 之前 `upgrade --yes` 在非 TTY 下只打印提示就 exit 0（#9032）。
    assert_eq!(
        installs_anchored_command("kimi", &[install(path, "0.23.1")]),
        Some(kimi_installer_update_command(root))
    );
    let current = installs_anchored_command("kimi", &[install(path, "2.4.0")]).unwrap();
    assert!(current.contains("upgrade --yes"), "{current}");
    assert_eq!(
        installs_anchored_command("kimi", &[install(path, "0.43.0")]),
        Some(current)
    );
    // Volta 的 shim 也是 `bin/kimi`，必须交给 Volta，不能让 installer 覆盖。
    #[cfg(not(target_os = "windows"))]
    {
        let volta =
            installs_anchored_command("kimi", &[install("/home/me/.volta/bin/kimi", "0.23.1")])
                .unwrap();
        assert!(
            volta.ends_with("volta install @moonshot-ai/kimi-code"),
            "{volta}"
        );
    }
}

/// 锚定落空后的兜底：认不出渠道的原生可执行文件不再退回裸 `npm i -g`（#7650），
/// 脚本 shim / node_modules 里的入口 / 定位不到默认那处仍保持静态命令。
mod unmanaged_native_update {
    use super::super::*;

    const MACH_O_64: [u8; 4] = [0xcf, 0xfa, 0xed, 0xfe];

    fn installed(
        dir: &tempfile::TempDir,
        rel: &str,
        bytes: &[u8],
        is_default: bool,
    ) -> ToolInstallation {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        ToolInstallation {
            path: path.to_string_lossy().to_string(),
            version: Some("1.0.0".to_string()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: infer_install_source(&path).to_string(),
            is_path_default: is_default,
            real: path,
        }
    }

    #[test]
    fn resolve_update_command_guards_unmanaged_native_binaries() {
        let dir = tempfile::tempdir().unwrap();

        let gemini = installed(&dir, "nix-profile/bin/gemini", &MACH_O_64, true);
        assert_eq!(
            resolve_update_command("gemini", &[gemini]),
            UpdateCommand::Unmanaged
        );
        let pi = installed(&dir, "bin/pi", b"\x7fELF\x02\x01\x01", true);
        assert_eq!(
            resolve_update_command("pi", &[pi]),
            UpdateCommand::Unmanaged
        );

        let expected_static = UpdateCommand::Static(static_fallback_command("gemini"));
        let shim = installed(
            &dir,
            ".asdf/shims/gemini",
            b"#!/usr/bin/env bash\nexec asdf exec gemini \"$@\"\n",
            true,
        );
        assert_eq!(resolve_update_command("gemini", &[shim]), expected_static);

        let bundled = installed(
            &dir,
            "prefix/lib/node_modules/@google/gemini-cli/bin/gemini",
            &MACH_O_64,
            true,
        );
        assert_eq!(
            resolve_update_command("gemini", &[bundled]),
            expected_static
        );

        let a = installed(&dir, "a/bin/gemini", &MACH_O_64, false);
        let b = installed(&dir, "b/bin/gemini", &MACH_O_64, false);
        assert_eq!(
            resolve_update_command("gemini", &[a, b]),
            UpdateCommand::Unmanaged
        );
    }

    #[test]
    fn native_executable_magic() {
        let dir = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], bool); 7] = [
            ("elf", b"\x7fELF\x02", true),
            ("macho", &MACH_O_64, true),
            ("fat", &[0xca, 0xfe, 0xba, 0xbe], true),
            ("pe.exe", b"MZ\x90\x00", true),
            ("script", b"#!/bin/sh\n", false),
            ("cmd-shim.cmd", b"@ECHO off\r\n", false),
            ("short", b"MZ", false),
        ];
        for (name, bytes, expected) in cases {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(is_native_executable(&path), expected, "{name}");
        }
        assert!(!is_native_executable(&dir.path().join("missing")));
    }
}

// Runs on Windows too: there a multi-segment join keeps the `/`.
#[test]
#[serial_test::serial]
fn home_search_paths_use_native_separators() {
    // `PathBuf` equality ignores the separator, so compare the raw strings:
    // on Windows `home.join(".local/bin")` displays as `...\.local/bin` (#10454).
    let home = crate::config::get_home_dir();
    let has_path = |paths: &ToolSearchPaths, expected: &Path| {
        paths
            .dirs
            .iter()
            .any(|path| path.as_os_str() == expected.as_os_str())
    };

    // User PATH and the package-manager cache may contain undocumented channels.
    // Only the paths added automatically are constrained by the catalog.
    let claude_paths = tool_install_search_paths("claude");
    for expected in [
        home.join(".local").join("bin"),
        home.join(".npm-global").join("bin"),
        home.join(".bun").join("bin"),
        home.join("n").join("bin"),
        home.join(".volta").join("bin"),
    ] {
        assert!(
            has_path(&claude_paths, &expected),
            "missing {}",
            expected.display()
        );
    }
    assert!(!has_path(
        &claude_paths,
        &home.join(".vite-plus").join("bin")
    ));
    assert!(!has_path(
        &claude_paths,
        &home.join(".nix-profile").join("bin")
    ));

    let opencode_paths = tool_install_search_paths("opencode");
    assert!(has_path(
        &opencode_paths,
        &home.join(".vite-plus").join("bin")
    ));
    assert!(has_path(&opencode_paths, &home.join(".bun").join("bin")));
    assert!(!has_path(
        &opencode_paths,
        &home.join(".nix-profile").join("bin")
    ));

    for undocumented_tool in ["mcode", "agy"] {
        let paths = tool_install_search_paths(undocumented_tool);
        assert!(!has_path(&paths, &home.join(".bun").join("bin")));
        assert!(!has_path(&paths, &home.join(".vite-plus").join("bin")));
        assert!(!has_path(&paths, &home.join(".nix-profile").join("bin")));
    }

    #[cfg(not(target_os = "windows"))]
    for nix_tool in ["hermes", "openclaw", "omp"] {
        let paths = tool_install_search_paths(nix_tool);
        assert!(
            has_path(&paths, &home.join(".nix-profile").join("bin")),
            "missing .nix-profile/bin for {nix_tool}"
        );
    }

    #[cfg(target_os = "windows")]
    {
        let openclaw_paths = tool_install_search_paths("openclaw");
        assert!(!has_path(&openclaw_paths, &home.join(".bun").join("bin")));
        if let Some(local) = dirs::data_local_dir() {
            let winget_links = local.join("Microsoft").join("WinGet").join("Links");
            assert!(has_path(&claude_paths, &winget_links));
            assert!(has_path(&opencode_paths, &winget_links));
            assert!(!has_path(
                &tool_install_search_paths("mcode"),
                &winget_links
            ));

            let copilot_msi_dir = local.join("GitHubCopilotCLI");
            assert!(has_path(
                &tool_install_search_paths("copilot"),
                &copilot_msi_dir
            ));
            assert!(!has_path(&claude_paths, &copilot_msi_dir));

            let opencode_v26_dir = local.join("Programs").join("ai.opencode.desktop");
            let opencode_desktop_dir = local.join("Programs").join("@opencode-aidesktop");
            for dir in [&opencode_v26_dir, &opencode_desktop_dir] {
                assert!(has_path(&opencode_paths, dir));
                assert!(!has_path(&claude_paths, dir));
                assert!(!has_path(&tool_install_search_paths("grok"), dir));
                assert!(!has_path(&tool_install_search_paths("mcode"), dir));
            }

            let pos = |target: &Path| {
                opencode_paths
                    .dirs
                    .iter()
                    .position(|path| path.as_os_str() == target.as_os_str())
            };
            let v26_pos = pos(&opencode_v26_dir).unwrap();
            let desktop_pos = pos(&opencode_desktop_dir).unwrap();
            assert!(v26_pos < desktop_pos);
            for standalone_dir in [home.join(".opencode").join("bin"), winget_links.clone()] {
                let standalone_pos = pos(&standalone_dir).unwrap();
                assert!(
                    standalone_pos < v26_pos,
                    "{} should precede {}",
                    standalone_dir.display(),
                    opencode_v26_dir.display()
                );
            }
        }
        let program_data = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let choco_bin = program_data.join("chocolatey").join("bin");
        assert!(has_path(&opencode_paths, &choco_bin));
        assert!(!has_path(&claude_paths, &choco_bin));
        assert!(!has_path(&tool_install_search_paths("mcode"), &choco_bin));
        let opencode_v26_pos = opencode_paths
            .dirs
            .iter()
            .position(|path| path.ends_with("ai.opencode.desktop"));
        let opencode_desktop_pos = opencode_paths
            .dirs
            .iter()
            .position(|path| path.ends_with("@opencode-aidesktop"));
        let choco_pos = opencode_paths
            .dirs
            .iter()
            .position(|path| path.as_os_str() == choco_bin.as_os_str())
            .unwrap();
        assert!(choco_pos < opencode_v26_pos.unwrap());
        assert!(opencode_v26_pos.unwrap() < opencode_desktop_pos.unwrap());
    }
}

#[test]
fn infer_install_source_classifies_channels() {
    for (path, expected) in [
        ("/opt/homebrew/Caskroom/codex/0.146.0/bin/codex", "homebrew"),
        ("/usr/local/Caskroom/codex/0.146.0/bin/codex", "homebrew"),
        ("/usr/local/bin/codex", "system"),
        ("/Users/me/.volta/bin/codex", "volta"),
        (r"C:\Users\me\AppData\Local\Volta\bin\codex.exe", "volta"),
        (r"C:\Users\me\AppData\Local\pnpm\codex.cmd", "pnpm"),
        (r"C:\Users\me\AppData\Roaming\nvm\v22.0.0\codex.cmd", "nvm"),
        ("/project/nvm/vendor/bin/codex", "system"),
        (r"C:\Users\me\scoop\shims\codex.cmd", "scoop"),
        (
            r"C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_123\claude.exe",
            "winget",
        ),
        (
            r"C:\Users\me\AppData\Local\Microsoft\WinGet\Links\copilot.exe",
            "winget",
        ),
    ] {
        assert_eq!(infer_install_source(Path::new(path)), expected, "{path}");
    }

    let script_source = if cfg!(target_os = "windows") {
        "powershell"
    } else {
        "curl"
    };
    assert_eq!(
        infer_install_source_for_install(
            "hermes",
            Path::new("/Users/me/.hermes/hermes-agent/venv/bin/hermes"),
            Path::new("/Users/me/.hermes/hermes-agent/venv/bin/hermes"),
        ),
        script_source
    );
    assert_eq!(
        infer_install_source_for_install(
            "hermes",
            Path::new("/Users/me/other/bin/hermes"),
            Path::new("/Users/me/other/bin/hermes"),
        ),
        "system"
    );

    // Intel Cask 的 PATH 入口在 `/usr/local/bin`，须按真身归入 homebrew；
    // nvm shim 仍按 launcher 归类，不能被真身路径抢走。
    assert_eq!(
        infer_install_source_for_install(
            "codex",
            Path::new("/usr/local/bin/codex"),
            Path::new("/usr/local/Caskroom/codex/0.146.0/bin/codex"),
        ),
        "homebrew"
    );
    assert_eq!(
        infer_install_source_for_install(
            "codex",
            Path::new("/Users/me/.nvm/versions/node/v22.0.0/bin/codex"),
            Path::new(
                "/Users/me/.nvm/versions/node/v22.0.0/lib/node_modules/@openai/codex/bin/codex.js"
            ),
        ),
        "nvm"
    );
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::serial]
fn windows_native_script_installers_report_powershell() {
    let home = crate::test_support::TempUserHome::new();
    let home = home.path();

    // Standalone Codex executable
    let codex_real =
        home.join(r"AppData\Local\OpenAI\Codex\packages\standalone\releases\0.1.0\codex.exe");
    assert_eq!(
        infer_install_source_for_install(
            "codex",
            &home.join(r"AppData\Local\Programs\OpenAI\Codex\bin\codex.exe"),
            &codex_real,
        ),
        "powershell"
    );

    // MiniMax Code with install.json receipt and node_modules
    let mcode_root = home.join(".minimax-code");
    std::fs::create_dir_all(mcode_root.join("node_modules/@minimax-ai/code")).unwrap();
    let mcode_cmd = mcode_root.join("mcode.cmd");
    let mcode_entry = mcode_root.join("node_modules/@minimax-ai/code/cli.js");
    std::fs::write(&mcode_cmd, "@echo off\r\n").unwrap();
    std::fs::write(&mcode_entry, "// cli").unwrap();
    std::fs::write(
        mcode_root.join("node_modules/@minimax-ai/code/package.json"),
        r#"{"name":"@minimax-ai/code","version":"1.0.0"}"#,
    )
    .unwrap();
    let mcode_canonical = mcode_root.canonicalize().unwrap();
    let mcode_prefix = mcode_canonical
        .to_string_lossy()
        .strip_prefix(r"\\?\")
        .unwrap_or(&mcode_canonical.to_string_lossy())
        .to_string();
    std::fs::write(
        mcode_root.join("install.json"),
        serde_json::json!({
            "product": "minimax-code",
            "updateOwner": "npm-prefix",
            "prefix": mcode_prefix,
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        infer_install_source_for_install("mcode", &mcode_cmd, &mcode_entry.canonicalize().unwrap(),),
        "powershell"
    );

    // Claude native PE binary under ~/.local/bin/claude.exe
    let claude_bin = home.join(r".local\bin\claude.exe");
    std::fs::create_dir_all(claude_bin.parent().unwrap()).unwrap();
    std::fs::write(&claude_bin, b"MZ\x90\x00").unwrap();
    assert_eq!(
        infer_install_source_for_install(
            "claude",
            &claude_bin,
            &claude_bin.canonicalize().unwrap(),
        ),
        "powershell"
    );
}

#[test]
#[serial_test::serial]
fn step_code_official_installer_is_classified_as_script_source() {
    let home = crate::test_support::TempUserHome::new();
    let home = home.path();
    let _env = crate::test_support::EnvVars::new().remove("STEP_INSTALL_DIR");

    let script_source = if cfg!(target_os = "windows") {
        "powershell"
    } else {
        "curl"
    };
    let binary_name = if cfg!(target_os = "windows") {
        "step.exe"
    } else {
        "step"
    };

    // Default installer directory: ~/.stepcode/bin/step[.exe]
    let step_bin = home.join(".stepcode").join("bin").join(binary_name);
    std::fs::create_dir_all(step_bin.parent().unwrap()).unwrap();
    std::fs::write(&step_bin, b"MZ\x90\x00").unwrap();
    let step_real = step_bin.canonicalize().unwrap();
    assert_eq!(
        infer_install_source_for_install("step", &step_bin, &step_real),
        script_source
    );

    // A symlinked launcher elsewhere still resolves to the official binary.
    #[cfg(unix)]
    {
        let launcher = home.join("bin").join("step");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&step_bin, &launcher).unwrap();
        assert_eq!(
            infer_install_source_for_install("step", &launcher, &step_real),
            script_source
        );
    }

    // Custom install directory from STEP_INSTALL_DIR
    let custom_dir = home.join("custom-step");
    let custom_bin = custom_dir.join(binary_name);
    std::fs::create_dir_all(&custom_dir).unwrap();
    std::fs::write(&custom_bin, b"MZ\x90\x00").unwrap();
    let custom_real = custom_bin.canonicalize().unwrap();
    assert_eq!(
        infer_install_source_for_install("step", &custom_bin, &custom_real),
        "system"
    );
    {
        let _custom = crate::test_support::EnvVars::new().set("STEP_INSTALL_DIR", &custom_dir);
        assert_eq!(
            infer_install_source_for_install("step", &custom_bin, &custom_real),
            script_source
        );
        // The default directory stays classified while an override is set.
        assert_eq!(
            infer_install_source_for_install("step", &step_bin, &step_real),
            script_source
        );
    }
    // An empty override must not claim the directory.
    {
        let _empty = crate::test_support::EnvVars::new().set("STEP_INSTALL_DIR", "");
        assert_eq!(
            infer_install_source_for_install("step", &custom_bin, &custom_real),
            "system"
        );
    }

    // Only the Step Code executable name is claimed, not sibling files.
    let other_bin = custom_dir.join(if cfg!(target_os = "windows") {
        "other.exe"
    } else {
        "other"
    });
    std::fs::write(&other_bin, b"MZ\x90\x00").unwrap();
    {
        let _custom = crate::test_support::EnvVars::new().set("STEP_INSTALL_DIR", &custom_dir);
        assert_eq!(
            infer_install_source_for_install(
                "step",
                &other_bin,
                &other_bin.canonicalize().unwrap(),
            ),
            "system"
        );
    }

    // A Step Code binary copied outside the official layout stays unclassified.
    let loose_bin = home.join("loose").join(binary_name);
    std::fs::create_dir_all(loose_bin.parent().unwrap()).unwrap();
    std::fs::write(&loose_bin, b"MZ\x90\x00").unwrap();
    assert_eq!(
        infer_install_source_for_install("step", &loose_bin, &loose_bin.canonicalize().unwrap(),),
        "system"
    );
}

#[test]
#[serial_test::serial]
fn kimi_v2_npm_and_agy_desktop_cli_sources_are_recognized() {
    let home = crate::test_support::TempUserHome::new();
    let home = home.path();

    // Kimi v2 npm package (@moonshot-ai/kimi)
    let prefix = home.join("npm-global");
    let pkg = if cfg!(target_os = "windows") {
        prefix.join("node_modules/@moonshot-ai/kimi")
    } else {
        prefix.join("lib/node_modules/@moonshot-ai/kimi")
    };
    std::fs::create_dir_all(&pkg).unwrap();
    let entry = pkg.join("bin/kimi.js");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, "// kimi").unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"@moonshot-ai/kimi","version":"2.0.0"}"#,
    )
    .unwrap();
    let launcher = if cfg!(target_os = "windows") {
        let cmd = prefix.join("kimi.cmd");
        std::fs::write(
            &cmd,
            r#"@echo off\r\nnode "%~dp0\node_modules\@moonshot-ai\kimi\bin\kimi.js" %*"#,
        )
        .unwrap();
        cmd
    } else {
        let bin = prefix.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let link = bin.join("kimi");
        std::fs::write(&link, "// launcher").unwrap();
        link
    };
    let real = entry.canonicalize().unwrap();
    assert!(npm_global_package("kimi", &launcher, &real, cfg!(target_os = "windows")).is_some());
    assert_eq!(
        infer_install_source_for_install("kimi", &launcher, &real),
        "npm"
    );

    // Antigravity Desktop bundled CLI (~/.gemini/bin/agy[.exe])
    let agy_bin = home
        .join(".gemini")
        .join("bin")
        .join(if cfg!(target_os = "windows") {
            "agy.exe"
        } else {
            "agy"
        });
    std::fs::create_dir_all(agy_bin.parent().unwrap()).unwrap();
    std::fs::write(&agy_bin, b"MZ\x90\x00").unwrap();
    assert_eq!(
        infer_install_source_for_install("agy", &agy_bin, &agy_bin.canonicalize().unwrap(),),
        "desktop"
    );
}

#[cfg(not(target_os = "windows"))]
mod anchored_upgrade {
    use super::super::*;
    use std::path::Path;

    #[cfg(unix)]
    #[test]
    #[serial_test::serial]
    fn labels_kimi_installer_and_hermes_nix_installations() {
        let home = crate::test_support::TempUserHome::new();
        let _env = crate::test_support::EnvVars::new().remove("KIMI_INSTALL_DIR");
        let home = home.path();
        let kimi = kimi_install_dir(Some(home)).unwrap().join("bin/kimi");
        assert_eq!(
            infer_install_source_for_install("kimi", &kimi, &kimi),
            "curl"
        );

        let nix_profile = home.join(".nix-profile/bin/hermes");
        let nix_store = Path::new("/nix/store/abc-hermes-agent/bin/hermes");
        assert_eq!(
            infer_install_source_for_install("hermes", &nix_profile, nix_store),
            "nix"
        );
        assert_eq!(
            infer_install_source_for_install("hermes", &nix_profile, &nix_profile),
            "nix"
        );
        // npm may use `~/.openclaw` as its prefix; npm still owns that copy.
        let prefix = home.canonicalize().unwrap().join(".openclaw");
        let package = prefix.join("lib/node_modules/openclaw");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"openclaw","version":"2026.12.1","bin":{"openclaw":"openclaw.mjs"}}"#,
        )
        .unwrap();
        let openclaw_real = package.join("openclaw.mjs");
        std::fs::write(&openclaw_real, "").unwrap();
        let openclaw = prefix.join("bin/openclaw");
        std::os::unix::fs::symlink(&openclaw_real, &openclaw).unwrap();
        assert_eq!(
            infer_install_source_for_install("openclaw", &openclaw, &openclaw_real),
            "npm"
        );

        let other = home.join("other/bin/hermes");
        assert_eq!(
            infer_install_source_for_install("hermes", &other, &other),
            "system"
        );
    }

    #[cfg(unix)]
    #[test]
    fn global_npm_tools_under_the_homebrew_prefix_are_not_brew_packages() {
        let root = tempfile::tempdir().unwrap();
        let prefix = root.path().join("opt/homebrew");
        for (tool, expected_version) in [
            ("codex", "0.170.0"),
            ("dsh", "0.2.2-rc.5"),
            ("claude", "2.1.318"),
        ] {
            let package_name = tool_spec(tool).npm_package.unwrap();
            let package = prefix.join("lib/node_modules").join(package_name);
            std::fs::create_dir_all(&package).unwrap();
            std::fs::write(
                package.join("package.json"),
                serde_json::json!({"name":package_name,"version":expected_version}).to_string(),
            )
            .unwrap();
            let entry = package.join("entry.js");
            std::fs::write(&entry, "").unwrap();
            let real = entry.canonicalize().unwrap();
            let launcher = prefix.join("bin").join(tool);
            assert_eq!(
                global_node_package_version(tool, &launcher, &real).as_deref(),
                Some(expected_version)
            );
            assert_eq!(
                infer_install_source_for_install(tool, &launcher, &real),
                "npm"
            );
            assert_eq!(
                infer_install_source_for_install(tool, &launcher, &prefix.join("wrapper")),
                "system"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn mise_native_install_and_mise_managed_npm_have_distinct_sources() {
        let root = tempfile::tempdir().unwrap();
        let native = root
            .path()
            .join("mise/installs/opencode/2.3.2/bin/opencode");
        assert_eq!(
            infer_install_source_for_install("opencode", &native, &native),
            "mise"
        );

        let prefix = root.path().join("mise/installs/node/24");
        let launcher = prefix.join("bin/opencode");
        let package = prefix.join("lib/node_modules/@opencode/cli");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@opencode/cli","version":"2.3.2"}"#,
        )
        .unwrap();
        let real = package.join("entry.js");
        std::fs::write(&real, "").unwrap();
        assert_eq!(
            infer_install_source_for_install("opencode", &launcher, &real.canonicalize().unwrap()),
            "npm"
        );
    }

    #[test]
    fn npm_prerelease_cannot_be_replaced_by_stable_update_plans() {
        let root = tempfile::tempdir().unwrap();
        let launcher = root.path().join("bin/claude");
        let package = root
            .path()
            .join("lib/node_modules/@anthropic-ai/claude-code");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@anthropic-ai/claude-code","version":"2.1.0-alpha.1"}"#,
        )
        .unwrap();
        let entry = package.join("cli.js");
        std::fs::write(&entry, "").unwrap();
        std::os::unix::fs::symlink(&entry, &launcher).unwrap();
        let install = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real: entry.canonicalize().unwrap(),
            source: "npm".into(),
            version: Some("2.1.0-alpha.1".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            is_path_default: true,
        };
        assert!(plan_selected_tool_update("claude", &install).is_none());
        assert!(matches!(
            resolve_update_command("claude", &[install]),
            UpdateCommand::Unmanaged
        ));
    }

    fn inst(path: &str, is_default: bool) -> ToolInstallation {
        ToolInstallation {
            path: path.to_string(),
            version: None,
            runnable: true,
            error: None,
            exited_with_error: false,
            source: infer_install_source(Path::new(path)).to_string(),
            is_path_default: is_default,
            real: PathBuf::from(path),
        }
    }

    #[test]
    fn anchored_command_by_install_channel() {
        let grok_native_default = format!(
            "npm_config_allow_scripts=@xai-official/grok npm_config_ignore_scripts=false npm_config_include=optional /Users/me/.grok/bin/grok update || {GROK_INSTALL_UNIX}"
        );
        let grok_native_custom = format!(
            "npm_config_allow_scripts=@xai-official/grok npm_config_ignore_scripts=false npm_config_include=optional /Users/me/bin/grok update || {GROK_INSTALL_UNIX}"
        );
        let mcode_native =
            format!("MCODE_INSTALL_DIR='/Users/me/.minimax-code' {MCODE_INSTALL_UNIX}");
        let codex_standalone_custom = format!(
            "CODEX_NON_INTERACTIVE=1 CODEX_INSTALL_DIR='/opt/tools/codex bin' CODEX_HOME='/data/codex-home' {CODEX_INSTALL_UNIX}"
        );

        let cases: &[(&str, &str, &str, Option<&str>)] = &[
            // Native self-update / official installer rerun
            (
                "claude",
                "/Users/me/.local/bin/claude",
                "/Users/me/.local/share/claude/versions/2.1.146",
                Some("/Users/me/.local/bin/claude update"),
            ),
            (
                "hermes",
                "/usr/local/bin/hermes",
                "/usr/local/bin/hermes",
                Some("/usr/local/bin/hermes update"),
            ),
            (
                "agy",
                "/opt/homebrew/bin/agy",
                "/opt/homebrew/Caskroom/antigravity-cli/1.3.4/antigravity",
                Some("/opt/homebrew/bin/agy update"),
            ),
            (
                "step",
                "/Users/me/.stepcode/bin/step",
                "/Users/me/.stepcode/bin/step",
                Some("/Users/me/.stepcode/bin/step update"),
            ),
            (
                "step",
                "/opt/stepcode/bin/step",
                "/opt/stepcode/bin/step",
                Some("STEP_INSTALL_DIR='/opt/stepcode/bin' /opt/stepcode/bin/step update"),
            ),
            (
                "step",
                "/opt/my step/bin/step",
                "/opt/my step/bin/step",
                Some("STEP_INSTALL_DIR='/opt/my step/bin' '/opt/my step/bin/step' update"),
            ),
            (
                "opencode",
                "/Users/me/.opencode/bin/opencode",
                "/Users/me/.opencode/bin/opencode",
                Some("/Users/me/.opencode/bin/opencode upgrade"),
            ),
            (
                "grok",
                "/Users/me/.grok/bin/grok",
                "/Users/me/.grok/downloads/grok-macos-aarch64",
                Some(grok_native_default.as_str()),
            ),
            (
                "grok",
                "/Users/me/bin/grok",
                "/Users/me/.grok/downloads/grok-macos-aarch64",
                Some(grok_native_custom.as_str()),
            ),
            (
                "mcode",
                "/Users/me/.local/bin/mcode",
                "/Users/me/.minimax-code/bin/mcode",
                Some(mcode_native.as_str()),
            ),
            // `codebuddy install` puts a native build outside node_modules: its own updater only
            (
                "codebuddy",
                "/Users/me/.local/bin/codebuddy",
                "/Users/me/.local/bin/codebuddy",
                Some("/Users/me/.local/bin/codebuddy update"),
            ),
            (
                "codex",
                "/opt/tools/codex bin/codex",
                "/data/codex-home/packages/standalone/releases/0.157.0-linux/bin/codex",
                Some(codex_standalone_custom.as_str()),
            ),
            // Homebrew formula & cask (Apple Silicon + Intel)
            (
                "gemini",
                "/opt/homebrew/bin/gemini",
                "/opt/homebrew/Cellar/gemini-cli/0.13.0/libexec/lib/node_modules/@google/gemini-cli/dist/index.js",
                Some("/opt/homebrew/bin/brew upgrade gemini-cli"),
            ),
            (
                "codex",
                "/usr/local/bin/codex",
                "/usr/local/Caskroom/codex/0.146.0/bin/codex",
                Some("/usr/local/bin/brew upgrade --cask codex"),
            ),
            (
                "claude",
                "/opt/homebrew/bin/claude",
                "/opt/homebrew/Caskroom/claude-code/2.1.274/claude",
                Some("/opt/homebrew/bin/brew upgrade --cask claude-code"),
            ),
            (
                "omp",
                "/opt/homebrew/bin/omp",
                "/opt/homebrew/Cellar/omp/14.1.0/bin/omp",
                Some("/opt/homebrew/bin/brew upgrade omp"),
            ),
            // Node managers: nvm / fnm / homebrew npm / volta / bun
            (
                "gemini",
                "/Users/me/.nvm/versions/node/v22.14.0/bin/gemini",
                "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@google/gemini-cli/dist/index.js",
                Some("PATH='/Users/me/.nvm/versions/node/v22.14.0/bin':\"$PATH\" /Users/me/.nvm/versions/node/v22.14.0/bin/npm i -g @google/gemini-cli@latest"),
            ),
            (
                "codex",
                "/Users/me/.local/share/fnm_multishells/12345_abc/bin/codex",
                "/Users/me/.local/share/fnm_multishells/12345_abc/lib/node_modules/@openai/codex/bin/codex.js",
                Some("PATH='/Users/me/.local/share/fnm_multishells/12345_abc/bin':\"$PATH\" /Users/me/.local/share/fnm_multishells/12345_abc/bin/npm i -g @openai/codex@latest"),
            ),
            (
                "mcode",
                "/Users/me/.nvm/versions/node/v22.19.0/bin/mcode",
                "/Users/me/.nvm/versions/node/v22.19.0/lib/node_modules/@minimax-ai/code/cli.js",
                Some("PATH='/Users/me/.nvm/versions/node/v22.19.0/bin':\"$PATH\" /Users/me/.nvm/versions/node/v22.19.0/bin/npm i -g @minimax-ai/code@latest --ignore-scripts=false --include=optional \"--allow-scripts=@minimax-ai/code,better-sqlite3\""),
            ),
            (
                "codebuddy",
                "/Users/me/.local/share/mise/installs/node/26.10.0/bin/codebuddy",
                "/Users/me/.local/share/mise/installs/node/26.10.0/lib/node_modules/@tencent-ai/codebuddy-code/bin/codebuddy",
                Some("/Users/me/.local/share/mise/installs/node/26.10.0/bin/codebuddy update || PATH='/Users/me/.local/share/mise/installs/node/26.10.0/bin':\"$PATH\" /Users/me/.local/share/mise/installs/node/26.10.0/bin/npm i -g @tencent-ai/codebuddy-code@latest"),
            ),
            (
                "openclaw",
                "/opt/homebrew/bin/openclaw",
                "/opt/homebrew/lib/node_modules/openclaw/openclaw.mjs",
                Some("/opt/homebrew/bin/openclaw update --yes || PATH='/opt/homebrew/bin':\"$PATH\" /opt/homebrew/bin/npm i -g openclaw@latest"),
            ),
            (
                "openclaw",
                "/Users/me/.volta/bin/openclaw",
                "/Users/me/.volta/tools/image/packages/openclaw/lib/node_modules/openclaw",
                Some("/Users/me/.volta/bin/openclaw update --yes || /Users/me/.volta/bin/volta install openclaw"),
            ),
            (
                "codex",
                "/Users/me/.volta/bin/codex",
                "/Users/me/.volta/tools/image/packages/codex/lib/node_modules/@openai/codex",
                Some("/Users/me/.volta/bin/volta install @openai/codex"),
            ),
            (
                "opencode",
                "/Users/me/.bun/bin/opencode",
                "/Users/me/.bun/install/global/node_modules/opencode-ai/bin/opencode",
                Some("/Users/me/.bun/bin/opencode upgrade || /Users/me/.bun/bin/bun add -g opencode-ai@latest"),
            ),
            // Scoped postinstall settings for npm-managed Claude / OpenCode (managed + system prefix)
            (
                "claude",
                "/Users/me/.local/share/mise/installs/node/22/bin/claude",
                "/Users/me/.local/share/mise/installs/node/22/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe",
                Some("npm_config_allow_scripts=@anthropic-ai/claude-code npm_config_ignore_scripts=false npm_config_include=optional /Users/me/.local/share/mise/installs/node/22/bin/claude update || PATH='/Users/me/.local/share/mise/installs/node/22/bin':\"$PATH\" /Users/me/.local/share/mise/installs/node/22/bin/npm i -g @anthropic-ai/claude-code@latest --ignore-scripts=false --include=optional --allow-scripts=@anthropic-ai/claude-code"),
            ),
            (
                "claude",
                "/usr/local/bin/claude",
                "/usr/local/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe",
                Some("npm_config_allow_scripts=@anthropic-ai/claude-code npm_config_ignore_scripts=false npm_config_include=optional /usr/local/bin/claude update"),
            ),
            (
                "opencode",
                "/Users/me/.nvm/versions/node/v22/bin/opencode",
                "/Users/me/.nvm/versions/node/v22/lib/node_modules/opencode-ai/bin/opencode.exe",
                Some("npm_config_allow_scripts=opencode-ai npm_config_ignore_scripts=false npm_config_include=optional /Users/me/.nvm/versions/node/v22/bin/opencode upgrade || PATH='/Users/me/.nvm/versions/node/v22/bin':\"$PATH\" /Users/me/.nvm/versions/node/v22/bin/npm i -g opencode-ai@latest --ignore-scripts=false --include=optional --allow-scripts=opencode-ai"),
            ),
            // OpenCode 2 是另一个包（@opencode/cli）：兜底装 opencode-ai 会和它抢 `opencode`
            // 命令（npm 报 EEXIST，pnpm / bun 静默顶掉 2.x 的入口）。
            (
                "opencode",
                "/Users/me/.nvm/versions/node/v22/bin/opencode",
                "/Users/me/.nvm/versions/node/v22/lib/node_modules/@opencode/cli/bin/opencode.exe",
                Some("npm_config_allow_scripts=@opencode/cli npm_config_ignore_scripts=false npm_config_include=optional /Users/me/.nvm/versions/node/v22/bin/opencode upgrade || PATH='/Users/me/.nvm/versions/node/v22/bin':\"$PATH\" /Users/me/.nvm/versions/node/v22/bin/npm i -g @opencode/cli@latest --ignore-scripts=false --include=optional --allow-scripts=@opencode/cli"),
            ),
            (
                "opencode",
                "/Users/me/.bun/bin/opencode",
                "/Users/me/.bun/install/global/node_modules/@opencode/cli/bin/opencode.exe",
                Some("/Users/me/.bun/bin/opencode upgrade || /Users/me/.bun/bin/bun add -g @opencode/cli@latest"),
            ),
            (
                "opencode",
                "/opt/homebrew/bin/opencode",
                "/opt/homebrew/Cellar/opencode-v2/2.4.2/bin/opencode",
                Some("/opt/homebrew/bin/brew upgrade opencode-v2"),
            ),
            // omp special rules: bun fallback only, no npm fallback, Nix unmanaged (None)
            (
                "omp",
                "/Users/me/.bun/bin/omp",
                "/Users/me/.bun/install/global/node_modules/@oh-my-pi/pi-coding-agent/src/cli.ts",
                Some("/Users/me/.bun/bin/omp update || /Users/me/.bun/bin/bun add -g @oh-my-pi/pi-coding-agent@latest"),
            ),
            (
                "omp",
                "/Users/me/.nvm/versions/node/v22.0.0/bin/omp",
                "/Users/me/.nvm/versions/node/v22.0.0/lib/node_modules/@oh-my-pi/pi-coding-agent/src/cli.ts",
                Some("/Users/me/.nvm/versions/node/v22.0.0/bin/omp update"),
            ),
            (
                "omp",
                "/Users/me/.nix-profile/bin/omp",
                "/nix/store/abc-omp-14.1.0/bin/omp",
                None,
            ),
            // Spaced paths quoted across channels
            (
                "claude",
                "/Users/my name/.local/bin/claude",
                "/Users/my name/.local/share/claude/versions/2.1.146",
                Some("'/Users/my name/.local/bin/claude' update"),
            ),
            (
                "codex",
                "/opt/my brew/bin/codex",
                "/opt/my brew/Caskroom/codex/0.146.0/bin/codex",
                Some("'/opt/my brew/bin/brew' upgrade --cask codex"),
            ),
            (
                "codex",
                "/Users/my name/.nvm/versions/node/v22/bin/codex",
                "/Users/my name/.nvm/versions/node/v22/lib/node_modules/@openai/codex/bin/codex.js",
                Some("PATH='/Users/my name/.nvm/versions/node/v22/bin':\"$PATH\" '/Users/my name/.nvm/versions/node/v22/bin/npm' i -g @openai/codex@latest"),
            ),
            (
                "opencode",
                "/Users/my name/.bun/bin/opencode",
                "/Users/my name/.bun/install/global/node_modules/opencode-ai/bin/opencode",
                Some("'/Users/my name/.bun/bin/opencode' upgrade || '/Users/my name/.bun/bin/bun' add -g opencode-ai@latest"),
            ),
        ];

        for &(tool, bin_path, real, expected) in cases {
            assert_eq!(
                anchored_command_from_paths(tool, bin_path, real).as_deref(),
                expected,
                "tool={tool} bin={bin_path} real={real}"
            );
        }
    }

    #[test]
    fn claude_updater_child_inherits_scoped_settings_without_parent_leakage() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let temp = tempfile::tempdir().expect("temp dir should be created");
        let bin = temp.path().join("home dir/.nvm/versions/node/v22/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let claude = bin.join("claude");
        let npm = bin.join("npm");
        std::fs::write(
            &claude,
            "#!/bin/sh\n[ \"$1\" = update ] || exit 99\nnpm install -g @anthropic-ai/claude-code@latest\nexit \"$TEST_CLAUDE_EXIT\"\n",
        )
        .unwrap();
        std::fs::write(
            &npm,
            "#!/bin/sh\nprintf '%s|%s|%s|%s\n' \"\u{24}{npm_config_allow_scripts-unset}\" \"\u{24}{npm_config_ignore_scripts-unset}\" \"\u{24}{npm_config_include-unset}\" \"\u{24}*\"\n[ \"$1\" != i ] || exit \"$TEST_FALLBACK_EXIT\"\n",
        )
        .unwrap();
        for executable in [&claude, &npm] {
            std::fs::set_permissions(executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let mut install = inst(&claude.to_string_lossy(), true);
        install.real = temp.path().join(
            "home dir/.nvm/versions/node/v22/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe",
        );
        let command = installs_anchored_command("claude", &[install]).unwrap();
        let script = format!(
            "set -e\n{command}\nprintf 'after|%s|%s|%s\n' \"$npm_config_allow_scripts\" \"$npm_config_ignore_scripts\" \"$npm_config_include\""
        );
        let primary = "@anthropic-ai/claude-code|false|optional|install -g @anthropic-ai/claude-code@latest\n";
        let fallback = "previous-package|true|prod|i -g @anthropic-ai/claude-code@latest --ignore-scripts=false --include=optional --allow-scripts=@anthropic-ai/claude-code\n";
        for (primary_exit, fallback_exit, expected_code, expected_output) in [
            (
                "0",
                "0",
                0,
                format!("{primary}after|previous-package|true|prod\n"),
            ),
            (
                "1",
                "0",
                0,
                format!("{primary}{fallback}after|previous-package|true|prod\n"),
            ),
            ("1", "42", 42, format!("{primary}{fallback}")),
        ] {
            let output = Command::new("/bin/bash")
                .args(["-c", &script])
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("npm_config_allow_scripts", "previous-package")
                .env("npm_config_ignore_scripts", "true")
                .env("npm_config_include", "prod")
                .env("TEST_CLAUDE_EXIT", primary_exit)
                .env("TEST_FALLBACK_EXIT", fallback_exit)
                .output()
                .expect("Claude update chain should start");
            assert_eq!(
                output.status.code(),
                Some(expected_code),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout), expected_output);
        }
    }

    #[test]
    fn npm_anchor_supplies_sibling_node_to_env_shebang() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let temp = tempfile::tempdir().expect("temp dir should be created");
        let bin = temp.path().join("home dir/.nvm/versions/node/v22.14.0/bin");
        std::fs::create_dir_all(&bin).expect("node bin should be created");

        let marker = temp.path().join("sibling-node-used");
        let node = bin.join("node");
        let npm = bin.join("npm");
        std::fs::write(
            &node,
            format!(
                "#!/bin/sh\nprintf sibling-node > {}\n",
                shell_single_quote(&marker.to_string_lossy())
            ),
        )
        .expect("fake node should be written");
        std::fs::write(&npm, "#!/usr/bin/env node\n").expect("fake npm should be written");
        for executable in [&node, &npm] {
            let mut permissions = std::fs::metadata(executable)
                .expect("fake executable metadata should exist")
                .permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(executable, permissions)
                .expect("fake executable should be executable");
        }

        let codex = bin.join("codex").to_string_lossy().into_owned();
        let real = temp
            .path()
            .join(
                "home dir/.nvm/versions/node/v22.14.0/lib/node_modules/@openai/codex/bin/codex.js",
            )
            .to_string_lossy()
            .into_owned();
        let command = anchored_command_from_paths("codex", &codex, &real)
            .expect("nvm codex should produce an anchored npm command");
        let output = Command::new("/bin/bash")
            .args(["-c", &command])
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("anchored npm command should start");

        assert!(
            output.status.success(),
            "anchored npm command failed: {}",
            decode_command_output(&output.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(marker).expect("sibling node should leave a marker"),
            "sibling-node"
        );
    }

    #[test]
    fn brew_token_extraction() {
        for token in ["claude-code", "codex"] {
            let path = format!("/home/linuxbrew/.linuxbrew/Caskroom/{token}/1.2.3/bin/tool");
            assert_eq!(brew_cask_from_path(&path).as_deref(), Some(token));
            assert!(brew_formula_from_path(&path).is_none());
        }
        assert_eq!(
            brew_formula_from_path("/opt/homebrew/Cellar/gemini-cli/0.13.0/bin/gemini").as_deref(),
            Some("gemini-cli")
        );
        assert_eq!(
            brew_formula_from_path("/opt/homebrew/lib/node_modules/openclaw/openclaw.mjs"),
            None
        );
        assert_eq!(
            brew_formula_from_path("/opt/homebrew/Caskroom/codex/0.146.0/bin/codex"),
            None
        );
        assert_eq!(
            brew_cask_from_path("/usr/local/Caskroom/codex/0.146.0/bin/codex").as_deref(),
            Some("codex")
        );
        assert_eq!(
            brew_cask_from_path("/opt/homebrew/Cellar/codex/1.2.3/bin/codex"),
            None
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn linuxbrew_cask_owner_is_bound_to_its_own_manager() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("home/linuxbrew/.linuxbrew");
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        let brew = prefix.join("bin/brew");
        std::fs::write(&brew, "fixture").unwrap();
        for token in ["claude-code", "codex"] {
            let real = prefix.join(format!("Caskroom/{token}/1.2.3/bin/tool"));
            let owner = homebrew_installation(&real).expect("Linux cask ownership");
            assert_eq!(owner.brew, brew);
            assert_eq!(owner.kind, "cask");
            assert_eq!(owner.token, token);
        }
    }

    #[test]
    fn default_install_selection() {
        assert_eq!(
            default_install(&[
                inst("/opt/homebrew/bin/openclaw", false),
                inst("/Users/me/.nvm/versions/node/v22/bin/openclaw", true),
            ])
            .map(|i| i.path.as_str()),
            Some("/Users/me/.nvm/versions/node/v22/bin/openclaw")
        );
        assert_eq!(
            default_install(&[inst("/opt/homebrew/bin/gemini", false)]).map(|i| i.path.as_str()),
            Some("/opt/homebrew/bin/gemini")
        );
        assert!(default_install(&[
            inst("/opt/homebrew/bin/openclaw", false),
            inst("/Users/me/.nvm/versions/node/v22/bin/openclaw", false),
        ])
        .is_none());
    }

    #[test]
    fn codex_broken_self_heal_gate() {
        let make = |path: &str, real: &str, runnable: bool, exited_with_error: bool| {
            let mut i = inst(path, true);
            i.real = PathBuf::from(real);
            i.runnable = runnable;
            i.exited_with_error = exited_with_error;
            i
        };

        // 真正报错退出的 nvm 安装触发 uninstall + install 自愈。
        let nvm_bin = "/Users/me/.nvm/versions/node/v22.14.0/bin/codex";
        let nvm_real =
            "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@openai/codex/bin/codex.js";
        assert_eq!(
            installs_anchored_command("codex", &[make(nvm_bin, nvm_real, false, true)]).as_deref(),
            Some("PATH='/Users/me/.nvm/versions/node/v22.14.0/bin':\"$PATH\" /Users/me/.nvm/versions/node/v22.14.0/bin/npm uninstall -g @openai/codex || true; PATH='/Users/me/.nvm/versions/node/v22.14.0/bin':\"$PATH\" /Users/me/.nvm/versions/node/v22.14.0/bin/npm i -g @openai/codex@latest")
        );

        // 探测超时（exited_with_error=false）与健康安装都只走普通 npm，不卸载旧版。
        let plain_npm = "PATH='/Users/me/.nvm/versions/node/v22.14.0/bin':\"$PATH\" /Users/me/.nvm/versions/node/v22.14.0/bin/npm i -g @openai/codex@latest";
        for (runnable, exited_with_error) in [(false, false), (true, false)] {
            assert_eq!(
                installs_anchored_command(
                    "codex",
                    &[make(nvm_bin, nvm_real, runnable, exited_with_error)],
                )
                .as_deref(),
                Some(plain_npm)
            );
        }

        // 非 npm 来源（brew / volta / bun / standalone，即使装在 node 管理器 bin 目录下）
        // 损坏时必须交回各自渠道升级，绝不走 npm 重装。
        let standalone_real =
            "/Users/me/.codex/packages/standalone/releases/0.157.0-aarch64-apple-darwin/bin/codex";
        for (path, real, expected_exact, expected_suffix) in [
            (
                "/opt/homebrew/bin/codex",
                "/opt/homebrew/Cellar/codex/1.2.3/bin/codex",
                Some("/opt/homebrew/bin/brew upgrade codex"),
                None,
            ),
            (
                "/opt/homebrew/bin/codex",
                "/opt/homebrew/Caskroom/codex/0.146.0/bin/codex",
                Some("/opt/homebrew/bin/brew upgrade --cask codex"),
                None,
            ),
            (
                "/Users/me/.volta/bin/codex",
                "/Users/me/.volta/bin/codex",
                Some("/Users/me/.volta/bin/volta install @openai/codex"),
                None,
            ),
            (
                "/Users/me/.bun/bin/codex",
                "/Users/me/.bun/bin/codex",
                Some("/Users/me/.bun/bin/bun add -g @openai/codex@latest"),
                None,
            ),
            (
                "/Users/me/.local/bin/codex",
                standalone_real,
                None,
                Some(CODEX_INSTALL_UNIX),
            ),
            (
                "/opt/homebrew/bin/codex",
                standalone_real,
                None,
                Some(CODEX_INSTALL_UNIX),
            ),
            (
                "/Users/me/.nvm/versions/node/v22.19.0/bin/codex",
                standalone_real,
                None,
                Some(CODEX_INSTALL_UNIX),
            ),
        ] {
            let cmd = installs_anchored_command("codex", &[make(path, real, false, true)]).unwrap();
            assert!(!cmd.contains("npm"), "{path}: {cmd}");
            if let Some(exact) = expected_exact {
                assert_eq!(cmd, exact, "{path}");
            }
            if let Some(suffix) = expected_suffix {
                assert!(cmd.ends_with(suffix), "{path}: {cmd}");
            }
        }
    }

    #[test]
    fn shell_output_and_path_parsing() {
        assert_eq!(
            first_abs_path_line("🚀 Welcome back!\n/Users/me/.local/bin/claude\n"),
            Some("/Users/me/.local/bin/claude")
        );
        assert_eq!(first_abs_path_line("welcome\nbye\n"), None);

        // 仅保留对 `first_abs_path_line` 与 `merge_path_segments` 的回归覆盖；
        // Unix 默认入口解析已改为纯 Rust PATH 扫描，见 `find_launchable_in_path_checks_abs_executable_only`。
        assert_eq!(
            merge_path_segments(
                "/Users/me/.nvm/versions/node/v22/bin:/usr/bin:/bin",
                "/usr/bin:/bin:/usr/sbin"
            ),
            "/Users/me/.nvm/versions/node/v22/bin:/usr/bin:/bin:/usr/sbin"
        );
        assert_eq!(merge_path_segments("/usr/bin::/bin", ""), "/usr/bin:/bin");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn find_launchable_in_path_checks_abs_executable_only() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;

        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        let dir3 = tempfile::tempdir().unwrap();

        // dir1 contains a non-executable file with the same name — must be skipped.
        let non_exec = dir1.path().join("claude");
        std::fs::write(&non_exec, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();

        // dir2 contains a directory with the same name — must be skipped.
        std::fs::create_dir(dir2.path().join("claude")).unwrap();

        // dir3 contains the real executable.
        let real = dir3.path().join("claude");
        std::fs::write(&real, "#!/bin/sh\necho 1.0.0\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Relative and empty segments must never match.
        let path = format!(
            ":relative/bin:{}:{}:{}",
            dir1.path().display(),
            dir2.path().display(),
            dir3.path().display()
        );
        assert_eq!(
            find_launchable_in_path("claude", std::ffi::OsStr::new(&path)),
            Some(real.clone())
        );

        // Non-UTF-8 segment before valid segment survives merge and does not block lookup.
        let inherited = std::ffi::OsStr::from_bytes(b"/bad-\xff:/usr/bin");
        let merged = merge_path_segments_os(Some("/usr/bin::/local/bin"), inherited);
        assert_eq!(merged.as_bytes(), b"/usr/bin:/local/bin:/bad-\xff");
    }

    #[test]
    #[serial_test::serial]
    fn invalidate_host_env_snapshot_bumps_generation_and_clears_cache() {
        let before = HOST_ENV_CACHE.read().unwrap().generation;
        invalidate_host_env_snapshot();
        let state = HOST_ENV_CACHE.read().unwrap();
        assert_eq!(state.generation, before.wrapping_add(1));
        assert!(state.snapshot.is_none());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn host_env_snapshot_expires_negative_login_shell_cache() {
        let inherited_path = std::env::var_os("PATH").unwrap_or_default();
        let inherited_shell = std::env::var_os("SHELL");

        let failed_fresh = HostEnvSnapshot {
            generation: 0,
            login_shell: None,
            merged_path: std::ffi::OsString::from("/usr/bin"),
            inherited_path: inherited_path.clone(),
            inherited_shell: inherited_shell.clone(),
            captured_at: std::time::Instant::now(),
        };
        assert!(failed_fresh.is_usable());

        let failed_stale = HostEnvSnapshot {
            generation: 0,
            login_shell: None,
            merged_path: std::ffi::OsString::from("/usr/bin"),
            inherited_path: inherited_path.clone(),
            inherited_shell: inherited_shell.clone(),
            captured_at: std::time::Instant::now()
                .checked_sub(HOST_ENV_NEGATIVE_TTL + std::time::Duration::from_secs(1))
                .unwrap(),
        };
        assert!(!failed_stale.is_usable());

        let ok_fresh = HostEnvSnapshot {
            generation: 0,
            login_shell: Some(LoginShellEnv {
                path: Some("/usr/bin".to_string()),
                volta_home: None,
                vars: Vec::new(),
            }),
            merged_path: std::ffi::OsString::from("/usr/bin"),
            inherited_path: inherited_path.clone(),
            inherited_shell: inherited_shell.clone(),
            captured_at: std::time::Instant::now(),
        };
        assert!(ok_fresh.is_usable());

        let ok_stale = HostEnvSnapshot {
            generation: 0,
            login_shell: Some(LoginShellEnv {
                path: Some("/usr/bin".to_string()),
                volta_home: None,
                vars: Vec::new(),
            }),
            merged_path: std::ffi::OsString::from("/usr/bin"),
            inherited_path: inherited_path.clone(),
            inherited_shell: inherited_shell.clone(),
            captured_at: std::time::Instant::now()
                .checked_sub(HOST_ENV_TTL + std::time::Duration::from_secs(1))
                .unwrap(),
        };
        assert!(!ok_stale.is_usable());

        let path_changed = HostEnvSnapshot {
            generation: 0,
            login_shell: Some(LoginShellEnv {
                path: Some("/usr/bin".to_string()),
                volta_home: None,
                vars: Vec::new(),
            }),
            merged_path: std::ffi::OsString::from("/usr/bin"),
            inherited_path: std::ffi::OsString::from("/nonexistent-previous-path"),
            inherited_shell,
            captured_at: std::time::Instant::now(),
        };
        assert!(!path_changed.is_usable());
    }

    #[test]
    fn format_probe_launch_error_preserves_timeout_message() {
        let path = Path::new("/tmp/claude");
        assert_eq!(
            format_probe_launch_error(path, "Command timed out after 10s".to_string()),
            "Command timed out after 10s"
        );
        assert_eq!(
            format_probe_launch_error(path, "permission denied".to_string()),
            "failed to launch /tmp/claude: permission denied"
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    #[serial_test::serial]
    fn tool_probe_cache_hits_and_invalidates_on_file_or_path_change() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("fake-cli");
        std::fs::write(&bin, "v1").unwrap();
        let calls = AtomicUsize::new(0);
        let run = || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(std::process::Output {
                status: std::os::unix::process::ExitStatusExt::from_raw(0),
                stdout: b"1.0.0\n".to_vec(),
                stderr: Vec::new(),
            })
        };

        let env_gen = host_env_generation();
        let path_a = std::ffi::OsStr::new("/usr/bin");
        let path_b = std::ffi::OsStr::new("/opt/bin");
        assert!(run_probe_command_cached(env_gen, &bin, "--version", path_a, None, run).is_ok());
        assert!(run_probe_command_cached(env_gen, &bin, "--version", path_a, None, run).is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Different PATH uses a distinct cache entry (e.g. #!/usr/bin/env node).
        assert!(run_probe_command_cached(env_gen, &bin, "--version", path_b, None, run).is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // Changing file length invalidates the cached fingerprint immediately.
        std::fs::write(&bin, "v2-longer").unwrap();
        assert!(run_probe_command_cached(env_gen, &bin, "--version", path_a, None, run).is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        // Explicit cache invalidation clears entries.
        clear_tool_probe_caches();
        assert!(run_probe_command_cached(env_gen, &bin, "--version", path_a, None, run).is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    #[serial_test::serial]
    fn tool_probe_cache_coalesces_concurrent_single_flight_and_does_not_cache_errors() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("slow-cli");
        std::fs::write(&bin, "slow").unwrap();
        let path = std::ffi::OsStr::new("/usr/bin");
        let env_gen = host_env_generation();

        // 1. Concurrent success calls coalesce into one execution.
        let calls = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(std::sync::Barrier::new(4));
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let calls = Arc::clone(&calls);
                    let barrier = Arc::clone(&barrier);
                    let bin = bin.clone();
                    scope.spawn(move || {
                        barrier.wait();
                        run_probe_command_cached(env_gen, &bin, "--version", path, None, || {
                            calls.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(40));
                            Ok(std::process::Output {
                                status: std::os::unix::process::ExitStatusExt::from_raw(0),
                                stdout: b"2.0.0\n".to_vec(),
                                stderr: Vec::new(),
                            })
                        })
                    })
                })
                .collect();
            for handle in handles {
                let out = handle.join().unwrap().unwrap();
                assert_eq!(out.stdout, b"2.0.0\n");
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 2. Concurrent transient errors coalesce, and are NOT persisted for subsequent calls.
        let err_bin = dir.path().join("err-cli");
        std::fs::write(&err_bin, "err").unwrap();
        let err_calls = Arc::new(AtomicUsize::new(0));
        let err_barrier = Arc::new(std::sync::Barrier::new(3));
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..3)
                .map(|_| {
                    let err_calls = Arc::clone(&err_calls);
                    let err_barrier = Arc::clone(&err_barrier);
                    let err_bin = err_bin.clone();
                    scope.spawn(move || {
                        err_barrier.wait();
                        run_probe_command_cached(env_gen, &err_bin, "--version", path, None, || {
                            err_calls.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(40));
                            Err("Command timed out after 10s".to_string())
                        })
                    })
                })
                .collect();
            for handle in handles {
                assert_eq!(
                    handle.join().unwrap().unwrap_err(),
                    "Command timed out after 10s"
                );
            }
        });
        assert_eq!(err_calls.load(Ordering::SeqCst), 1);

        let retried = run_probe_command_cached(env_gen, &err_bin, "--version", path, None, || {
            err_calls.fetch_add(1, Ordering::SeqCst);
            Ok(std::process::Output {
                status: std::os::unix::process::ExitStatusExt::from_raw(0),
                stdout: b"recovered\n".to_vec(),
                stderr: Vec::new(),
            })
        })
        .unwrap();
        assert_eq!(retried.stdout, b"recovered\n");
        assert_eq!(err_calls.load(Ordering::SeqCst), 2);

        // 3. Concurrent non-zero exits coalesce, and are NOT persisted for subsequent calls.
        let exit_bin = dir.path().join("nonzero-cli");
        std::fs::write(&exit_bin, "nonzero").unwrap();
        let exit_calls = Arc::new(AtomicUsize::new(0));
        let exit_barrier = Arc::new(std::sync::Barrier::new(3));
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..3)
                .map(|_| {
                    let exit_calls = Arc::clone(&exit_calls);
                    let exit_barrier = Arc::clone(&exit_barrier);
                    let exit_bin = exit_bin.clone();
                    scope.spawn(move || {
                        exit_barrier.wait();
                        run_probe_command_cached(
                            env_gen,
                            &exit_bin,
                            "--version",
                            path,
                            None,
                            || {
                                exit_calls.fetch_add(1, Ordering::SeqCst);
                                std::thread::sleep(std::time::Duration::from_millis(40));
                                Ok(std::process::Output {
                                    status: std::os::unix::process::ExitStatusExt::from_raw(1 << 8),
                                    stdout: Vec::new(),
                                    stderr: b"transient failure\n".to_vec(),
                                })
                            },
                        )
                    })
                })
                .collect();
            for handle in handles {
                let out = handle.join().unwrap().unwrap();
                assert!(!out.status.success());
                assert_eq!(out.stderr, b"transient failure\n");
            }
        });
        assert_eq!(exit_calls.load(Ordering::SeqCst), 1);

        let recovered_exit =
            run_probe_command_cached(env_gen, &exit_bin, "--version", path, None, || {
                exit_calls.fetch_add(1, Ordering::SeqCst);
                Ok(std::process::Output {
                    status: std::os::unix::process::ExitStatusExt::from_raw(0),
                    stdout: b"3.0.0\n".to_vec(),
                    stderr: Vec::new(),
                })
            })
            .unwrap();
        assert!(recovered_exit.status.success());
        assert_eq!(recovered_exit.stdout, b"3.0.0\n");
        assert_eq!(exit_calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn pi_search_paths_include_managed_install_bin() {
        let home = crate::config::get_home_dir();
        let paths = build_tool_search_paths("pi");
        assert!(paths.contains(&home.join(".pi").join("agent").join("bin")));
    }

    #[test]
    fn agy_search_paths_include_desktop_app_bin() {
        // 只装了 Antigravity 桌面版时 agy 在 ~/.gemini/bin（#10105 / #10162）。
        let home = crate::config::get_home_dir();
        let paths = build_tool_search_paths("agy");
        assert!(paths.contains(&home.join(".gemini").join("bin")));
    }

    #[test]
    fn step_search_paths_prioritize_install_dir_and_default_bin() {
        let home = Path::new("/Users/tester");
        let custom = PathBuf::from("/opt/custom-step/bin");
        let default = home.join(".stepcode").join("bin");
        assert_eq!(
            step_extra_search_paths(home, Some(custom.clone().into())),
            vec![custom, default.clone()]
        );
        assert_eq!(
            step_extra_search_paths(home, Some("".into())),
            vec![default]
        );
        let real = crate::config::get_home_dir();
        let paths = build_tool_search_paths("step");
        let s = paths
            .iter()
            .position(|p| p == &real.join(".stepcode").join("bin"));
        let l = paths.iter().position(|p| p == &real.join(".local/bin"));
        assert!(s.is_some() && l.is_some_and(|l| s.unwrap() < l));
    }

    #[cfg(unix)]
    #[test]
    #[serial_test::serial]
    fn step_discovery_rejects_smallstep_cli() {
        use std::os::unix::fs::PermissionsExt;
        struct SavedEnv(Option<std::ffi::OsString>);
        impl Drop for SavedEnv {
            fn drop(&mut self) {
                match &self.0 {
                    Some(v) => std::env::set_var("STEP_INSTALL_DIR", v),
                    None => std::env::remove_var("STEP_INSTALL_DIR"),
                }
            }
        }
        let _saved = SavedEnv(std::env::var_os("STEP_INSTALL_DIR"));
        std::env::remove_var("STEP_INSTALL_DIR");

        let mk = |path: &Path, out: &str, help: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("#!/bin/sh\nif [ \"$1\" = --help ]; then echo '{help}'; else echo '{out}'; fi\n")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };

        let dir = tempfile::tempdir().unwrap();
        // 1. Homebrew Smallstep formula symlink is filtered before probing.
        let cellar = dir.path().join("Cellar/step/0.27.4/bin/step");
        mk(&cellar, "Smallstep CLI/0.27.4 (darwin/arm64)", "other tool");
        let brew = dir.path().join("homebrew/bin");
        std::fs::create_dir_all(&brew).unwrap();
        std::os::unix::fs::symlink(&cellar, brew.join("step")).unwrap();
        assert!(tool_executable_candidates("step", &brew).is_empty());

        // 2. Non-Homebrew Smallstep binary rejected; real Step Code later on PATH is found.
        let f_bin = dir.path().join("usr-local/bin");
        let s_bin = dir.path().join(".stepcode/bin");
        let (f_step, r_step) = (f_bin.join("step"), s_bin.join("step"));
        mk(&f_step, "Smallstep CLI/0.27.4 (linux/amd64)", "other tool");
        mk(&r_step, "0.4.2", "step config --session");

        let f_only = [f_bin.clone()];
        let mixed = [f_bin.clone(), s_bin];
        let p_foreign = scan_cli_version_in("step", &ToolSearchPaths::shared(&f_only));
        assert!(matches!(p_foreign, ShellProbe::NotFound(_)));
        let p_mixed = scan_cli_version_in("step", &ToolSearchPaths::shared(&mixed));
        assert!(matches!(p_mixed, ShellProbe::Found(v) if v == "0.4.2"));

        // 3. Smallstep-only PATH rejected across overview, enumeration, verified lookup, locator, and update.
        let f_real = std::fs::canonicalize(&f_step).unwrap();
        let f_def = || {
            Some(ResolvedPathDefault {
                launcher: f_step.clone(),
                real: f_real.clone(),
            })
        };
        let locate = |p: &[PathBuf]| {
            locate_tool_installations_in("step", ToolSearchPaths::shared(p), Ok(f_def()), None)
        };
        let list = |p: &[PathBuf]| {
            let (located, default, error) = locate(p);
            tool_install_locations("step", located, default, error).0
        };
        let enums = |p: &[PathBuf]| probe_tool_installations("step", locate(p).0);
        assert!(list(&f_only).is_empty());
        let f_inst = enums(&f_only);
        assert!(f_inst.is_empty() && resolve_verified_step_binary_in(&f_only).is_none());
        assert!(locate_enabled_tool_in("step", None, &[], f_def(), &f_only, |_| true).is_err());
        assert_eq!(
            resolve_update_command("step", &f_inst),
            UpdateCommand::Unmanaged
        );

        // A bare semver is not proof that an unrelated step is Step Code.
        mk(&f_step, "1.2.3", "other tool");
        assert!(matches!(
            scan_cli_version_in("step", &ToolSearchPaths::shared(&f_only)),
            ShellProbe::NotFound(_)
        ));
        assert!(list(&f_only).is_empty() && enums(&f_only).is_empty());
        assert!(resolve_verified_step_binary_in(&f_only).is_none());
        mk(&f_step, "Smallstep CLI/0.27.4 (linux/amd64)", "other tool");

        // 4. Mixed PATH (Smallstep + ~/.stepcode/bin) targets real Step Code everywhere.
        let r_str = r_step.display().to_string();
        let ov = list(&mixed);
        assert!(ov.len() == 1 && ov[0].path == r_str);
        let inst = enums(&mixed);
        assert!(inst.len() == 1 && inst[0].path == r_str && inst[0].runnable);
        assert_eq!(inst[0].version.as_deref(), Some("0.4.2"));
        assert_eq!(
            resolve_verified_step_binary_in(&mixed),
            Some(r_step.clone())
        );
        assert_eq!(
            locate_enabled_tool_in("step", None, &[], f_def(), &mixed, |_| true).unwrap(),
            r_step
        );
        let exp_def = format!("{} update", quote_path_if_spaced(&r_str));
        assert_eq!(
            resolve_update_command("step", &inst),
            UpdateCommand::Anchored(exp_def)
        );

        // 5. Mixed PATH with real Step Code in a custom dir preserves STEP_INSTALL_DIR on update.
        let c_bin = dir.path().join("custom-step/bin");
        let c_step = c_bin.join("step");
        mk(&c_step, "0.4.3", "step config --session");
        let c_paths = [f_bin, c_bin.clone()];
        let c_inst = enums(&c_paths);
        assert!(c_inst.len() == 1 && c_inst[0].path == c_step.display().to_string());
        assert_eq!(
            resolve_verified_step_binary_in(&c_paths),
            Some(c_step.clone())
        );
        let c_real = std::fs::canonicalize(&c_bin).unwrap();
        let exp_custom = format!(
            "STEP_INSTALL_DIR={} {} update",
            shell_single_quote(&c_real.display().to_string()),
            quote_path_if_spaced(&c_step.display().to_string()),
        );
        let plan = plan_selected_tool_update("step", &c_inst[0]).unwrap();
        assert_eq!(plan.command, exp_custom);
        assert_eq!(
            resolve_update_command("step", &c_inst),
            UpdateCommand::Anchored(exp_custom)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_search_paths_include_pnpm_global_bin_dirs() {
        let home = crate::config::get_home_dir();
        let paths = build_tool_search_paths("pi");
        assert!(paths.contains(&home.join("Library/pnpm/bin")));
        assert!(paths.contains(&home.join("Library/pnpm")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_search_paths_include_pnpm_global_bin_dirs() {
        let home = crate::config::get_home_dir();
        let paths = build_tool_search_paths("pi");
        assert!(paths.contains(&home.join(".local/share/pnpm/bin")));
        assert!(paths.contains(&home.join(".local/share/pnpm")));
    }

    #[cfg(unix)]
    #[test]
    fn locate_default_tool_preserves_multicall_symlink_launcher() {
        let dir = tempfile::tempdir().expect("temp dir should be created");
        let target = dir.path().join("store/pnpm");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "#!/bin/sh\n").unwrap();

        let launcher = dir.path().join("custom-bin/pi");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &launcher).unwrap();

        let real = std::fs::canonicalize(&launcher).unwrap();
        assert_ne!(launcher, real);

        // 原始入口不在 search_paths 里时，也必须返回未展开软链的 launcher，保留 argv[0] = pi
        let resolved = locate_enabled_tool_in(
            "pi",
            None,
            &[],
            Some(ResolvedPathDefault {
                launcher: launcher.clone(),
                real,
            }),
            &[],
            |_| true,
        )
        .unwrap();
        assert_eq!(resolved, launcher);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn login_shell_volta_home_preserves_non_unicode_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let mut raw = LOGIN_ENV_MARKER.as_bytes().to_vec();
        raw.extend_from_slice(
            b"VOLTA_HOME=/tmp/volta-\xff\0PATH=/bad-\xff:/usr/bin:/toolchain/bin\0",
        );
        let env = parse_login_shell_env_output(&raw).unwrap();
        assert_eq!(
            env.volta_home.as_ref().unwrap().as_bytes(),
            b"/tmp/volta-\xff"
        );
        assert!(!env.vars.iter().any(|(key, _)| key == "VOLTA_HOME"));
        assert_eq!(
            env.path.as_deref(),
            Some("/bad-\u{fffd}:/usr/bin:/toolchain/bin")
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn parse_login_shell_env_extracts_toolchain_vars_after_marker() {
        let raw = format!(
            "PATH=/stale/bin\nVP_HOME=/stale\n{LOGIN_ENV_MARKER}\
             PATH=/usr/bin\0VP_HOME=/Users/me/.vite-plus\0PNPM_HOME=/Users/me/.local/share/pnpm\0BUN_INSTALL=/Users/me/.bun\0npm_config_prefix=/Users/me/.npm-global\0NPM_CONFIG_PREFIX=/Users/me/.npm-upper\0VOLTA_HOME=/Users/me/custom-volta\0XDG_DATA_HOME=relative\0\
             OTHER=value\nVP_HOME=/wrong/home\0NPM_CONFIG_REGISTRY=https://example.org\0"
        );
        let parsed = parse_login_shell_env_output(raw.as_bytes()).unwrap();
        assert_eq!(parsed.path.as_deref(), Some("/usr/bin"));
        assert_eq!(
            parsed.vars,
            [
                ("VP_HOME".to_owned(), "/Users/me/.vite-plus".to_owned()),
                (
                    "PNPM_HOME".to_owned(),
                    "/Users/me/.local/share/pnpm".to_owned()
                ),
                ("BUN_INSTALL".to_owned(), "/Users/me/.bun".to_owned()),
                (
                    "npm_config_prefix".to_owned(),
                    "/Users/me/.npm-global".to_owned()
                ),
                (
                    "NPM_CONFIG_PREFIX".to_owned(),
                    "/Users/me/.npm-upper".to_owned()
                ),
                ("VOLTA_HOME".to_owned(), "/Users/me/custom-volta".to_owned())
            ]
        );
        assert!(parse_login_shell_env_output(b"PATH=/stale/bin").is_none());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    #[serial_test::serial]
    fn apply_login_shell_vars_fills_missing_without_clobbering_process_env() {
        let existing_home = std::env::var("HOME").expect("HOME should be set on Unix");
        let vars = vec![
            (
                "CC_SWITCH_TEST_LOGIN_ONLY_VAR".to_string(),
                "/Users/me/.vite-plus".to_string(),
            ),
            ("HOME".to_string(), "/should/not/override".to_string()),
        ];
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args([
            "-c",
            "printf '%s|%s' \"$CC_SWITCH_TEST_LOGIN_ONLY_VAR\" \"$HOME\"",
        ]);
        apply_login_shell_vars(&mut cmd, &vars);
        let out = cmd.output().expect("sh should run");
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("/Users/me/.vite-plus|{existing_home}")
        );

        // 进程环境已设置 NPM_CONFIG_PREFIX 时，不应再注入登录 shell 的 npm_config_prefix。
        {
            let _env = crate::test_support::EnvVars::new()
                .remove("npm_config_prefix")
                .set("NPM_CONFIG_PREFIX", "/session/prefix");
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args([
                "-c",
                "printf '%s|%s' \"${npm_config_prefix-<unset>}\" \"$NPM_CONFIG_PREFIX\"",
            ]);
            apply_login_shell_vars(
                &mut cmd,
                &[("npm_config_prefix".to_string(), "/login/prefix".to_string())],
            );
            let out = cmd.output().expect("sh should run");
            assert!(out.status.success());
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                "<unset>|/session/prefix"
            );
        }

        // 反向亦然：进程环境已设置 npm_config_prefix 时，不应再注入 NPM_CONFIG_PREFIX。
        {
            let _env = crate::test_support::EnvVars::new()
                .remove("NPM_CONFIG_PREFIX")
                .set("npm_config_prefix", "/session/lower");
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args([
                "-c",
                "printf '%s|%s' \"$npm_config_prefix\" \"${NPM_CONFIG_PREFIX-<unset>}\"",
            ]);
            apply_login_shell_vars(
                &mut cmd,
                &[("NPM_CONFIG_PREFIX".to_string(), "/login/upper".to_string())],
            );
            let out = cmd.output().expect("sh should run");
            assert!(out.status.success());
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                "/session/lower|<unset>"
            );
        }
    }

    #[test]
    fn is_conflicting_thresholds() {
        let make = |version: Option<&str>, runnable: bool| ToolInstallation {
            path: "/x".to_string(),
            version: version.map(str::to_string),
            runnable,
            error: None,
            exited_with_error: false,
            source: "nvm".to_string(),
            is_path_default: false,
            real: PathBuf::from("/x"),
        };
        assert!(!is_conflicting(&[make(Some("1.0.0"), true)]));
        assert!(!is_conflicting(&[
            make(Some("1.0.0"), true),
            make(Some("1.0.0"), true)
        ]));
        assert!(is_conflicting(&[
            make(Some("1.0.0"), true),
            make(Some("2.0.0"), true)
        ]));
        assert!(is_conflicting(&[
            make(Some("1.0.0"), true),
            make(Some("1.0.0"), false)
        ]));
    }
}

#[cfg(unix)]
#[test]
fn install_probe_base_path_and_non_utf8_preservation() {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let inherited = std::ffi::OsString::from_vec(b"/usr/bin:/tmp/\xff/bin".to_vec());
    assert_eq!(
        prepend_search_dir_to_path(Path::new("/candidate/bin"), &inherited)
            .as_os_str()
            .as_bytes(),
        b"/candidate/bin:/usr/bin:/tmp/\xff/bin"
    );
    assert_eq!(
        install_probe_base_path(Some("/opt/homebrew/bin:/usr/bin"), &inherited)
            .as_os_str()
            .as_bytes(),
        b"/opt/homebrew/bin:/usr/bin:/usr/bin:/tmp/\xff/bin"
    );
    assert_eq!(install_probe_base_path(None, &inherited), inherited);
    assert_eq!(install_probe_base_path(Some(""), &inherited), inherited);
    assert_eq!(
        install_probe_base_path(Some("/login/bin"), std::ffi::OsStr::new("")),
        std::ffi::OsString::from("/login/bin")
    );
}

/// `#!/usr/bin/env node` 的启动器所在目录里没有 node、继承的 PATH 里也没有：只有补上登录
/// shell 的 PATH，`--version` 探测才跑得起来（#9810）。
#[cfg(unix)]
#[test]
fn install_probe_finds_interpreter_through_login_path() {
    use std::os::unix::fs::PermissionsExt;
    let write_exec = |path: &Path, body: &str| {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, body).expect("write script");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    };
    let interpreter = "cc-switch-test-fake-node-9810";
    let dir = tempfile::tempdir().expect("create temp dir");
    let node_bin = dir.path().join("node/bin");
    write_exec(
        &node_bin.join(interpreter),
        "#!/bin/sh\necho 'codex-cli 0.170.0'\n",
    );
    let npm_bin = dir.path().join("npm/bin");
    let launcher = npm_bin.join("codex");
    write_exec(&launcher, &format!("#!/usr/bin/env {interpreter}\n"));

    let inherited = std::ffi::OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin");
    let without_login =
        prepend_search_dir_to_path(&npm_bin, &install_probe_base_path(None, inherited));
    let out = run_probe_version_command(
        &launcher,
        &without_login,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .expect("spawn");
    assert!(!out.status.success());

    let login_path = node_bin.to_string_lossy().into_owned();
    let with_login = prepend_search_dir_to_path(
        &npm_bin,
        &install_probe_base_path(Some(&login_path), inherited),
    );
    let out = run_probe_version_command(
        &launcher,
        &with_login,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .expect("spawn");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "codex-cli 0.170.0"
    );
}

#[cfg(not(target_os = "windows"))]
#[test]
#[serial_test::serial]
fn mise_shim_target_resolves_shim_through_mise_which() {
    use std::os::unix::fs::PermissionsExt;

    let home = crate::test_support::TestHome::new();
    let mise_root = home.path().join(".local/share/mise");
    let root = mise_root.as_path();
    let node_bin = root.join("installs/node/22.12.0/bin");
    std::fs::create_dir_all(&node_bin).expect("node bin should be created");
    let target = node_bin.join("claude");
    std::fs::write(&target, "").expect("target should be written");

    let mise_dir = root.join("bin");
    std::fs::create_dir_all(&mise_dir).expect("mise dir should be created");
    let mise = mise_dir.join("mise");
    std::fs::write(
        &mise,
        format!(
            "#!/bin/sh\n[ \"$1\" = which ] && [ \"$2\" = claude ] && echo '{}'\n",
            target.display()
        ),
    )
    .expect("fake mise should be written");
    std::fs::set_permissions(&mise, std::fs::Permissions::from_mode(0o755))
        .expect("fake mise should be executable");

    let shims = root.join("shims");
    std::fs::create_dir_all(&shims).expect("shims dir should be created");
    let shim = shims.join("claude");
    std::os::unix::fs::symlink(&mise, &shim).expect("shim symlink should be created");
    let shim_real = std::fs::canonicalize(&shim).expect("shim should canonicalize");

    assert_eq!(
        mise_shim_target("claude", &shim, &shim_real, None),
        Some(target.clone())
    );
    let target_real = std::fs::canonicalize(&target).expect("target should canonicalize");
    assert_eq!(
        mise_shim_target("claude", &target, &target_real, None),
        None
    );
    assert_eq!(mise_shim_target("codex", &shim, &shim_real, None), None);

    // 枚举安装时 shim 换成真身，和 installs 目录那处去重成同一处（#9515）。
    let mut path_default = Some(shim_real.clone());
    let (path, real) = resolve_mise_shim_install(
        "claude",
        shim.clone(),
        shim_real.clone(),
        &mut path_default,
        None,
    );
    assert_eq!(path, target);
    assert_eq!(real, target_real);
    assert_eq!(path_default, Some(target_real));

    let mut path_default = Some(shim_real.clone());
    let (path, real) = resolve_mise_shim_install(
        "codex",
        shim.clone(),
        shim_real.clone(),
        &mut path_default,
        None,
    );
    assert_eq!(path, shim);
    assert_eq!(real, shim_real);
    assert_eq!(path_default, Some(shim_real));
    assert!(is_discovered_tool_launcher("claude", &target));
    crate::settings::set_cli_installation_policy(
        "claude".into(),
        Some(target.to_string_lossy().into()),
        None,
    )
    .unwrap();
    assert_eq!(
        crate::commands::tool_process::locate_cli_for_cc_switch("claude", None, |_| true).unwrap(),
        target
    );
}

#[cfg(not(target_os = "windows"))]
#[test]
#[serial_test::serial]
fn mise_shim_target_does_not_cache_nonzero_exit() {
    use std::os::unix::fs::PermissionsExt;

    let home = crate::test_support::TestHome::new();
    let root = home.path().join(".local/share/mise");
    let node_bin = root.join("installs/node/22.12.0/bin");
    std::fs::create_dir_all(&node_bin).expect("node bin should be created");
    let target = node_bin.join("claude");
    std::fs::write(&target, "").expect("target should be written");

    let flag = root.join("should-succeed");
    let mise_dir = root.join("bin");
    std::fs::create_dir_all(&mise_dir).expect("mise dir should be created");
    let mise = mise_dir.join("mise");
    std::fs::write(
        &mise,
        format!(
            "#!/bin/sh\nif [ -f '{}' ]; then echo '{}'; exit 0; fi\nexit 1\n",
            flag.display(),
            target.display()
        ),
    )
    .expect("fake mise should be written");
    std::fs::set_permissions(&mise, std::fs::Permissions::from_mode(0o755))
        .expect("fake mise should be executable");

    let shims = root.join("shims");
    std::fs::create_dir_all(&shims).expect("shims dir should be created");
    let shim = shims.join("claude");
    std::os::unix::fs::symlink(&mise, &shim).expect("shim symlink should be created");
    let shim_real = std::fs::canonicalize(&shim).expect("shim should canonicalize");

    struct CacheGuard;
    impl Drop for CacheGuard {
        fn drop(&mut self) {
            clear_tool_probe_caches();
        }
    }
    let _cache_guard = CacheGuard;
    clear_tool_probe_caches();
    assert_eq!(mise_shim_target("claude", &shim, &shim_real, None), None);

    std::fs::write(&flag, "ok").expect("flag should be written");
    assert_eq!(
        mise_shim_target("claude", &shim, &shim_real, None),
        Some(target)
    );
}

#[test]
fn same_dir_cmd_is_shadowed_by_pathext_sibling() {
    assert!(!pathext_prefers_cmd_over_exe(None));
    assert!(!pathext_prefers_cmd_over_exe(Some(
        ".COM;.EXE;.BAT;.CMD;.VBS;.JS"
    )));
    assert!(pathext_prefers_cmd_over_exe(Some(".com;.cmd;.exe")));
    assert!(pathext_prefers_cmd_over_exe(Some(".COM;.CMD")));
    assert!(!pathext_prefers_cmd_over_exe(Some(".COM;.BAT")));

    let dir = tempfile::tempdir().expect("temp dir should be created");
    let cmd = dir.path().join("hermes.cmd");
    let exe = dir.path().join("hermes.exe");
    std::fs::write(&cmd, "").unwrap();

    let default_pathext = Some(".COM;.EXE;.BAT;.CMD");
    assert!(!shadowed_by_pathext_sibling(&cmd, default_pathext));

    std::fs::write(&exe, "").unwrap();
    assert!(shadowed_by_pathext_sibling(&cmd, default_pathext));
    assert!(!shadowed_by_pathext_sibling(&exe, default_pathext));

    let cmd_first = Some(".COM;.CMD;.EXE");
    assert!(!shadowed_by_pathext_sibling(&cmd, cmd_first));
    assert!(shadowed_by_pathext_sibling(&exe, cmd_first));

    let other = dir.path().join("codex.cmd");
    std::fs::write(&other, "").unwrap();
    assert!(!shadowed_by_pathext_sibling(&other, default_pathext));
}

#[test]
fn pathext_shadowing_sibling_names_the_launcher_that_runs_issue_9931() {
    let dir = tempfile::tempdir().expect("temp dir should be created");
    let cmd = dir.path().join("hermes.cmd");
    let exe = dir.path().join("hermes.exe");
    std::fs::write(&cmd, "").expect("cmd launcher should be created");
    std::fs::write(&exe, "").expect("exe launcher should be created");

    // `where` lists hermes.cmd before hermes.exe, but the command line runs the
    // PATHEXT winner, so the PATH default must move to the .exe.
    let default_pathext = Some(".COM;.EXE;.BAT;.CMD;.VBS;.JS");
    assert_eq!(
        pathext_shadowing_sibling(&cmd, default_pathext),
        Some(exe.clone())
    );
    assert_eq!(pathext_shadowing_sibling(&exe, default_pathext), None);
    assert_eq!(pathext_shadowing_sibling(&cmd, None), Some(exe.clone()));

    let cmd_first = Some(".COM;.CMD;.EXE");
    assert_eq!(pathext_shadowing_sibling(&cmd, cmd_first), None);
    assert_eq!(
        pathext_shadowing_sibling(&exe, cmd_first),
        Some(cmd.clone())
    );

    // Without a sibling on disk nothing is shadowed.
    std::fs::remove_file(&exe).expect("exe launcher should be removed");
    assert_eq!(pathext_shadowing_sibling(&cmd, default_pathext), None);
}

#[cfg(target_os = "windows")]
#[test]
fn windows_path_default_prefers_pathext_winner_over_where_order_issue_9931() {
    let dir = tempfile::tempdir().expect("temp dir should be created");
    let cmd = dir.path().join("hermes.cmd");
    let exe = dir.path().join("hermes.exe");
    std::fs::write(&cmd, "").expect("cmd launcher should be created");
    std::fs::write(&exe, "").expect("exe launcher should be created");

    let raw = format!("{}\r\n{}\r\n", cmd.display(), exe.display());
    assert_eq!(
        windows_preferred_path_default("hermes", &raw, Some(".COM;.EXE;.BAT;.CMD")),
        Some(exe)
    );
    assert_eq!(
        windows_preferred_path_default("hermes", &raw, Some(".COM;.CMD;.EXE")),
        Some(cmd)
    );
}

#[test]
fn foreign_shims_are_rejected() {
    assert!(is_foreign_pip_launcher(
        "pi",
        Path::new(r"D:\soft\Python\Python311\Scripts\pi.exe")
    ));
    assert!(is_foreign_pip_launcher(
        "pi",
        Path::new(r"C:\venvs\tools\SCRIPTS\PI.EXE")
    ));
    assert!(!is_foreign_pip_launcher(
        "pi",
        Path::new(r"D:\Scripts\pi.cmd")
    ));
    assert!(!is_foreign_pip_launcher(
        "pi",
        Path::new(r"C:\Users\me\.bun\bin\pi.exe")
    ));
    assert!(!is_foreign_pip_launcher(
        "hermes",
        Path::new(r"D:\soft\Python\Python311\Scripts\hermes.exe")
    ));

    assert!(is_vscode_copilot_shim(
        "copilot",
        Path::new(r"D:\Microsoft VS Code\bin\copilot-shim\copilot.exe")
    ));
    assert!(is_vscode_copilot_shim(
        "copilot",
        Path::new(r"C:\Program Files\Microsoft VS Code\bin\COPILOT-SHIM\copilot.cmd")
    ));
    assert!(!is_vscode_copilot_shim(
        "copilot",
        Path::new(r"C:\Users\me\AppData\Roaming\npm\copilot.cmd")
    ));
    assert!(!is_vscode_copilot_shim(
        "codex",
        Path::new(r"D:\x\copilot-shim\codex.exe")
    ));
}

/// Linux VS Code links `/usr/bin/copilot` to its `copilot-shim` placeholder, which exits
/// 127 with "GitHub Copilot CLI was not found"; it must read as not installed (#10228).
#[cfg(unix)]
#[test]
fn symlinked_vscode_copilot_shim_is_not_an_install() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("temp dir should be created");
    let shim = dir.path().join("share/code/bin/copilot-shim/copilot");
    std::fs::create_dir_all(shim.parent().unwrap()).unwrap();
    std::fs::write(
        &shim,
        "#!/bin/sh\necho 'GitHub Copilot CLI was not found.'\nexit 127\n",
    )
    .unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&shim, bin.join("copilot")).unwrap();

    assert!(tool_executable_candidates("copilot", &bin).is_empty());
    assert!(tool_executable_candidates("copilot", shim.parent().unwrap()).is_empty());
    assert!(matches!(
        scan_cli_version_in(
            "copilot",
            &ToolSearchPaths::shared(std::slice::from_ref(&bin))
        ),
        ShellProbe::NotFound(_)
    ));

    // A real CLI elsewhere is still found, and other tools are not affected.
    let real_bin = dir.path().join("npm/bin");
    std::fs::create_dir_all(&real_bin).unwrap();
    std::fs::write(real_bin.join("copilot"), "#!/bin/sh\necho 1.0.0\n").unwrap();
    std::fs::set_permissions(
        real_bin.join("copilot"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert_eq!(
        tool_executable_candidates("copilot", &real_bin),
        vec![real_bin.join("copilot")]
    );
    assert!(matches!(
        scan_cli_version_in("copilot", &ToolSearchPaths::shared(&[bin.clone(), real_bin])),
        ShellProbe::Found(version) if version == "1.0.0"
    ));
    assert_eq!(
        tool_executable_candidates("codex", &bin),
        vec![bin.join("codex")]
    );
}

#[cfg(target_os = "windows")]
#[test]
fn cli_path_env_skips_windows_apps_alias_dir() {
    assert!(is_windows_app_execution_alias_dir(Path::new(
        r"C:\Users\tester\AppData\Local\Microsoft\WindowsApps"
    )));
    assert!(!is_windows_app_execution_alias_dir(Path::new(
        r"C:\Users\tester\AppData\Roaming\npm"
    )));
}

#[cfg(target_os = "windows")]
#[test]
fn expand_env_chars_resolves_nested_vars_and_guards_cycles() {
    assert_eq!(
        expand_env_chars(r"C:\Program Files\nodejs"),
        r"C:\Program Files\nodejs"
    );
    assert_eq!(expand_env_chars(r"C:\path\%%\tail"), r"C:\path\%%\tail");

    let process = |name: &str| match name.to_ascii_uppercase().as_str() {
        "USERPROFILE" => Some(r"C:\Users\tester".into()),
        "OVERRIDE" => Some(r"D:\runtime".into()),
        _ => None,
    };
    let registry = |name: &str| match name.to_ascii_uppercase().as_str() {
        "PNPM_HOME" => Some(r"%LOCALAPPDATA%\pnpm".into()),
        "LOCALAPPDATA" => Some(r"%USERPROFILE%\AppData\Local".into()),
        "OVERRIDE" => Some(r"D:\registry".into()),
        "CYCLE_A" => Some("%CYCLE_B%".into()),
        "CYCLE_B" => Some("%cycle_a%".into()),
        _ => None,
    };
    let expanded = expand_env_chars_with_lookup(
        r"%pnpm_home%;%OVERRIDE%;%MISSING%;%CYCLE_A%;%PNPM_HOME%;unfinished%",
        &process,
        &registry,
        &mut Vec::new(),
    );
    assert_eq!(
        expanded,
        r"C:\Users\tester\AppData\Local\pnpm;D:\runtime;%MISSING%;%cycle_a%;C:\Users\tester\AppData\Local\pnpm;unfinished%"
    );
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::serial]
fn windows_path_lookup_ignores_same_named_file_in_current_directory() {
    struct CwdGuard(std::path::PathBuf);
    impl Drop for CwdGuard {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }

    let original_cwd = std::env::current_dir().expect("cwd should be readable");
    let current_dir = tempfile::tempdir().expect("current directory should be created");
    let path_dir = tempfile::tempdir().expect("PATH directory should be created");
    std::fs::write(current_dir.path().join("codex.cmd"), "@echo current\r\n").unwrap();
    let _cwd = CwdGuard(original_cwd);
    std::env::set_current_dir(current_dir.path()).expect("cwd should change");

    // Relative segment `.` and empty segment must be ignored even when cwd has codex.cmd.
    assert_eq!(
        windows_find_path_default_in("codex", ".;;", Some(".COM;.EXE;.BAT;.CMD")),
        None
    );

    let expected = path_dir.path().join("codex.cmd");
    std::fs::write(&expected, "@echo path\r\n").unwrap();

    let effective_path = format!(".;;{}", path_dir.path().display());
    let matched =
        windows_find_path_default_in("codex", &effective_path, Some(".COM;.EXE;.BAT;.CMD"));
    assert_eq!(matched, Some(expected));

    // PATHEXT order selects the shadowed sibling in the same directory.
    let exe = path_dir.path().join("codex.exe");
    std::fs::write(&exe, "mz").unwrap();
    assert_eq!(
        windows_find_path_default_in("codex", &effective_path, Some(".COM;.EXE;.BAT;.CMD")),
        Some(exe)
    );
    assert_eq!(
        windows_find_path_default_in("codex", &effective_path, Some(".COM;.CMD;.EXE")),
        Some(path_dir.path().join("codex.cmd"))
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_path_lookup_skips_unreadable_shared_directories() {
    let bad_dir = PathBuf::from("C:\\inaccessible\0directory");
    let path_dir = tempfile::tempdir().expect("PATH directory should be created");
    let expected = path_dir.path().join("codex.cmd");
    std::fs::write(&expected, "@echo path\r\n").unwrap();

    // Unreadable shared PATH dir must not fail absence detection (#10466).
    assert_eq!(
        windows_find_path_default_checked_in(
            "codex",
            &bad_dir.to_string_lossy(),
            Some(".COM;.EXE;.BAT;.CMD"),
        ),
        Ok(None)
    );

    // Lookup continues to subsequent readable PATH directories.
    let effective_path = format!("{};{}", bad_dir.display(), path_dir.path().display());
    assert_eq!(
        windows_find_path_default_checked_in("codex", &effective_path, Some(".COM;.EXE;.BAT;.CMD")),
        Ok(Some(expected))
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_opencode_desktop_sidecar_resolution() {
    // 1. Sibling sidecar replaces desktop GUI executable.
    let dir = tempfile::tempdir().unwrap();
    let gui = dir.path().join("opencode.exe");
    let sidecar = dir.path().join("opencode-cli.exe");
    std::fs::write(&gui, "").unwrap();
    std::fs::write(&sidecar, "").unwrap();
    assert_eq!(
        tool_executable_candidates("opencode", dir.path()),
        vec![dir.path().join("opencode.cmd"), sidecar.clone()]
    );
    assert_eq!(
        windows_preferred_tool_executable("opencode", &gui),
        Some(sidecar)
    );

    // 2. Resources sidecar replaces Electron desktop app.
    let dir = tempfile::tempdir().unwrap();
    let gui = dir.path().join("opencode.exe");
    let resources = dir.path().join("resources");
    let sidecar = resources.join("opencode-cli.exe");
    std::fs::create_dir(&resources).unwrap();
    std::fs::write(&gui, "").unwrap();
    std::fs::write(resources.join("app.asar"), "").unwrap();
    std::fs::write(&sidecar, "").unwrap();
    assert_eq!(
        windows_preferred_tool_executable("opencode", &gui),
        Some(sidecar)
    );

    // 3. Electron desktop without sidecar is skipped in favor of next CLI on PATH.
    let desktop_dir = tempfile::tempdir().unwrap();
    let resources = desktop_dir.path().join("resources");
    std::fs::create_dir(&resources).unwrap();
    let desktop = desktop_dir.path().join("opencode.exe");
    std::fs::write(&desktop, "").unwrap();
    std::fs::write(resources.join("app.asar"), "").unwrap();
    assert_eq!(
        windows_preferred_tool_executable("opencode", &desktop),
        None
    );

    let cli_dir = tempfile::tempdir().unwrap();
    let standalone = cli_dir.path().join("opencode.exe");
    std::fs::write(&standalone, "").unwrap();
    assert_eq!(
        windows_preferred_tool_executable("opencode", &standalone),
        Some(standalone.clone())
    );
    let raw = format!("{}\r\n{}\r\n", desktop.display(), standalone.display());
    assert_eq!(
        windows_preferred_path_default("opencode", &raw, None),
        Some(standalone)
    );

    // 4. OpenCode Desktop v2.6.x (`opencode-desktop.exe` + root `opencode-cli.exe`).
    let v26_dir = tempfile::tempdir().unwrap();
    let v26_gui = v26_dir.path().join("opencode-desktop.exe");
    let v26_sidecar = v26_dir.path().join("opencode-cli.exe");
    std::fs::write(&v26_gui, "").unwrap();
    std::fs::write(&v26_sidecar, "").unwrap();
    assert_eq!(
        tool_executable_candidates("opencode", v26_dir.path()),
        vec![
            v26_dir.path().join("opencode.cmd"),
            v26_sidecar.clone(),
            v26_dir.path().join("opencode"),
        ]
    );
    assert_eq!(
        windows_preferred_tool_executable("opencode", &v26_gui),
        Some(v26_sidecar)
    );

    // 5. OpenCode Desktop v2.6.x without sidecar must not probe the GUI exe.
    let v26_no_sidecar_dir = tempfile::tempdir().unwrap();
    let v26_no_sidecar_gui = v26_no_sidecar_dir.path().join("opencode-desktop.exe");
    std::fs::write(&v26_no_sidecar_gui, "").unwrap();
    assert_eq!(
        windows_preferred_tool_executable("opencode", &v26_no_sidecar_gui),
        None
    );

    // 6. Stray `opencode-cli.exe` without a GUI exe is not emitted as a candidate.
    let stray_dir = tempfile::tempdir().unwrap();
    let stray_cli = stray_dir.path().join("opencode-cli.exe");
    std::fs::write(&stray_cli, "").unwrap();
    assert!(
        !tool_executable_candidates("opencode", stray_dir.path()).contains(&stray_cli),
        "stray opencode-cli.exe without GUI exe must not be emitted"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn tern_managed_omp_is_excluded_but_standalone_omp_remains_default() {
    let root = tempfile::tempdir().unwrap();
    let managed_bin = root.path().join("managed").join("bin");
    let standalone_bin = root.path().join("standalone");
    std::fs::create_dir_all(&managed_bin).unwrap();
    std::fs::create_dir_all(&standalone_bin).unwrap();

    let managed = managed_bin.join("omp.exe");
    let standalone = standalone_bin.join("omp.exe");
    std::fs::write(&managed, "").unwrap();
    std::fs::write(&standalone, "").unwrap();
    std::fs::write(
        root.path().join("managed").join("manager.json"),
        r#"{"manager":"tern"}"#,
    )
    .unwrap();

    assert!(tool_executable_candidates("omp", &managed_bin).is_empty());
    assert_eq!(windows_preferred_tool_executable("omp", &managed), None);
    assert_eq!(
        windows_preferred_tool_executable("omp", &standalone),
        Some(standalone.clone())
    );
    let raw = format!("{}\r\n{}\r\n", managed.display(), standalone.display());
    assert_eq!(
        windows_preferred_path_default("omp", &raw, None),
        Some(standalone)
    );
}

#[cfg(target_os = "windows")]
#[test]
fn tern_bundle_is_distinguished_from_a_shared_bin_directory() {
    let root = tempfile::tempdir().unwrap();
    let shared = root.path().join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let shared_omp = shared.join("omp.exe");
    for file in [
        shared_omp.clone(),
        shared.join("tern.exe"),
        shared.join("tern.com"),
    ] {
        std::fs::write(file, "").unwrap();
    }

    assert_eq!(
        windows_preferred_tool_executable("omp", &shared_omp),
        Some(shared_omp)
    );

    let bundle = root.path().join("Tern");
    let resources = bundle.join("resources");
    std::fs::create_dir_all(&resources).unwrap();
    let bundled_omp = resources.join("omp.exe");
    for file in [
        bundled_omp.clone(),
        bundle.join("tern.exe"),
        bundle.join("tern.com"),
        resources.join("app.asar"),
    ] {
        std::fs::write(file, "").unwrap();
    }

    assert_eq!(windows_preferred_tool_executable("omp", &bundled_omp), None);
}

#[cfg(target_os = "windows")]
#[test]
fn windows_executable_candidates_filter_foreign_and_shadowed_shims() {
    let root = tempfile::tempdir().unwrap();
    let scripts = root.path().join("Python311").join("Scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    let pip_pi = scripts.join("pi.exe");
    std::fs::write(&pip_pi, "").unwrap();
    assert!(tool_executable_candidates("pi", &scripts)
        .iter()
        .all(|c| c != &pip_pi));

    let npm = root.path().join("npm");
    std::fs::create_dir_all(&npm).unwrap();
    let npm_pi = npm.join("pi.cmd");
    std::fs::write(&npm_pi, "").unwrap();
    let raw = format!("{}\r\n{}\r\n", pip_pi.display(), npm_pi.display());
    assert_eq!(
        windows_preferred_path_default("pi", &raw, None),
        Some(npm_pi)
    );
    assert_eq!(
        windows_preferred_path_default("pi", &format!("{}\r\n", pip_pi.display()), None),
        None
    );

    // Shadowed extensionless npm unix shim is skipped in favor of `.cmd`.
    let dir = tempfile::tempdir().unwrap();
    let extensionless = dir.path().join("codex");
    let cmd = dir.path().join("codex.cmd");
    std::fs::write(&extensionless, "").unwrap();
    std::fs::write(&cmd, "").unwrap();
    assert_eq!(
        tool_executable_candidates("codex", dir.path()),
        vec![cmd.clone(), dir.path().join("codex.exe")]
    );
    assert_eq!(
        windows_runnable_sibling_for_extensionless_tool(&extensionless).as_deref(),
        Some(cmd.as_path())
    );
}

#[cfg(target_os = "windows")]
#[test]
fn run_windows_tool_version_command_accepts_canonicalized_cmd_path() {
    let dir = tempfile::tempdir().unwrap();
    let cmd = dir.path().join("codex.cmd");
    std::fs::write(&cmd, "@echo off\r\necho codex-cli 0.144.3\r\n").unwrap();
    let canonical = std::fs::canonicalize(&cmd).unwrap();
    assert!(canonical.to_string_lossy().starts_with(r"\\?\"));

    let current_path = std::env::var("PATH").unwrap_or_default();
    let output = run_windows_tool_version_command(&canonical, &current_path)
        .expect("canonicalized cmd shim should execute");
    assert!(
        output.status.success(),
        "cmd shim failed: {}",
        decode_command_output(&output.stderr)
    );
    assert_eq!(
        decode_command_output(&output.stdout).trim(),
        "codex-cli 0.144.3"
    );
}

/// #10567：桌面版自带的 `dsh` 不能走 npm 升级，否则会另装一份。
#[test]
fn dsh_desktop_cli_is_recognized_and_never_upgraded_here() {
    let dir = tempfile::tempdir().unwrap();
    for (cli, name) in [
        ("DeepSeek Harness.app/Contents/Resources/runtime/cli", "dsh"),
        ("DeepSeek Harness/resources/runtime/cli", "dsh.cmd"),
    ] {
        let cli = dir.path().join(cli);
        let real = cli.join("bin").join(name);
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "#!/bin/sh\n").unwrap();
        let launcher = dir.path().join("usr/local/bin/dsh");
        assert_ne!(
            infer_install_source_for_install("dsh", &launcher, &real),
            "desktop"
        );

        std::fs::write(cli.join("command-manager.js"), "").unwrap();
        assert_eq!(
            infer_install_source_for_install("dsh", &launcher, &real),
            "desktop"
        );
        assert_ne!(
            infer_install_source_for_install("codex", &launcher, &real),
            "desktop"
        );
        assert!(
            !super::super::tool_version::installation_supports_update_check(
                "dsh",
                &launcher,
                &real,
                Some("0.2.2-rc.5"),
            )
        );
        let install = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            version: Some("0.2.2-rc.5".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "desktop".into(),
            is_path_default: true,
            real,
        };
        assert_eq!(
            super::super::tool_lifecycle_command::resolve_update_command("dsh", &[install]),
            super::super::tool_lifecycle_command::UpdateCommand::Unmanaged
        );
    }
}

#[test]
fn opencode_desktop_sidecar_needs_the_gui_layout() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("opencode.exe"), b"").unwrap();
    for relative in ["opencode-cli.exe", "resources/opencode-cli.exe"] {
        let sidecar = dir.path().join(relative);
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        std::fs::write(&sidecar, b"").unwrap();
        assert_eq!(
            infer_install_source_for_install("opencode", &sidecar, &sidecar),
            "desktop"
        );
        assert_ne!(
            infer_install_source_for_install("codex", &sidecar, &sidecar),
            "desktop"
        );
    }
    // Realistic Windows casing (`OpenCode.exe`) under a misleading parent directory must still
    // classify as "desktop" rather than matching a package-manager substring like `pnpm/` or `volta/`.
    let cased_dir = dir.path().join("pnpm/@opencode-aidesktop");
    let cased_sidecar = cased_dir.join("resources/opencode-cli.exe");
    std::fs::create_dir_all(cased_sidecar.parent().unwrap()).unwrap();
    std::fs::write(cased_dir.join("OpenCode.exe"), b"").unwrap();
    std::fs::write(&cased_sidecar, b"").unwrap();
    assert_eq!(
        infer_install_source_for_install("opencode", &cased_sidecar, &cased_sidecar),
        "desktop"
    );

    // OpenCode Desktop v2.6.x fresh (`ai.opencode.desktop`) and in-place upgraded
    // (`@opencode-aidesktop`) layouts both use `opencode-desktop.exe` + root `opencode-cli.exe`.
    for folder in [
        "Programs/ai.opencode.desktop",
        "Programs/@opencode-aidesktop",
    ] {
        let v26_dir = dir.path().join(folder);
        let v26_sidecar = v26_dir.join("opencode-cli.exe");
        std::fs::create_dir_all(&v26_dir).unwrap();
        std::fs::write(v26_dir.join("opencode-desktop.exe"), b"").unwrap();
        std::fs::write(&v26_sidecar, b"").unwrap();
        assert_eq!(
            infer_install_source_for_install("opencode", &v26_sidecar, &v26_sidecar),
            "desktop",
            "{folder}"
        );
        assert!(
            desktop_managed_opencode_cli("opencode", &v26_sidecar, &v26_sidecar),
            "{folder}"
        );
    }

    // 不和 GUI 在一起的 opencode-cli.exe 不算 Desktop 自带
    let unrelated = dir.path().join("standalone/opencode-cli.exe");
    std::fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
    std::fs::write(&unrelated, b"").unwrap();
    assert_eq!(
        infer_install_source_for_install("opencode", &unrelated, &unrelated),
        "system"
    );

    // macOS bundle sidecar (direct and symlinked via /usr/local/bin/opencode).
    let mac_bundle = dir.path().join("OpenCode.app");
    let mac_sidecar = mac_bundle.join("Contents/Resources/opencode-cli");
    std::fs::create_dir_all(mac_sidecar.parent().unwrap()).unwrap();
    std::fs::write(mac_bundle.join("Contents/Info.plist"), "<plist/>").unwrap();
    std::fs::write(&mac_sidecar, b"").unwrap();
    let mac_link = dir.path().join("usr/local/bin/opencode");
    assert_eq!(
        infer_install_source_for_install("opencode", &mac_link, &mac_sidecar),
        "desktop"
    );
    assert!(desktop_managed_opencode_cli(
        "opencode",
        &mac_link,
        &mac_sidecar
    ));

    // macOS custom bundle name matched by bundle ID in Info.plist.
    let custom_bundle = dir.path().join("CustomName.app");
    let custom_sidecar = custom_bundle.join("Contents/Resources/opencode-cli");
    std::fs::create_dir_all(custom_sidecar.parent().unwrap()).unwrap();
    std::fs::write(
        custom_bundle.join("Contents/Info.plist"),
        "<key>CFBundleIdentifier</key><string>ai.opencode.desktop</string>",
    )
    .unwrap();
    std::fs::write(&custom_sidecar, b"").unwrap();
    assert!(desktop_managed_opencode_cli(
        "opencode",
        &custom_sidecar,
        &custom_sidecar
    ));

    // Linux Rune layout: <prefix>/share/opencode/opencode-cli.
    let linux_prefix = dir.path().join("linux-rune/usr");
    let linux_sidecar = linux_prefix.join("share/opencode/opencode-cli");
    std::fs::create_dir_all(linux_prefix.join("bin")).unwrap();
    std::fs::create_dir_all(linux_sidecar.parent().unwrap()).unwrap();
    std::fs::write(linux_prefix.join("bin/opencode"), b"").unwrap();
    std::fs::write(&linux_sidecar, b"").unwrap();
    assert_eq!(
        infer_install_source_for_install("opencode", &linux_sidecar, &linux_sidecar),
        "desktop"
    );
    assert!(desktop_managed_opencode_cli(
        "opencode",
        &linux_sidecar,
        &linux_sidecar
    ));

    // Linux legacy Electron layout: /opt/OpenCode/resources/opencode-cli.
    let linux_legacy = dir.path().join("opt/OpenCode/resources/opencode-cli");
    std::fs::create_dir_all(linux_legacy.parent().unwrap()).unwrap();
    std::fs::write(dir.path().join("opt/OpenCode/resources/app.asar"), b"").unwrap();
    std::fs::write(&linux_legacy, b"").unwrap();
    assert_eq!(
        infer_install_source_for_install("opencode", &linux_legacy, &linux_legacy),
        "desktop"
    );

    // 不和 GUI 在一起的 opencode-cli 也不算
    let unrelated = dir.path().join("standalone/opencode-cli");
    std::fs::write(&unrelated, b"").unwrap();
    assert_eq!(
        infer_install_source_for_install("opencode", &unrelated, &unrelated),
        "system"
    );
}

#[test]
fn linux_opencode_desktop_gui_guard_distinguishes_gui_from_standalone() {
    let temp = tempfile::tempdir().unwrap();
    let desktop_bin = temp.path().join("usr/bin/opencode");
    std::fs::create_dir_all(desktop_bin.parent().unwrap()).unwrap();
    std::fs::create_dir_all(temp.path().join("usr/share/opencode")).unwrap();
    std::fs::write(&desktop_bin, b"").unwrap();
    std::fs::write(temp.path().join("usr/share/opencode/opencode-cli"), b"").unwrap();
    assert!(is_linux_opencode_desktop_gui(
        "opencode",
        &desktop_bin,
        &desktop_bin
    ));
    assert!(!is_linux_opencode_desktop_gui(
        "codex",
        &desktop_bin,
        &desktop_bin
    ));

    let standalone_bin = temp.path().join("standalone/bin/opencode");
    std::fs::create_dir_all(standalone_bin.parent().unwrap()).unwrap();
    std::fs::write(&standalone_bin, b"").unwrap();
    assert!(!is_linux_opencode_desktop_gui(
        "opencode",
        &standalone_bin,
        &standalone_bin
    ));
}

#[test]
fn opencode_windows_desktop_search_paths_covers_defaults_and_sidecar_guarded_registry() {
    let temp = tempfile::tempdir().unwrap();
    let local_data = temp.path().join("LocalAppData");
    let program_files = temp.path().join("ProgramFiles");
    let defaults = vec![
        local_data.join("Programs").join("ai.opencode.desktop"),
        program_files.join("ai.opencode.desktop"),
        local_data.join("Programs").join("@opencode-aidesktop"),
        program_files.join("@opencode-aidesktop"),
    ];

    let custom_with_sidecar = temp.path().join("CustomOpenCode");
    let sidecar = custom_with_sidecar.join("resources/opencode-cli.exe");
    std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
    std::fs::write(custom_with_sidecar.join("OpenCode.exe"), b"").unwrap();
    std::fs::write(&sidecar, b"").unwrap();

    let paths_with_sidecar = opencode_windows_desktop_search_paths(
        std::slice::from_ref(&local_data),
        Some(program_files.clone().into_os_string()),
        Some(custom_with_sidecar.join("OpenCode.exe")),
    );
    let mut expected = defaults.clone();
    expected.push(custom_with_sidecar);
    assert_eq!(paths_with_sidecar, expected);

    let custom_without_sidecar = temp.path().join("CustomNoSidecar");
    std::fs::create_dir_all(custom_without_sidecar.join("resources")).unwrap();
    std::fs::write(custom_without_sidecar.join("OpenCode.exe"), b"").unwrap();
    std::fs::write(custom_without_sidecar.join("resources/app.asar"), b"").unwrap();

    let paths_without_sidecar = opencode_windows_desktop_search_paths(
        std::slice::from_ref(&local_data),
        Some(program_files.clone().into_os_string()),
        Some(custom_without_sidecar.join("OpenCode.exe")),
    );
    assert_eq!(paths_without_sidecar, defaults);

    let custom_v26_with_sidecar = temp.path().join("CustomOpenCodeV26");
    std::fs::create_dir_all(&custom_v26_with_sidecar).unwrap();
    std::fs::write(custom_v26_with_sidecar.join("opencode-desktop.exe"), b"").unwrap();
    std::fs::write(custom_v26_with_sidecar.join("opencode-cli.exe"), b"").unwrap();

    let paths_v26_with_sidecar = opencode_windows_desktop_search_paths(
        std::slice::from_ref(&local_data),
        Some(program_files.clone().into_os_string()),
        Some(custom_v26_with_sidecar.join("opencode-desktop.exe")),
    );
    let mut expected_v26 = defaults.clone();
    expected_v26.push(custom_v26_with_sidecar);
    assert_eq!(paths_v26_with_sidecar, expected_v26);

    let custom_v26_without_sidecar = temp.path().join("CustomOpenCodeV26NoSidecar");
    std::fs::create_dir_all(&custom_v26_without_sidecar).unwrap();
    std::fs::write(custom_v26_without_sidecar.join("opencode-desktop.exe"), b"").unwrap();

    let paths_v26_without_sidecar = opencode_windows_desktop_search_paths(
        std::slice::from_ref(&local_data),
        Some(program_files.clone().into_os_string()),
        Some(custom_v26_without_sidecar.join("opencode-desktop.exe")),
    );
    assert_eq!(paths_v26_without_sidecar, defaults);
}

#[cfg(target_os = "windows")]
#[test]
fn locate_enabled_tool_prefers_standalone_over_opencode_desktop_without_path_default() {
    let temp = tempfile::tempdir().unwrap();
    let standalone_dir = temp.path().join(".opencode/bin");
    let second_standalone_dir = temp.path().join("other/bin");
    let desktop_dir = temp.path().join("Programs/ai.opencode.desktop");
    std::fs::create_dir_all(&standalone_dir).unwrap();
    std::fs::create_dir_all(&second_standalone_dir).unwrap();
    std::fs::create_dir_all(&desktop_dir).unwrap();

    let standalone = standalone_dir.join("opencode.exe");
    let second_standalone = second_standalone_dir.join("opencode.exe");
    let desktop_gui = desktop_dir.join("opencode-desktop.exe");
    let desktop_sidecar = desktop_dir.join("opencode-cli.exe");
    std::fs::write(&standalone, b"").unwrap();
    std::fs::write(&second_standalone, b"").unwrap();
    std::fs::write(&desktop_gui, b"").unwrap();
    std::fs::write(&desktop_sidecar, b"").unwrap();

    let search_paths = vec![standalone_dir.clone(), desktop_dir.clone()];

    // 1. Standalone + Desktop without PATH default -> prefers standalone (not Ambiguous).
    assert_eq!(
        locate_enabled_tool_in("opencode", None, &[], None, &search_paths, |_| true).unwrap(),
        standalone
    );

    // 2. Standalone unrunnable -> falls back to runnable desktop sidecar.
    assert_eq!(
        locate_enabled_tool_in("opencode", None, &[], None, &search_paths, |path| {
            path == desktop_sidecar
        })
        .unwrap(),
        desktop_sidecar
    );

    // 3. Standalone disabled -> falls back to desktop sidecar.
    let standalone_real = std::fs::canonicalize(&standalone).unwrap();
    assert_eq!(
        locate_enabled_tool_in(
            "opencode",
            None,
            &[standalone_real],
            None,
            &search_paths,
            |_| true,
        )
        .unwrap(),
        desktop_sidecar
    );

    // 4. Desktop-only without PATH default -> selects desktop sidecar.
    assert_eq!(
        locate_enabled_tool_in(
            "opencode",
            None,
            &[],
            None,
            std::slice::from_ref(&desktop_dir),
            |_| true,
        )
        .unwrap(),
        desktop_sidecar
    );

    // 5. Two standalone CLIs + desktop CLI without PATH default -> still Ambiguous.
    let ambiguous_paths = vec![standalone_dir, second_standalone_dir, desktop_dir];
    assert!(matches!(
        locate_enabled_tool_in("opencode", None, &[], None, &ambiguous_paths, |_| true),
        Err(CliLookupError::Ambiguous)
    ));

    // 6. Explicit PATH default pointing to desktop sidecar still wins over standalone.
    let desktop_real = std::fs::canonicalize(&desktop_sidecar).unwrap();
    let entry = ResolvedPathDefault {
        launcher: desktop_sidecar.clone(),
        real: desktop_real,
    };
    assert_eq!(
        locate_enabled_tool_in("opencode", None, &[], Some(entry), &search_paths, |_| true,)
            .unwrap(),
        desktop_sidecar
    );
}

#[test]
#[serial_test::serial]
fn yarn_global_bin_updates_but_a_project_link_to_the_same_package_does_not() {
    let temp = tempfile::tempdir().unwrap();
    let global = temp.path().join("yarn/global");
    let _env = crate::test_support::EnvVars::new().set("YARN_GLOBAL_FOLDER", &global);
    let package = global.join("node_modules/@github/copilot");
    let global_bin = global.join("node_modules/.bin");
    let project_bin = temp.path().join("project/node_modules/.bin");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(global.join("yarn.lock"), "# yarn lockfile v1").unwrap();
    std::fs::write(
        global.join("package.json"),
        r#"{"dependencies":{"@github/copilot":"1.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"@github/copilot","version":"1.0.0","bin":"cli.js"}"#,
    )
    .unwrap();
    let entry = package.join("cli.js");
    std::fs::write(&entry, "fixture").unwrap();
    let real = entry.canonicalize().unwrap();
    for bin in [&global_bin, &project_bin] {
        std::fs::create_dir_all(bin).unwrap();
        std::fs::write(
            bin.join(if cfg!(windows) { "yarn.cmd" } else { "yarn" }),
            "",
        )
        .unwrap();
        let launcher = bin.join("copilot");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&entry, &launcher).unwrap();
        #[cfg(windows)]
        std::fs::write(&launcher, "fixture").unwrap();
        let source = infer_install_source_for_install("copilot", &launcher, &real);
        assert_eq!(source, "yarn");
        let install = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real: real.clone(),
            version: Some("1.0.0".into()),
            runnable: true,
            exited_with_error: false,
            source: source.into(),
            is_path_default: true,
            error: None,
        };
        let supported =
            installation_supports_update_check("copilot", &launcher, &real, Some("1.0.0"));
        let selected = plan_selected_tool_update("copilot", &install);
        let default = resolve_update_command("copilot", &[install]);
        if bin == &global_bin {
            assert!(supported);
            let plan = selected.expect("Yarn global installation");
            assert!(plan.command.contains("--global-folder"));
            assert_eq!(default, UpdateCommand::Anchored(plan.command));
        } else {
            assert!(!supported);
            assert!(selected.is_none());
            assert_eq!(default, UpdateCommand::Unmanaged);
        }
    }
}

#[test]
fn yarn_global_ownership_requires_matching_global_root_and_package() {
    let temp = tempfile::tempdir().unwrap();
    let global = temp.path().join("yarn/global");
    let package = global.join("node_modules/@opencode/cli");
    std::fs::create_dir_all(package.join("bin")).unwrap();
    std::fs::write(global.join("yarn.lock"), "# yarn lockfile v1").unwrap();
    std::fs::write(
        global.join("package.json"),
        r#"{"dependencies":{"@opencode/cli":"2.4.2"}}"#,
    )
    .unwrap();
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"@opencode/cli","version":"2.4.2"}"#,
    )
    .unwrap();
    let real = package.join("bin/opencode");
    std::fs::write(&real, "cli").unwrap();
    let real = real.canonicalize().unwrap();
    assert_eq!(
        yarn_global_manifest("opencode", &real, &real, &global).unwrap()["version"],
        "2.4.2"
    );
    assert!(yarn_global_manifest("codebuddy", &real, &real, &global).is_none());
    assert!(yarn_global_manifest("opencode", &real, &real, temp.path()).is_none());
    assert!(
        yarn_global_manifest("opencode", &real, &temp.path().join("unrelated"), &global).is_none()
    );
    std::fs::write(package.join("package.json"), r#"{"name":"unrelated"}"#).unwrap();
    assert!(yarn_global_manifest("opencode", &real, &real, &global).is_none());
}

#[cfg(unix)]
#[test]
fn vite_shims_require_matching_receipt_and_package_not_just_vp_target() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for dir in [
        "bin",
        "bins",
        "packages/@opencode/cli/release/lib/node_modules/@opencode/cli",
    ] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    std::fs::write(root.join(".vp-owned"), "").unwrap();
    let vp = root.join("bin/vp");
    std::fs::write(&vp, "manager").unwrap();
    let launcher = root.join("bin/opencode");
    std::os::unix::fs::symlink(&vp, &launcher).unwrap();
    let real = vp.canonicalize().unwrap();
    assert!(
        vite_global_manifest_at("opencode", &launcher, &real, &root.join("bin"), root).is_none()
    );
    let receipt = root.join("bins/opencode.json");
    std::fs::write(
        &receipt,
        r#"{"name":"opencode","source":"vp","package":"@opencode/cli","version":"2.4.2"}"#,
    )
    .unwrap();
    assert!(
        vite_global_manifest_at("opencode", &launcher, &real, &root.join("bin"), root).is_none()
    );
    let manifest =
        root.join("packages/@opencode/cli/release/lib/node_modules/@opencode/cli/package.json");
    std::fs::write(&manifest, r#"{"name":"@opencode/cli","version":"2.4.2"}"#).unwrap();
    assert_eq!(
        vite_global_manifest_at("opencode", &launcher, &real, &root.join("bin"), root).unwrap()
            ["name"],
        "@opencode/cli"
    );
    std::fs::write(
        &receipt,
        r#"{"name":"opencode","source":"vp","package":"../../outside","version":"2.4.2"}"#,
    )
    .unwrap();
    assert!(
        vite_global_manifest_at("opencode", &launcher, &real, &root.join("bin"), root).is_none()
    );
    std::fs::write(
        &receipt,
        r#"{"name":"opencode","source":"vp","package":"@opencode/cli","version":"2.4.3"}"#,
    )
    .unwrap();
    assert!(
        vite_global_manifest_at("opencode", &launcher, &real, &root.join("bin"), root).is_none()
    );
}

#[test]
fn installer_receipt_size_is_bounded() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("package.json");
    std::fs::write(&path, vec![b' '; 128 * 1024 + 1]).unwrap();
    assert!(install_json(&path).is_none());
    std::fs::write(&path, b"not json").unwrap();
    assert!(install_json(&path).is_none());
}

#[cfg(unix)]
#[test]
fn script_sources_require_installer_layout_not_arbitrary_local_bin_names() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    for tool in ["pi", "grok", "codebuddy", "mcode", "agy", "copilot"] {
        let launcher = bin.join(tool);
        std::fs::write(&launcher, b"\x7fELF").unwrap();
        assert!(
            !additional_script_install_at(tool, &launcher, &launcher, &home),
            "{tool}"
        );
    }
    let root = home.join(".grok");
    std::fs::create_dir_all(root.join("downloads")).unwrap();
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let target = root.join("downloads/grok-macos-aarch64");
    std::fs::write(&target, b"\x7fELF").unwrap();
    let launcher = root.join("bin/grok");
    std::os::unix::fs::symlink(&target, &launcher).unwrap();
    assert!(additional_script_install_at(
        "grok", &launcher, &target, &home
    ));
    std::fs::remove_file(&launcher).unwrap();
    let npm_payload = root.join("bin/grok-1.0.92");
    std::fs::write(&npm_payload, b"\x7fELF").unwrap();
    std::os::unix::fs::symlink(&npm_payload, &launcher).unwrap();
    assert!(!additional_script_install_at(
        "grok",
        &launcher,
        &npm_payload,
        &home
    ));
}

#[test]
fn yarn_global_defaults_follow_the_manager_on_unix_and_windows() {
    let home = Path::new("/home/me");
    assert_eq!(
        yarn_default_global_dir(home, false, None, None),
        home.join(".config/yarn/global")
    );
    assert_eq!(
        yarn_default_global_dir(home, false, None, Some(home.join("data"))),
        home.join("data/yarn/global")
    );
    assert_eq!(
        yarn_default_global_dir(home, true, Some(home.join("AppData/Local")), None),
        home.join("AppData/Local/Yarn/Data/global")
    );
    assert_eq!(
        yarn_default_global_dir(home, true, None, None),
        home.join(".config/yarn/global")
    );
}

#[test]
fn alternate_managers_never_fall_back_to_another_global_store_for_updates() {
    let temp = tempfile::tempdir().unwrap();
    let launcher = temp.path().join("opencode");
    std::fs::write(&launcher, "#!/bin/sh\n").unwrap();
    for (tool, source) in [
        ("opencode", "yarn"),
        ("opencode", "vite"),
        ("pi", "curl"),
        ("pi", "system"),
    ] {
        let install = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real: launcher.clone(),
            source: source.into(),
            version: Some("2.4.2".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            is_path_default: true,
        };
        assert!(matches!(
            resolve_update_command(tool, &[install]),
            UpdateCommand::Unmanaged
        ));
    }
}

#[cfg(unix)]
#[test]
fn pi_managed_launcher_supports_custom_agent_roots_and_requires_marker() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let root = home.join("custom-agent-data");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let launcher = root.join("bin/pi");
    std::fs::write(&launcher, "#!/bin/sh\n").unwrap();
    std::fs::write(root.join("bin/pi-launcher.js"), "// official launcher").unwrap();
    assert!(!additional_script_install_at(
        "pi", &launcher, &launcher, &home
    ));
    let marker = root.join("install/managed-install.json");
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(
        &marker,
        r#"{"kind":"pi-managed-install","schemaVersion":1,"layout":"releases-v1"}"#,
    )
    .unwrap();
    assert!(additional_script_install_at(
        "pi", &launcher, &launcher, &home
    ));
    std::fs::write(&marker, vec![b' '; 128 * 1024 + 1]).unwrap();
    assert!(!additional_script_install_at(
        "pi", &launcher, &launcher, &home
    ));
    std::fs::remove_file(marker).unwrap();
    assert!(!additional_script_install_at(
        "pi", &launcher, &launcher, &home
    ));
}

#[test]
fn yarn_windows_cmd_requires_the_declared_bin_in_the_configured_global_store() {
    let temp = tempfile::tempdir().unwrap();
    let global = temp.path().join("custom-yarn-data");
    let package = global.join("node_modules/@opencode/cli");
    let shims = global.join("node_modules/.bin");
    std::fs::create_dir_all(package.join("bin")).unwrap();
    std::fs::create_dir_all(&shims).unwrap();
    std::fs::write(global.join("yarn.lock"), "# yarn lockfile v1").unwrap();
    std::fs::write(
        global.join("package.json"),
        r#"{"dependencies":{"@opencode/cli":"2.4.2"}}"#,
    )
    .unwrap();
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"@opencode/cli","version":"2.4.2","bin":{"opencode":"bin/opencode.js"}}"#,
    )
    .unwrap();
    std::fs::write(package.join("bin/opencode.js"), "cli").unwrap();
    let launcher = shims.join("opencode.cmd");
    for prefix in [r"%~dp0\", r"%dp0%\"] {
        std::fs::write(
            &launcher,
            format!("@echo off\r\nnode \"{prefix}..\\@opencode\\cli\\bin\\opencode.js\" %*\r\n"),
        )
        .unwrap();
        let real = launcher.canonicalize().unwrap();
        assert_eq!(
            yarn_global_manifest("opencode", &launcher, &real, &global).unwrap()["version"],
            "2.4.2"
        );
        assert!(yarn_global_manifest("codex", &launcher, &real, &global).is_none());
    }
    std::fs::write(package.join("bin/other.js"), "other").unwrap();
    std::fs::write(
        &launcher,
        r#"node "%~dp0\..\@opencode\cli\bin\other.js" %*"#,
    )
    .unwrap();
    assert!(yarn_global_manifest("opencode", &launcher, &launcher, &global).is_none());
    std::fs::write(global.join("package.json"), r#"{"dependencies":{}}"#).unwrap();
    std::fs::write(
        &launcher,
        r#"node "%~dp0\..\@opencode\cli\bin\opencode.js" %*"#,
    )
    .unwrap();
    assert!(yarn_global_manifest("opencode", &launcher, &launcher, &global).is_none());
}

#[cfg(unix)]
#[test]
fn vite_supports_separate_bin_and_data_directories() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("executables");
    let data = temp.path().join("global-data");
    let package = data.join("packages/@opencode/cli/release/lib/node_modules/@opencode/cli");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(data.join("bins")).unwrap();
    std::fs::create_dir_all(&package).unwrap();
    let vp = bin.join("vp");
    std::fs::write(&vp, "manager").unwrap();
    let launcher = bin.join("opencode");
    std::os::unix::fs::symlink(&vp, &launcher).unwrap();
    std::fs::write(
        data.join("bins/opencode.json"),
        r#"{"name":"opencode","source":"vp","package":"@opencode/cli","version":"2.4.2"}"#,
    )
    .unwrap();
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"@opencode/cli","version":"2.4.2"}"#,
    )
    .unwrap();
    let real = vp.canonicalize().unwrap();
    assert_eq!(
        vite_global_manifest_at("opencode", &launcher, &real, &bin, &data).unwrap()["version"],
        "2.4.2"
    );
    assert!(vite_global_manifest_at("opencode", &launcher, &real, &data, &bin).is_none());
    assert!(vite_global_manifest_at("codex", &launcher, &real, &bin, &data).is_none());
}

#[cfg(unix)]
#[test]
fn grok_custom_bin_does_not_require_the_default_launcher() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let downloads = home.join(".grok/downloads");
    let bin = home.join("custom-executables");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let target = downloads.join("grok-macos-aarch64");
    std::fs::write(&target, b"\x7fELF").unwrap();
    let launcher = bin.join("grok");
    std::os::unix::fs::symlink(&target, &launcher).unwrap();
    assert!(!home.join(".grok/bin/grok").exists());
    assert!(additional_script_install_at(
        "grok", &launcher, &target, &home
    ));
}

#[test]
fn codebuddy_script_install_recognizes_unix_and_windows_layouts() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let local_data = temp.path().join("local_data");

    let unix_ver = home.join(".local/share/codebuddy/versions/2.191.1");
    let win_ver = local_data.join("codebuddy/Data/versions/2.191.1");
    let win_vendor = win_ver.join("vendor");
    let win_bin = local_data.join("codebuddy/bin");
    let local_bin = home.join(".local/bin");
    for dir in [&unix_ver, &win_ver, &win_vendor, &win_bin, &local_bin] {
        std::fs::create_dir_all(dir).unwrap();
    }

    let unix_bin = unix_ver.join("codebuddy");
    let win_real = win_ver.join("codebuddy.exe");
    let win_launcher = win_bin.join("codebuddy.exe");
    let other_bin = local_bin.join("codebuddy");
    let nested_vendor = win_vendor.join("codebuddy.exe");
    for file in [
        &unix_bin,
        &win_real,
        &win_launcher,
        &other_bin,
        &nested_vendor,
    ] {
        std::fs::write(file, b"binary").unwrap();
    }

    let unix_canon = unix_bin.canonicalize().unwrap();
    let win_real_canon = win_real.canonicalize().unwrap();
    let win_launcher_canon = win_launcher.canonicalize().unwrap();
    let other_canon = other_bin.canonicalize().unwrap();
    let nested_canon = nested_vendor.canonicalize().unwrap();

    assert!(is_codebuddy_script_install(
        &unix_canon,
        &home,
        Some(&local_data)
    ));
    assert!(is_codebuddy_script_install(
        &win_real_canon,
        &home,
        Some(&local_data)
    ));
    assert!(is_codebuddy_script_install(
        &win_launcher_canon,
        &home,
        Some(&local_data)
    ));
    assert!(!is_codebuddy_script_install(
        &other_canon,
        &home,
        Some(&local_data)
    ));
    assert!(!is_codebuddy_script_install(
        &nested_canon,
        &home,
        Some(&local_data)
    ));
}

#[test]
fn pnpm_and_bun_global_package_verify_store_ownership() {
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
    let pnpm_shim = pnpm_home.join("claude.cmd");
    std::fs::write(
        &pnpm_shim,
        r#"@"%basedir%\global\5\.pnpm\@anthropic-ai+claude-code@2.1.341\node_modules\@anthropic-ai\claude-code\cli.js" %*"#,
    )
    .unwrap();
    let (home, pkg, manifest) = pnpm_global_package("claude", &pnpm_shim, &pnpm_shim).unwrap();
    assert_eq!(home, pnpm_home);
    assert_eq!(pkg, "@anthropic-ai/claude-code");
    assert_eq!(manifest["version"], "2.1.341");
    assert!(pnpm_global_package("codex", &pnpm_shim, &pnpm_shim).is_none());

    let pnpm9_shim = pnpm_home.join("claude");
    std::fs::write(
        &pnpm9_shim,
        r#"#!/bin/sh
exec node "$basedir/global/5/node_modules/.pnpm/@anthropic-ai+claude-code@2.1.341/node_modules/@anthropic-ai/claude-code/cli.js" "$@""#,
    )
    .unwrap();
    let (home9, pkg9, manifest9) = pnpm_global_package("claude", &pnpm9_shim, &pnpm9_shim).unwrap();
    assert_eq!(home9, pnpm_home);
    assert_eq!(pkg9, "@anthropic-ai/claude-code");
    assert_eq!(manifest9["version"], "2.1.341");

    let unrelated = pnpm_home.join("codex.cmd");
    std::fs::write(&unrelated, "echo unrelated").unwrap();
    assert!(pnpm_global_package("claude", &unrelated, &unrelated).is_none());

    let bun_root = temp.path().join(".bun");
    let bun_bin = bun_root.join("bin");
    let bun_pkg = bun_root.join("install/global/node_modules/openclaw");
    std::fs::create_dir_all(&bun_bin).unwrap();
    std::fs::create_dir_all(&bun_pkg).unwrap();
    std::fs::write(
        bun_root.join("install/global/package.json"),
        r#"{"dependencies":{"openclaw":"1.2.3"}}"#,
    )
    .unwrap();
    std::fs::write(
        bun_pkg.join("package.json"),
        r#"{"name":"openclaw","version":"1.2.3","bin":{"openclaw":"openclaw.mjs"}}"#,
    )
    .unwrap();
    let bun_entry = bun_pkg.join("openclaw.mjs");
    std::fs::write(&bun_entry, "console.log('ok')").unwrap();
    let bun_launcher = bun_bin.join("openclaw");
    std::fs::write(&bun_launcher, "launcher").unwrap();
    let (root, bun_pkg_name, bun_manifest) = bun_global_package(
        "openclaw",
        &bun_launcher,
        &bun_entry.canonicalize().unwrap(),
    )
    .unwrap();
    assert_eq!(root, bun_root);
    assert_eq!(bun_pkg_name, "openclaw");
    assert_eq!(bun_manifest["version"], "1.2.3");
}

#[test]
fn pnpm_v11_v12_bin_and_hashed_global_layout_verify_store_ownership() {
    let temp = tempfile::tempdir().unwrap();
    let pnpm_home = temp.path().join("pnpm");
    let pnpm_bin = pnpm_home.join("bin");
    let v11_dir = pnpm_home.join("global/v11");
    let hashed_store = v11_dir.join("abc123def");
    #[cfg(unix)]
    let store_target = {
        let target = temp.path().join("pnpm-store/v11/abc123def");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&v11_dir).unwrap();
        std::os::unix::fs::symlink(&target, &hashed_store).unwrap();
        target
    };
    #[cfg(not(unix))]
    let store_target = {
        std::fs::create_dir_all(&hashed_store).unwrap();
        hashed_store.clone()
    };
    let pkg_dir = store_target.join("node_modules/@anthropic-ai/claude-code");
    std::fs::create_dir_all(&pnpm_bin).unwrap();
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        store_target.join("package.json"),
        r#"{"dependencies":{"@anthropic-ai/claude-code":"2.1.341"}}"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"@anthropic-ai/claude-code","version":"2.1.341"}"#,
    )
    .unwrap();
    let real_cli = pkg_dir.join("cli.js");
    std::fs::write(&real_cli, "console.log('claude')").unwrap();

    let shim = pnpm_bin.join("claude.cmd");
    std::fs::write(
        &shim,
        r#"@"%basedir%\..\global\v11\abc123def\.pnpm\@anthropic-ai+claude-code@2.1.341\node_modules\@anthropic-ai\claude-code\cli.js" %*"#,
    )
    .unwrap();
    let (home, pkg, manifest) = pnpm_global_package("claude", &shim, &shim).unwrap();
    assert_eq!(home, pnpm_home);
    assert_eq!(pkg, "@anthropic-ai/claude-code");
    assert_eq!(manifest["version"], "2.1.341");
    assert_eq!(
        alternate_global_manifest("claude", &shim, &shim).map(|(source, _)| source),
        Some("pnpm")
    );

    let legacy_shim = pnpm_bin.join("claude-nm.cmd");
    std::fs::write(
        &legacy_shim,
        r#"@"%basedir%\..\global\v11\abc123def\node_modules\.pnpm\@anthropic-ai+claude-code@2.1.341\node_modules\@anthropic-ai\claude-code\cli.js" %*"#,
    )
    .unwrap();
    assert_eq!(
        pnpm_global_package("claude", &legacy_shim, &legacy_shim).map(|(_, p, _)| p),
        Some("@anthropic-ai/claude-code")
    );

    // Unix-style symlink directly resolving into global/v11/<hash>/node_modules/...
    let unix_launcher = pnpm_bin.join("claude");
    std::fs::write(&unix_launcher, "native-or-symlink").unwrap();
    let (home_real, pkg_real, _) =
        pnpm_global_package("claude", &unix_launcher, &real_cli.canonicalize().unwrap()).unwrap();
    assert_eq!(home_real, pnpm_home);
    assert_eq!(pkg_real, "@anthropic-ai/claude-code");

    // Unrelated hash directory must not match a shim pointing to a different hash.
    let other_shim = pnpm_bin.join("claude-other.cmd");
    std::fs::write(
        &other_shim,
        r#"@"%basedir%\..\global\v11\other999\.pnpm\@anthropic-ai+claude-code@2.1.341\node_modules\@anthropic-ai\claude-code\cli.js" %*"#,
    )
    .unwrap();
    assert!(pnpm_global_package("claude", &other_shim, &other_shim).is_none());
}

#[cfg(target_os = "windows")]
#[test]
fn windows_npm_cmd_shim_resolves_node_via_normalized_nvm_path() {
    let temp = tempfile::tempdir().unwrap();
    let global_dir = temp.path().join("node_global");
    let nvm_root = temp.path().join("Author Software").join("nvm");
    let nvm_nodejs = nvm_root.join(".nodejs");
    std::fs::create_dir_all(&global_dir).unwrap();
    std::fs::create_dir_all(&nvm_nodejs).unwrap();

    std::fs::write(
        nvm_nodejs.join("node.cmd"),
        "@echo off\r\necho 0.3.0-rc.2\r\n",
    )
    .unwrap();

    let dsh_cmd = global_dir.join("dsh.cmd");
    std::fs::write(
        &dsh_cmd,
        "@ECHO off\r\n\
         GOTO start\r\n\
         :find_dp0\r\n\
         SET dp0=%~dp0\r\n\
         EXIT /b\r\n\
         :start\r\n\
         SETLOCAL\r\n\
         CALL :find_dp0\r\n\
         IF EXIST \"%dp0%\\node.exe\" (\r\n\
           SET \"_prog=%dp0%\\node.exe\"\r\n\
         ) ELSE (\r\n\
           SET \"_prog=node\"\r\n\
         )\r\n\
         endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & set PATHEXT=%PATHEXT:;.JS;=;% & \"%_prog%\" \"%dp0%\\node_modules\\@deepseek-ai\\dsh\\lib\\bin.js\" %*\r\n",
    )
    .unwrap();

    let raw_nvm_entry = format!("{}\\\\.nodejs", nvm_root.display());
    let merged_path = merge_path_segments_win(&[&global_dir.display().to_string(), &raw_nvm_entry]);
    assert!(!merged_path.contains(r"\\.nodejs"));
    assert!(merged_path.contains(r"\.nodejs"));

    let canonical_dsh = std::fs::canonicalize(&dsh_cmd).unwrap();
    let output = run_probe_version_command(
        &canonical_dsh,
        &merged_path,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .expect("npm .cmd shim should run");
    assert!(
        output.status.success(),
        "npm .cmd shim failed: {}",
        decode_command_output(&output.stderr)
    );
    assert_eq!(decode_command_output(&output.stdout).trim(), "0.3.0-rc.2");
}

#[test]
fn custom_npm_prefix_and_external_managers_classify_consistently() {
    let temp = tempfile::tempdir().unwrap();

    // Custom npm prefix (e.g. F:\codex_workspace\tools\copilot) without a sibling npm
    // must classify as "npm", including Windows mixed-case NODE_MODULES shims.
    let custom_root = temp.path().join("tools").join("copilot");
    let custom_bin = if cfg!(windows) {
        custom_root.clone()
    } else {
        custom_root.join("bin")
    };
    let pkg_dir = if cfg!(windows) {
        custom_root.join("node_modules/@github/copilot")
    } else {
        custom_root.join("lib/node_modules/@github/copilot")
    };
    std::fs::create_dir_all(&custom_bin).unwrap();
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"@github/copilot","version":"1.0.123"}"#,
    )
    .unwrap();
    let entry_js = pkg_dir.join("index.js");
    std::fs::write(&entry_js, "console.log('copilot')").unwrap();
    let launcher = custom_bin.join(if cfg!(windows) {
        "copilot.cmd"
    } else {
        "copilot"
    });
    std::fs::write(
        &launcher,
        "@\"%~dp0\\NODE_MODULES\\@github\\copilot\\index.js\" %*\r\n",
    )
    .unwrap();
    let real = if cfg!(windows) {
        launcher.canonicalize().unwrap()
    } else {
        entry_js.canonicalize().unwrap()
    };
    assert_eq!(
        infer_install_source_for_install("copilot", &launcher, &real),
        "npm"
    );

    // Scoop-managed Node global npm package (no .shim) classifies as "npm", not "scoop".
    let scoop_node_bin = temp.path().join("scoop/apps/nodejs24/current/bin");
    let scoop_pkg_dir = scoop_node_bin.join(if cfg!(windows) {
        "node_modules/@deepseek-ai/dsh"
    } else {
        "../lib/node_modules/@deepseek-ai/dsh"
    });
    std::fs::create_dir_all(&scoop_node_bin).unwrap();
    std::fs::create_dir_all(&scoop_pkg_dir).unwrap();
    std::fs::write(
        scoop_pkg_dir.join("package.json"),
        r#"{"name":"@deepseek-ai/dsh","version":"0.3.0"}"#,
    )
    .unwrap();
    let scoop_dsh_entry = scoop_pkg_dir.join("cli.js");
    std::fs::write(&scoop_dsh_entry, "console.log('dsh')").unwrap();
    let scoop_dsh_launcher = scoop_node_bin.join(if cfg!(windows) { "dsh.cmd" } else { "dsh" });
    std::fs::write(
        &scoop_dsh_launcher,
        "@\"%~dp0\\node_modules\\@deepseek-ai\\dsh\\cli.js\" %*\r\n",
    )
    .unwrap();
    let scoop_dsh_real = if cfg!(windows) {
        scoop_dsh_launcher.canonicalize().unwrap()
    } else {
        scoop_dsh_entry.canonicalize().unwrap()
    };
    assert_eq!(
        infer_install_source_for_install("dsh", &scoop_dsh_launcher, &scoop_dsh_real),
        "npm"
    );

    #[cfg(target_os = "windows")]
    {
        let scoop_shims = temp.path().join("scoop/shims");
        std::fs::create_dir_all(&scoop_shims).unwrap();
        let scoop_exe = scoop_shims.join("copilot.exe");
        std::fs::write(&scoop_exe, b"MZ\x90\x00").unwrap();
        std::fs::write(
            scoop_shims.join("copilot.shim"),
            "path = \"D:\\scoop\\apps\\copilot-cli\\current\\copilot.exe\"\r\n",
        )
        .unwrap();
        assert_eq!(
            infer_install_source_for_install("copilot", &scoop_exe, &scoop_exe),
            "scoop"
        );
    }

    assert_eq!(
        infer_install_source(Path::new(r"C:\ProgramData\chocolatey\bin\opencode.exe")),
        "choco"
    );
    assert_eq!(
        infer_install_source(Path::new("/nix/store/abc-gemini/bin/gemini")),
        "nix"
    );
    assert_eq!(
        infer_install_source(Path::new("/home/me/.nix-profile/bin/gemini")),
        "nix"
    );

    // Copilot Windows per-user MSI layout verification
    let msi_local = temp.path().join("localappdata");
    let msi_exe = msi_local.join("GitHubCopilotCLI/copilot.exe");
    std::fs::create_dir_all(msi_exe.parent().unwrap()).unwrap();
    std::fs::write(&msi_exe, b"MZ\x90\x00").unwrap();
    assert!(is_copilot_windows_msi_install_at(
        &msi_exe, &msi_exe, &msi_local
    ));
    let non_native = msi_local.join("GitHubCopilotCLI/copilot-script.exe");
    std::fs::write(&non_native, "echo not native").unwrap();
    assert!(!is_copilot_windows_msi_install_at(
        &msi_exe,
        &non_native,
        &msi_local
    ));
    let other_exe = temp.path().join("other/copilot.exe");
    std::fs::create_dir_all(other_exe.parent().unwrap()).unwrap();
    std::fs::write(&other_exe, b"MZ\x90\x00").unwrap();
    assert!(!is_copilot_windows_msi_install_at(
        &other_exe, &other_exe, &msi_local
    ));
    assert!(!is_copilot_windows_msi_install_at(
        &msi_exe, &other_exe, &msi_local
    ));
}

#[cfg(target_os = "windows")]
#[test]
#[serial_test::serial]
fn copilot_windows_msi_is_classified_as_msi() {
    let temp = tempfile::tempdir().unwrap();
    let _env = crate::test_support::EnvVars::new().set("LOCALAPPDATA", temp.path());
    let msi_exe = temp.path().join("GitHubCopilotCLI").join("copilot.exe");
    std::fs::create_dir_all(msi_exe.parent().unwrap()).unwrap();
    std::fs::write(&msi_exe, b"MZ\x90\x00").unwrap();
    let real = msi_exe.canonicalize().unwrap();
    assert_eq!(
        infer_install_source_for_install("copilot", &msi_exe, &real),
        "msi"
    );
}

#[test]
fn nvm_windows_proxy_resolves_to_its_single_install() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical tempdir");
    let shim = root.join(".shim");
    let version = root.join("installs").join("v26.13.1");
    std::fs::create_dir_all(&shim).expect("shim dir");
    std::fs::create_dir_all(&version).expect("version dir");
    std::fs::write(root.join("proxy.exe"), b"nvm proxy").expect("proxy");
    let proxy = shim.join("opencode.exe");
    std::fs::write(&proxy, b"nvm proxy").expect("proxy copy");
    let npm = tool_executable_candidates("opencode", &version).remove(0);
    std::fs::write(&npm, b"@echo off").expect("npm shim");
    let search_paths = vec![shim.clone(), version.clone()];

    // The only install belongs to a Node version that is not in use.
    assert_eq!(
        nvm_windows_proxy_target(
            "opencode",
            &proxy,
            &proxy,
            None,
            std::slice::from_ref(&shim)
        ),
        None
    );

    let mut path_default = Some(proxy.clone());
    let (path, real) = resolve_nvm_windows_proxy_install(
        "opencode",
        proxy.clone(),
        proxy.clone(),
        None,
        &search_paths,
        &mut path_default,
    );
    assert_eq!(path, npm);
    assert_eq!(real, npm);
    assert_eq!(path_default, Some(npm.clone()));

    // Another tool installed only in some other place keeps its proxy.
    assert_eq!(
        nvm_windows_proxy_target("codex", &proxy, &proxy, None, &search_paths),
        None
    );

    // Two Node versions with the tool: which one the proxy runs is unknown.
    let other = root.join("installs").join("v24.0.0");
    std::fs::create_dir_all(&other).expect("other version");
    let other_npm = tool_executable_candidates("opencode", &other).remove(0);
    std::fs::write(&other_npm, b"@echo off").expect("other npm shim");
    let mut path_default = Some(proxy.clone());
    let (path, _) = resolve_nvm_windows_proxy_install(
        "opencode",
        proxy.clone(),
        proxy.clone(),
        None,
        &search_paths,
        &mut path_default,
    );
    assert_eq!(path, proxy);
    assert_eq!(path_default, Some(proxy.clone()));
    std::fs::remove_file(&other_npm).expect("remove other npm shim");

    // A real binary that merely sits next to an nvm root is not a proxy.
    std::fs::write(&proxy, b"real opencode").expect("real binary");
    assert_eq!(
        nvm_windows_proxy_target("opencode", &proxy, &proxy, None, &search_paths),
        None
    );
    std::fs::write(&proxy, b"nvm proxy").expect("proxy copy");
    let launcher = shim.join("opencode.cmd");
    std::fs::write(&launcher, b"nvm proxy").expect("non-exe copy");
    assert_eq!(
        nvm_windows_proxy_target("opencode", &launcher, &launcher, None, &search_paths),
        None
    );
    assert_eq!(
        nvm_windows_proxy_target("opencode", &proxy, &proxy, None, &search_paths),
        Some(npm)
    );
}

#[test]
fn nvm_windows_proxy_resolves_to_the_active_version() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical tempdir");
    let shim = root.join(".shim");
    std::fs::create_dir_all(&shim).expect("shim dir");
    std::fs::write(root.join("proxy.exe"), b"nvm proxy").expect("proxy");
    let proxy = shim.join("codex.exe");
    std::fs::write(&proxy, b"nvm proxy").expect("proxy copy");
    // InstallRoot can be moved away from the nvm root.
    let installs = root.join("elsewhere");
    for version in ["v24.0.0", "v26.13.1"] {
        let dir = installs.join(version);
        std::fs::create_dir_all(&dir).expect("version dir");
        let npm = tool_executable_candidates("codex", &dir).remove(0);
        std::fs::write(npm, b"@echo off").expect("npm shim");
    }
    let search_paths = vec![shim.clone()];

    // `npm prefix -g` found nothing and two versions have the tool: only the
    // version nvm has enabled tells which one the proxy runs.
    assert_eq!(
        nvm_windows_proxy_target("codex", &proxy, &proxy, None, &search_paths),
        None
    );
    let active = nvm_windows_version_dir(&installs, "24.0.0").expect("active version");
    let expected = tool_executable_candidates("codex", &installs.join("v24.0.0")).remove(0);
    let mut path_default = Some(proxy.clone());
    let (path, real) = resolve_nvm_windows_proxy_install(
        "codex",
        proxy.clone(),
        proxy.clone(),
        Some(&active),
        &search_paths,
        &mut path_default,
    );
    assert_eq!(path, expected);
    assert_eq!(real, expected);
    assert_eq!(path_default, Some(expected));

    // The enabled version does not have this tool: the proxy cannot run the copy
    // another version has, even when that one is on the search paths.
    let other = root.join("installs").join("v22.0.0");
    std::fs::create_dir_all(&other).expect("other version");
    let npm = tool_executable_candidates("claude", &other).remove(0);
    std::fs::write(npm, b"@echo off").expect("npm shim");
    let with_other = vec![shim.clone(), other];
    assert!(nvm_windows_proxy_target("claude", &proxy, &proxy, None, &with_other).is_some());
    assert_eq!(
        nvm_windows_proxy_target("claude", &proxy, &proxy, Some(&active), &with_other),
        None
    );
    // A real binary is never replaced, whatever version is enabled.
    let native = shim.join("codex-native.exe");
    std::fs::write(&native, b"real codex").expect("real binary");
    assert_eq!(
        nvm_windows_proxy_target("codex", &native, &native, Some(&active), &search_paths),
        None
    );

    assert_eq!(
        nvm_windows_version_dir(&installs, " v26.13.1 "),
        Some(installs.join("v26.13.1"))
    );
    for version in ["", "lts", "22.0.0", r"24.0.0\..\v26.13.1", "../elsewhere"] {
        assert_eq!(nvm_windows_version_dir(&installs, version), None);
    }
    // Relative roots (an unexpanded variable) must not follow the working directory.
    std::fs::create_dir_all("target/nvm-10995/v1.0.0").expect("relative dir");
    let relative = nvm_windows_version_dir(Path::new("target/nvm-10995"), "1.0.0");
    std::fs::remove_dir_all("target/nvm-10995").expect("remove relative dir");
    assert_eq!(relative, None);
}

#[test]
fn windows_forwarder_counts_as_the_install_it_runs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical tempdir");
    let native = root.join("Programs").join("open code");
    let npm = root.join("npm");
    for dir in [&native, &npm] {
        std::fs::create_dir_all(dir).expect("install dir");
    }
    let target = tool_executable_candidates("opencode", &native)
        .pop()
        .expect("candidate");
    std::fs::write(&target, b"native opencode").expect("native binary");
    let target_real = target.canonicalize().expect("canonical target");
    let forwarder = npm.join("opencode.cmd");
    let quoted = format!("\"{}\"", target.display());
    let search_paths = vec![npm.clone(), native.clone()];

    // The file from the report, then the one-line form with a UTF-8 BOM.
    for script in [
        format!("@ECHO off\r\n{quoted} %*\r\n"),
        format!("\u{feff}@{quoted} %*"),
    ] {
        std::fs::write(&forwarder, script).expect("forwarder");
        let real = forwarder.canonicalize().expect("canonical forwarder");
        let mut path_default = Some(real.clone());
        let resolved = resolve_windows_forwarder_install(
            "opencode",
            forwarder.clone(),
            real,
            &search_paths,
            &mut path_default,
        );
        assert_eq!(resolved, (target.clone(), target_real.clone()));
        assert_eq!(path_default, Some(target_real.clone()));
    }

    // With neither on PATH they are one candidate, not an ambiguous pair.
    assert_eq!(
        locate_enabled_tool_in("opencode", None, &[], None, &search_paths, |_| true).unwrap(),
        target
    );

    // A forwarder that is the PATH default stands for the listed install, so
    // disabling that install disables it too.
    let entry = ResolvedPathDefault {
        launcher: forwarder.clone(),
        real: forwarder.canonicalize().expect("canonical forwarder"),
    };
    let locate = |disabled: &[PathBuf]| {
        locate_enabled_tool_in(
            "opencode",
            None,
            disabled,
            Some(entry.clone()),
            &search_paths,
            |_| true,
        )
    };
    assert_eq!(locate(&[]).unwrap(), target);
    assert!(matches!(
        locate(std::slice::from_ref(&target_real)),
        Err(CliLookupError::Disabled)
    ));

    // The target is not an entry of this tool that the page would list.
    assert_eq!(
        windows_forwarder_target("opencode", &forwarder, std::slice::from_ref(&npm)),
        None
    );
    assert_eq!(
        windows_forwarder_target("codex", &forwarder, &search_paths),
        None
    );

    // Anything but a bare forward may run another install.
    for script in [
        format!(
            "@echo off\r\n{quoted} \"{}\" %*",
            npm.join("cli.js").display()
        ),
        format!("@echo off\r\n{quoted} --profile work %*"),
        format!("@echo off\r\n{quoted}"),
        format!("@echo off\r\n{quoted} %*\r\n{quoted} %*"),
        format!("@echo off\r\nset X=1\r\n{quoted} %*"),
        "@echo off\r\n\"opencode.exe\" %*".to_owned(),
        "@echo off\r\n\"%~dp0\\opencode.exe\" %*".to_owned(),
        String::new(),
    ] {
        std::fs::write(&forwarder, &script).expect("script");
        assert_eq!(windows_forwarder_command(&forwarder), None, "{script}");
    }
    // Only `.cmd` files are read as forwarders.
    let extensionless = npm.join("opencode");
    std::fs::write(&extensionless, format!("{quoted} %*")).expect("plain file");
    assert_eq!(windows_forwarder_command(&extensionless), None);
}
