#[cfg(unix)]
#[test]
#[serial_test::serial]
fn manager_metadata_queries_run_outside_the_launch_project() {
    use std::os::unix::fs::PermissionsExt;
    let home = crate::test_support::TestHome::new();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for manager in ["npm", "pnpm", "yarn", "bun"] {
        let executable = bin.join(manager);
        std::fs::write(&executable, "#!/bin/sh\n/bin/pwd -P\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let expected = crate::config::get_home_dir().canonicalize().unwrap();
    assert_ne!(
        std::env::current_dir().unwrap().canonicalize().unwrap(),
        expected
    );
    for query in [
        "npm",
        "pnpm",
        "pnpm-version",
        "npm-prefix",
        "bun-bin",
        "yarn",
        "yarn-bin",
        "yarn-dir",
    ] {
        let cwd = manager_query(bin.to_str().unwrap(), &[], query, true).unwrap();
        assert_eq!(std::path::Path::new(cwd.trim()), expected, "{query}");
    }
}

#[test]
fn installer_binding_keeps_arguments_and_rejects_other_managers() {
    assert_eq!(
        bind_install_executable(
            "npm install -g @openai/codex@latest",
            "npm",
            r#""C:\node tools\npm.cmd""#
        )
        .unwrap(),
        r#""C:\node tools\npm.cmd" install -g @openai/codex@latest"#
    );
    assert!(bind_install_executable("npm-extra install x", "npm", "npm.cmd").is_err());
    assert!(bind_install_executable("yarn global add x", "npm", "npm.cmd").is_err());
}

#[cfg(unix)]
#[test]
fn confirmed_homebrew_update_cannot_change_destination_or_command() {
    let dir = tempfile::tempdir().unwrap();
    let brew = dir.path().join("bin/brew");
    std::fs::create_dir_all(brew.parent().unwrap()).unwrap();
    std::fs::write(&brew, "").unwrap();
    let install = ToolInstallation {
        path: dir.path().join("bin/claude").display().to_string(),
        version: Some("2.1.323".into()),
        runnable: true,
        error: None,
        source: "homebrew".into(),
        is_path_default: false,
        real: dir.path().join("Caskroom/claude-code/2.1.323/claude"),
        exited_with_error: false,
    };
    let plan = plan_selected_tool_update("claude", &install).unwrap();
    assert_eq!(plan.source, "homebrew");
    assert!(plan.command.contains("upgrade --cask 'claude-code'"));
    assert!(matching_tool_update_plan("claude", std::slice::from_ref(&install), &plan).is_some());

    let mut altered = plan.clone();
    altered.command.push_str(" && another-command");
    assert!(
        matching_tool_update_plan("claude", std::slice::from_ref(&install), &altered).is_none()
    );
    altered = plan;
    altered.real_path = "/elsewhere/claude".into();
    assert!(matching_tool_update_plan("claude", &[install], &altered).is_none());
}

use super::*;

#[tokio::test]
async fn preferred_cli_rejects_launchers_outside_discovery() {
    let dir = tempfile::tempdir().unwrap();
    for tool in ["codex", "claude"] {
        assert!(supports_cli_preference(tool));
        let launcher = dir.path().join(tool);
        std::fs::write(&launcher, b"unsupported launcher").unwrap();
        let error = set_preferred_tool_installation(
            tool.into(),
            Some(launcher.to_str().unwrap().into()),
            Some(false),
        )
        .await
        .unwrap_err();
        assert_eq!(error, "The selected CLI is no longer available.");
    }
    for tool in [
        "gemini",
        "hermes",
        "kimi",
        "dsh",
        "omp",
        "copilot",
        "codebuddy",
    ] {
        assert!(!supports_cli_preference(tool), "{tool}");
    }
    let launcher = dir.path().join("dsh");
    std::fs::write(&launcher, b"unsupported launcher").unwrap();
    let error = set_preferred_tool_installation(
        "dsh".into(),
        Some(launcher.to_str().unwrap().into()),
        Some(false),
    )
    .await
    .unwrap_err();
    assert_eq!(error, "This environment does not support a CLI preference.");
}

#[test]
fn npm_channel_version_matches_script_allowlist_support() {
    assert_eq!(npm_supports_script_allowlist("10.9.4"), Some(false));
    assert_eq!(npm_supports_script_allowlist("11.15.0"), Some(false));
    assert_eq!(npm_supports_script_allowlist("11.16.0\n"), Some(true));
    assert_eq!(npm_supports_script_allowlist("12.0.0"), Some(true));
    assert_eq!(npm_supports_script_allowlist("unknown"), None);
}

#[test]
fn yarn_global_installs_require_classic() {
    assert!(is_yarn_classic("1.22.22\n"));
    for version in ["2.0.0", "4.5.1", "unknown", ""] {
        assert!(!is_yarn_classic(version));
    }
}

#[test]
fn direct_install_commands_match_the_selected_app_and_platform() {
    assert_eq!(
        app_install_command("codex", InstallMethod::Homebrew, "macos"),
        Ok("brew install --cask codex")
    );
    assert_eq!(
        app_install_command("opencode", InstallMethod::Homebrew, "linux"),
        Ok("brew install anomalyco/tap/opencode-v2")
    );
    assert!(app_install_command("codex", InstallMethod::Curl, "linux")
        .unwrap()
        .contains("https://chatgpt.com/codex/install.sh"));
    for (app, command) in [
        ("codex", "brew install --cask codex"),
        ("claude", "brew install --cask claude-code"),
    ] {
        assert_eq!(
            app_install_command(app, InstallMethod::Homebrew, "linux"),
            Ok(command)
        );
        assert!(app_install_command(app, InstallMethod::Homebrew, "windows").is_err());
    }
    assert!(app_install_command("codex", InstallMethod::Curl, "windows").is_err());
    assert_eq!(
        app_install_command("codebuddy", InstallMethod::Npm, "windows"),
        Ok("npm install -g @tencent-ai/codebuddy-code")
    );
    assert_eq!(
        app_install_command("codebuddy", InstallMethod::Pnpm, "linux"),
        Ok("pnpm add -g @tencent-ai/codebuddy-code")
    );
    assert_eq!(
        app_install_command("claude", InstallMethod::PnpmBuild, "windows"),
        Ok("pnpm add -g --allow-build=@anthropic-ai/claude-code @anthropic-ai/claude-code@latest")
    );
    assert_eq!(
        app_install_command("codex", InstallMethod::Pnpm, "windows"),
        Ok("pnpm add -g @openai/codex@latest")
    );
    assert_eq!(
        app_install_command("codex", InstallMethod::Yarn, "macos"),
        Ok("yarn global add @openai/codex")
    );
    assert_eq!(
        app_install_command("codex", InstallMethod::Bun, "linux"),
        Ok("bun install -g @openai/codex@latest")
    );
    assert_eq!(
        app_install_command("openclaw", InstallMethod::PnpmBuild, "windows"),
        Ok("pnpm add -g --allow-build=openclaw openclaw@latest")
    );
    assert_eq!(
        app_install_command("agy", InstallMethod::Homebrew, "macos"),
        Ok("brew install --cask antigravity-cli")
    );
    assert!(app_install_command("agy", InstallMethod::Homebrew, "linux").is_err());
    assert_eq!(
        app_install_command("omp", InstallMethod::Homebrew, "linux"),
        Ok("brew install can1357/tap/omp")
    );
    assert_eq!(
        app_install_command("copilot", InstallMethod::Homebrew, "macos"),
        Ok("brew install --cask copilot-cli")
    );
    assert!(app_install_command("copilot", InstallMethod::Homebrew, "linux").is_err());
    for method in [
        InstallMethod::NpmLegacy,
        InstallMethod::NpmModern,
        InstallMethod::Bun,
        InstallMethod::PnpmBuild,
        InstallMethod::Yarn,
    ] {
        let cmd = app_install_command("opencode", method, "windows")
            .expect("opencode v2 package manager should be available on windows");
        assert!(cmd.contains("@opencode/cli"));
    }
    for method in [
        InstallMethod::Npm,
        InstallMethod::Curl,
        InstallMethod::Homebrew,
    ] {
        assert!(app_install_command("opencode", method, "windows").is_err());
    }
    assert!(!pnpm_supports_allow_build("10.3.0"));
    assert!(pnpm_supports_allow_build("10.4.0"));
    assert!(app_install_command("workbuddy", InstallMethod::Homebrew, "macos").is_err());
    for platform in ["macos", "linux", "windows"] {
        assert!(app_install_command("dsh", InstallMethod::Yarn, platform).is_err());
    }
    for platform in ["macos", "linux"] {
        assert_eq!(
            app_install_command("qoder", InstallMethod::Homebrew, platform),
            Ok("brew install --cask qoderai/qoder/qodercli")
        );
        assert!(app_install_command("qodercn", InstallMethod::Homebrew, platform).is_err());
    }
    for (tool, url, package) in [
        ("qoder", "https://qoder.com/install", "@qoder-ai/qodercli"),
        (
            "qodercn",
            "https://qoder.cn/install",
            "@qodercn-ai/qoderclicn",
        ),
    ] {
        for platform in ["macos", "linux"] {
            assert!(app_install_command(tool, InstallMethod::Curl, platform)
                .unwrap()
                .contains(url));
        }
        assert!(app_install_command(tool, InstallMethod::Curl, "windows").is_err());
        assert_eq!(
            app_install_command(tool, InstallMethod::Npm, "windows").unwrap(),
            format!("npm install -g {package}@latest")
        );
    }
    for app in [
        "claude",
        "codebuddy",
        "codex",
        "grok",
        "openclaw",
        "hermes",
        "pi",
        "mcode",
        "kimi",
        "agy",
        "omp",
        "qoder",
        "qodercn",
    ] {
        let cmd = app_install_command(app, InstallMethod::Powershell, "windows").unwrap();
        assert!(!cmd.is_empty(), "{app}");
        assert!(app_install_command(app, InstallMethod::Powershell, "macos").is_err());
        assert!(app_install_command(app, InstallMethod::Powershell, "linux").is_err());
    }
    for app in ["claude", "qoder", "qodercn"] {
        let cmd = app_install_command(app, InstallMethod::Cmd, "windows").unwrap();
        assert!(cmd.contains("install.cmd"), "{app}");
        assert!(app_install_command(app, InstallMethod::Cmd, "macos").is_err());
        assert!(app_install_command(app, InstallMethod::Cmd, "linux").is_err());
    }
}

#[test]
fn windows_terminal_install_method_follows_preferred_terminal() {
    assert!(!windows_terminal_method_allowed(
        InstallMethod::Powershell,
        None
    ));
    assert!(!windows_terminal_method_allowed(
        InstallMethod::Powershell,
        Some("")
    ));
    assert!(!windows_terminal_method_allowed(
        InstallMethod::Powershell,
        Some("cmd")
    ));
    assert!(windows_terminal_method_allowed(
        InstallMethod::Powershell,
        Some("powershell")
    ));
    assert!(windows_terminal_method_allowed(
        InstallMethod::Powershell,
        Some("wt")
    ));
    assert!(!windows_terminal_method_allowed(
        InstallMethod::Powershell,
        Some("unknown")
    ));

    assert!(windows_terminal_method_allowed(InstallMethod::Cmd, None));
    assert!(windows_terminal_method_allowed(
        InstallMethod::Cmd,
        Some("")
    ));
    assert!(windows_terminal_method_allowed(
        InstallMethod::Cmd,
        Some("cmd")
    ));
    assert!(!windows_terminal_method_allowed(
        InstallMethod::Cmd,
        Some("powershell")
    ));
    assert!(windows_terminal_method_allowed(
        InstallMethod::Cmd,
        Some("wt")
    ));
    assert!(!windows_terminal_method_allowed(
        InstallMethod::Cmd,
        Some("unknown")
    ));

    for terminal in [None, Some(""), Some("cmd"), Some("powershell"), Some("wt")] {
        assert!(windows_terminal_method_allowed(
            InstallMethod::Npm,
            terminal
        ));
    }
}

#[test]
fn windows_terminal_install_batches_handle_paths_and_urls() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    let decode_ps_script = |batch: &str| {
        let encoded = batch.trim_end().rsplit_once(" -EncodedCommand ").unwrap().1;
        let bytes = STANDARD.decode(encoded).unwrap();
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16(&units).unwrap()
    };

    let ps_launcher = Path::new(r"\\?\C:\Users\o'brien%20\powershell.exe");
    for app in [
        "claude",
        "codebuddy",
        "codex",
        "grok",
        "openclaw",
        "hermes",
        "pi",
        "mcode",
        "kimi",
        "agy",
        "omp",
        "qoder",
        "qodercn",
    ] {
        let cmd = app_install_command(app, InstallMethod::Powershell, "windows").unwrap();
        let batch = windows_powershell_batch(cmd, ps_launcher).unwrap();
        assert!(!batch.contains(r"\\?\"), "{batch}");
        assert!(
            batch.contains(r#""C:\Users\o'brien%%20\powershell.exe""#),
            "{batch}"
        );
        assert!(
            batch.contains("-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand "),
            "{batch}"
        );
        assert!(!batch.contains("call "), "{batch}");
        let script = decode_ps_script(&batch);
        assert!(!script.contains("$ErrorActionPreference"), "{script}");
        assert!(
            script.contains("$ProgressPreference = 'SilentlyContinue'"),
            "{script}"
        );
        assert!(script.contains("function global:Read-Host"), "{script}");
        assert!(
            script.contains("Invoke-RestMethod -Uri 'https://"),
            "{script}"
        );
        assert!(
            script.contains("' -ErrorAction Stop; Invoke-Expression $__cc_switch_script"),
            "{script}"
        );
    }

    for bad in [
        "irm http://insecure.example/install.ps1 | iex",
        "irm https://example.com/a'b.ps1 | iex",
        "irm https://example.com/a.ps1; calc | iex",
        "curl -fsSL https://example.com/install.sh | bash",
    ] {
        assert!(windows_powershell_batch(bad, ps_launcher).is_err(), "{bad}");
    }

    let curl_launcher = Path::new(r"\\?\C:\Windows\System32\curl%1.exe");
    for app in ["claude", "qoder", "qodercn"] {
        let cmd = app_install_command(app, InstallMethod::Cmd, "windows").unwrap();
        let batch = windows_cmd_batch(cmd, curl_launcher).unwrap();
        assert!(!batch.contains(r"\\?\"), "{batch}");
        assert!(
            batch.contains(r#"cd /d "%~dp0" || exit /b %errorlevel%"#),
            "{batch}"
        );
        assert!(
            batch.contains(r#""C:\Windows\System32\curl%%1.exe" -fsSL "https://"#),
            "{batch}"
        );
        assert!(batch.contains(r#"-o "%~dp0install.cmd""#), "{batch}");
        assert!(batch.ends_with("\"%~dp0install.cmd\"\r\n"), "{batch}");
        assert!(!batch.contains("call "), "{batch}");
    }

    let curl_shim = Path::new(r"\\?\C:\tools\bin%1\curl.cmd");
    let shim_batch = windows_cmd_batch(
        app_install_command("claude", InstallMethod::Cmd, "windows").unwrap(),
        curl_shim,
    )
    .unwrap();
    assert!(shim_batch.contains(r#"call "C:\tools\bin%%%%1\curl.cmd" -fsSL "https://claude.ai/install.cmd" -o "%~dp0install.cmd""#), "{shim_batch}");
    assert!(
        shim_batch.ends_with("\"%~dp0install.cmd\"\r\n"),
        "{shim_batch}"
    );

    for bad in [
        "curl -fsSL http://insecure.example/install.cmd -o install.cmd && install.cmd",
        "curl -fsSL https://example.com/a&b.cmd -o install.cmd && install.cmd",
        "curl -fsSL https://example.com/a%20b.cmd -o install.cmd && install.cmd",
        "powershell -c irm https://example.com/install.ps1",
    ] {
        assert!(windows_cmd_batch(bad, curl_launcher).is_err(), "{bad}");
    }
}

/// 前端「应用」页的工具表（`TOOL_NAMES` / `TOOL_DISPLAY_NAMES`）对照
/// `tests/config/tools.json`，这份文件由这里从 [`TOOLS`] 生成。改了 `TOOLS` 后用
/// `CC_SWITCH_UPDATE_GOLDEN=1 cargo test tools_match_shared_fixture` 重新生成。
#[test]
fn tools_match_shared_fixture() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/config/tools.json");
    let tools: serde_json::Map<String, serde_json::Value> = TOOLS
        .iter()
        .map(|tool| (tool.id.to_string(), tool.display_name.into()))
        .collect();
    let expected = serde_json::to_string_pretty(&tools).unwrap() + "\n";
    if std::env::var_os("CC_SWITCH_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    let actual = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
            actual, expected,
            "tests/config/tools.json 和 TOOLS 不一致；确认改动后用 CC_SWITCH_UPDATE_GOLDEN=1 重新生成，再同步前端 TOOL_DISPLAY_NAMES"
        );
}

#[test]
fn portable_zip_url_matches_release_asset_names() {
    assert_eq!(
            portable_zip_url("4.0.12", false).as_deref(),
            Some("https://github.com/farion1231/cc-switch/releases/download/v4.0.12/CC-Switch-v4.0.12-Windows-Portable.zip")
        );
    assert_eq!(
            portable_zip_url("v4.1.0-beta.1", true).as_deref(),
            Some("https://github.com/farion1231/cc-switch/releases/download/v4.1.0-beta.1/CC-Switch-v4.1.0-beta.1-Windows-arm64-Portable.zip")
        );
    for bad in ["", "v", "latest", "4.0/../x", "4.0.0?x=1"] {
        assert!(portable_zip_url(bad, false).is_none(), "{bad}");
    }
}

#[test]
fn external_url_whitelist() {
    assert_eq!(
        validate_external_url("https://example.com/a").unwrap(),
        "https://example.com/a"
    );
    assert!(validate_external_url("http://localhost:3000").is_ok());
    assert!(validate_external_url("mailto:a@example.com").is_ok());
    assert_eq!(
        validate_external_url("example.com/docs").unwrap(),
        "https://example.com/docs"
    );
    for bad in [
        "javascript:alert(1)",
        "JavaScript:alert(1)",
        " javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,<script>alert(1)</script>",
        "vscode://open",
        "https://",
        "",
    ] {
        assert!(validate_external_url(bad).is_err(), "{bad}");
    }
}
use std::path::{Path, PathBuf};

#[tokio::test]
async fn lifecycle_coordinator_serializes_writes_and_rejects_duplicate_tools() {
    let coordinator = Arc::new(ToolLifecycleCoordinator::default());
    let output_dir = tempfile::tempdir().unwrap();
    let output = output_dir.path().join("installed.txt");
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (finish_tx, finish_rx) = std::sync::mpsc::channel();
    let first = {
        let coordinator = coordinator.clone();
        let output = output.clone();
        tokio::spawn(async move {
            coordinator
                .run(vec!["codex"], move |_| {
                    started_tx.send(()).unwrap();
                    finish_rx.recv().unwrap();
                    std::fs::write(output, "codex").unwrap();
                    Ok(())
                })
                .await
        })
    };
    started_rx.await.unwrap();

    // 独立调用者（例如重挂后的页面）不能重复启动正在执行的工具。
    assert_eq!(
        coordinator
            .run(vec!["codex"], |_| panic!("duplicate must not execute"))
            .await
            .unwrap_err(),
        "TOOL_ACTION_IN_PROGRESS"
    );
    // 批次部分取锁失败时，已取得的其他工具锁也必须释放。
    assert!(coordinator
        .run(vec!["claude", "codex"], |_| panic!(
            "batch must not execute"
        ))
        .await
        .is_err());

    let second_output = output.clone();
    let second = coordinator.run(vec!["claude"], move |_| {
        assert_eq!(std::fs::read_to_string(&second_output).unwrap(), "codex");
        std::fs::write(second_output, "codex,claude").unwrap();
        Ok(())
    });
    tokio::pin!(second);
    assert!(futures::poll!(second.as_mut()).is_pending());
    assert!(!output.exists(), "first write has not finished yet");
    assert_eq!(
        coordinator
            .run(vec!["claude"], |_| panic!(
                "queued duplicate must not execute"
            ))
            .await
            .unwrap_err(),
        "TOOL_ACTION_IN_PROGRESS"
    );

    finish_tx.send(()).unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap();
    assert_eq!(std::fs::read_to_string(output).unwrap(), "codex,claude");
}

#[tokio::test]
async fn lifecycle_coordinator_reports_queue_only_while_waiting() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let coordinator = Arc::new(ToolLifecycleCoordinator::default());
    let queued = Arc::new(AtomicUsize::new(0));
    let notice = |count: &Arc<AtomicUsize>| {
        let count = count.clone();
        move || {
            count.fetch_add(1, Ordering::SeqCst);
        }
    };

    // 没有别的写入在跑时直接执行，不显示排队
    coordinator
        .run_with_queue_notice(vec!["codex"], notice(&queued), |_| Ok(()))
        .await
        .unwrap();
    assert_eq!(queued.load(Ordering::SeqCst), 0);

    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
    let first = {
        let coordinator = coordinator.clone();
        tokio::spawn(async move {
            coordinator
                .run(vec!["codex"], move |_| {
                    started_tx.send(()).unwrap();
                    finish_rx.recv().unwrap();
                    Ok(())
                })
                .await
        })
    };
    started_rx.await.unwrap();
    let second = coordinator.run_with_queue_notice(vec!["claude"], notice(&queued), |_| Ok(()));
    tokio::pin!(second);
    assert!(futures::poll!(second.as_mut()).is_pending());
    assert_eq!(queued.load(Ordering::SeqCst), 1);

    finish_tx.send(()).unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap();
    assert_eq!(queued.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn lifecycle_coordinator_keeps_running_locks_when_caller_is_cancelled() {
    let coordinator = Arc::new(ToolLifecycleCoordinator::default());
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (finish_tx, finish_rx) = std::sync::mpsc::channel();
    let first = {
        let coordinator = coordinator.clone();
        tokio::spawn(async move {
            coordinator
                .run(vec!["codex"], move |_| {
                    started_tx.send(()).unwrap();
                    finish_rx.recv().unwrap();
                    Ok(())
                })
                .await
        })
    };
    started_rx.await.unwrap();
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    assert!(coordinator
        .run(vec!["codex"], |_| panic!(
            "running duplicate must not execute"
        ))
        .await
        .is_err());

    {
        let cancelled = coordinator.run(vec!["claude"], |_| {
            panic!("cancelled queued operation must not execute")
        });
        tokio::pin!(cancelled);
        assert!(futures::poll!(cancelled.as_mut()).is_pending());
    }
    // 尚未开始的排队请求取消后可以重试，但仍须等待正在运行的子任务退出。
    let retry = coordinator.run(vec!["claude"], |_| Ok(()));
    tokio::pin!(retry);
    assert!(futures::poll!(retry.as_mut()).is_pending());
    finish_tx.send(()).unwrap();
    retry.await.unwrap();
    coordinator.run(vec!["codex"], |_| Ok(())).await.unwrap();
}

#[tokio::test]
async fn lifecycle_coordinator_releases_locks_after_error_or_panic() {
    let coordinator = ToolLifecycleCoordinator::default();
    assert_eq!(
        coordinator
            .run(vec!["claude"], |_| Err("installer failed".to_string()))
            .await,
        Err("installer failed".to_string())
    );
    coordinator.run(vec!["claude"], |_| Ok(())).await.unwrap();
    assert!(coordinator
        .run(vec!["claude"], |_| panic!("installer panicked"))
        .await
        .unwrap_err()
        .contains("tool lifecycle task join error"));
    coordinator.run(vec!["claude"], |_| Ok(())).await.unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn concurrent_lifecycle_runs_use_independent_scripts() {
    let output_dir = tempfile::tempdir().unwrap();
    let outputs = [
        output_dir.path().join("first.txt"),
        output_dir.path().join("second.txt"),
    ];
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for output in &outputs {
            let barrier = &barrier;
            scope.spawn(move || {
                let command = format!("@echo off\r\n>\"{}\" echo %~f0\r\n", output.display());
                barrier.wait();
                let progress = ToolLifecycleProgress::noop();
                run_tool_lifecycle_silently(&command, "tool_update", &progress).unwrap();
            });
        }
    });
    let script_paths =
        outputs.map(|output| PathBuf::from(std::fs::read_to_string(output).unwrap().trim()));
    assert_ne!(script_paths[0], script_paths[1]);
    for script_path in script_paths {
        assert!(!script_path.exists(), "temporary script must be cleaned up");
        assert!(
            !script_path.parent().unwrap().exists(),
            "temporary directory must be cleaned up"
        );
    }
}

#[cfg(target_os = "windows")]
#[test]
fn windows_manager_paths_with_carets_and_percent_keep_exit_status() {
    let temp = tempfile::tempdir().unwrap();
    let managers = temp.path().join("manager ^ literal%PATH% tools");
    let scripts = temp.path().join("scripts^literal%PATH%cache");
    std::fs::create_dir_all(&managers).unwrap();
    std::fs::create_dir_all(&scripts).unwrap();
    let system_dir = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let native = managers.join("bun.exe");
    std::fs::copy(system_dir.join("cmd.exe"), &native).unwrap();
    let shim = managers.join("npm.cmd");
    std::fs::write(&shim, "@exit /b 17\r\n").unwrap();
    for (manager, path, args, expected) in [
        ("bun", native, "/D /C exit 23", 23),
        ("npm", shim, "--version", 17),
    ] {
        let text = windows_manager_batch(&format!("{manager} {args}"), manager, &path).unwrap();
        assert!(!text.contains("call "));
        let batch = scripts.join(format!("{manager}.bat"));
        std::fs::write(&batch, text).unwrap();
        let output = windows_lifecycle_command(&batch, system_dir.to_str().unwrap())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(expected), "{output:?}");
    }
}

#[cfg(target_os = "windows")]
#[test]
fn windows_lifecycle_ignores_a_project_local_manager() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("untrusted-project");
    let managers = temp.path().join("trusted-managers");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&managers).unwrap();
    std::fs::write(project.join("npm.cmd"), "@echo wrong-project-manager\r\n").unwrap();
    std::fs::write(managers.join("npm.cmd"), "@echo verified-path-manager\r\n").unwrap();
    let batch = temp.path().join("install.bat");
    std::fs::write(&batch, "@echo off\r\ncall npm --version\r\n").unwrap();
    let system_dir = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let effective = format!("{};{}", managers.display(), system_dir.display());
    let mut command = windows_lifecycle_command(&batch, &effective);
    assert_eq!(
        command.get_program(),
        system_dir.join("cmd.exe").as_os_str()
    );
    assert_eq!(command.get_current_dir(), Some(system_dir.as_path()));
    // Even an explicitly overridden CWD must not become an executable lookup root.
    let output = command.current_dir(&project).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        decode_command_output(&output.stdout).trim(),
        "verified-path-manager"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_lifecycle_restores_user_path_for_npm_and_its_child() {
    let root = tempfile::tempdir().unwrap();
    let npm_dir = root.path().join("npm 用户 & tools");
    let node_dir = root.path().join("node 用户 tools");
    std::fs::create_dir_all(&npm_dir).unwrap();
    std::fs::create_dir_all(&node_dir).unwrap();
    std::fs::write(
        npm_dir.join("npm.cmd"),
        "@echo off\r\ncmd /D /C cc_switch_lifecycle_test_node.cmd\r\nexit /b %errorlevel%\r\n",
    )
    .unwrap();
    std::fs::write(
        node_dir.join("cc_switch_lifecycle_test_node.cmd"),
        "@echo restored-user-path\r\n@exit /b 0\r\n",
    )
    .unwrap();
    let script = root.path().join("update.bat");
    std::fs::write(&script, "@echo off\r\ncall npm --version\r\n").unwrap();

    // Model an MSI-launched process with only the system directory on PATH.
    // Inject the registry contribution without modifying the real registry
    // or the test runner's process environment.
    let system_path = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let inherited = system_path.to_str().unwrap();
    let user_path = format!("{};{}", npm_dir.display(), node_dir.display());
    let effective = merge_path_segments_win(&[inherited, &user_path]);
    let parent_path = std::env::var_os("PATH");

    let missing = windows_lifecycle_command(&script, inherited)
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(
        !missing.status.success(),
        "npm must be absent on the narrow PATH"
    );

    let restored = windows_lifecycle_command(&script, &effective)
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(restored.status.success(), "{restored:?}");
    assert_eq!(
        decode_command_output(&restored.stdout).trim(),
        "restored-user-path"
    );
    assert_eq!(std::env::var_os("PATH"), parent_path);
}

#[cfg(target_os = "windows")]
#[test]
fn windows_lifecycle_runs_script_under_path_with_spaces_and_special_chars() {
    // %TEMP% 继承用户目录名，空格 + 括号会让 `cmd /C "<路径>"` 剥掉引号（#10067）。
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("Name With (Space) & 100% ^caret!");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("tool_install.bat");
    std::fs::write(&script, "@echo off\r\necho lifecycle-ran\r\nexit /b 0\r\n").unwrap();

    let output = windows_lifecycle_command(&script, &effective_path_string())
        .current_dir(std::env::var_os("SystemRoot").unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        decode_command_output(&output.stdout).trim(),
        "lifecycle-ran"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_lifecycle_preserves_process_path_priority_and_failure() {
    let root = tempfile::tempdir().unwrap();
    let preferred = root.path().join("process tools");
    let fallback = root.path().join("registry tools");
    std::fs::create_dir_all(&preferred).unwrap();
    std::fs::create_dir_all(&fallback).unwrap();
    std::fs::write(
        preferred.join("npm.cmd"),
        "@echo process-npm-failed 1>&2\r\n@exit /b 23\r\n",
    )
    .unwrap();
    std::fs::write(
        fallback.join("npm.cmd"),
        "@echo registry-npm\r\n@exit /b 0\r\n",
    )
    .unwrap();
    let script = root.path().join("update.bat");
    std::fs::write(&script, "@echo off\r\ncall npm --version\r\n").unwrap();
    let effective =
        merge_path_segments_win(&[preferred.to_str().unwrap(), fallback.to_str().unwrap()]);

    // 断言整段 stderr：临时目录在 \\wsl.localhost 下时（WSL2 nightly）以它为工作目录，
    // cmd 会先往 stderr 打一段「UNC paths are not supported」，所以换成系统目录
    let output = windows_lifecycle_command(&script, &effective)
        .current_dir(std::env::var_os("SystemRoot").unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(23));
    assert_eq!(
        finish_lifecycle_output(&output).unwrap_err(),
        "process-npm-failed"
    );
}

#[test]
fn npm_bin_collision_detection_and_hint() {
    let raw = [
        "npm error code EEXIST",
        "npm error path /home/me/.local/bin/pi",
        "npm error EEXIST: file already exists",
        "npm error File exists: /home/me/.local/bin/pi",
        "npm error Remove the existing file and try again, or run npm",
        "npm error with --force to overwrite files recklessly.",
        "npm notice",
        "npm notice New major version of npm available! 10.9.2 -> 11.6.0",
        "npm error A complete log of this run can be found in: /tmp/debug-0.log",
    ]
    .join("\n");
    let detail = append_npm_bin_collision_hint("npm error code EEXIST".to_string(), &raw);
    assert!(detail.contains("/home/me/.local/bin/pi.bak"));
    assert!(detail.contains("Do not use npm --force"));
    assert_eq!(
        npm_bin_collision_detail(&raw).as_deref(),
        Some("npm error code EEXIST\nnpm error File exists: /home/me/.local/bin/pi")
    );

    let win_raw =
            "npm error code EEXIST\nnpm error File exists: C:\\Users\\me\\AppData\\Roaming\\npm\\pi.cmd";
    assert_eq!(
        npm_bin_collision_path(win_raw),
        Some("C:\\Users\\me\\AppData\\Roaming\\npm\\pi.cmd")
    );

    // Non-collision errors are untouched.
    let other = "some tool failed with EEXIST while writing its cache";
    assert_eq!(
        append_npm_bin_collision_hint("cache write failed".to_string(), other),
        "cache write failed"
    );
    assert_eq!(npm_bin_collision_detail("npm error code E404"), None);
    assert_eq!(npm_bin_collision_detail("EEXIST without a path"), None);
}

#[test]
fn finish_lifecycle_output_decodes_powershell_clixml_stderr() {
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    use std::process::Output;

    let failed_status = std::process::ExitStatus::from_raw(1);
    let clixml_with_error = concat!(
        "#< CLIXML\n",
        "<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\">",
        "<Obj S=\"progress\"><PR N=\"Record\"><AV>Preparing</AV></PR></Obj>",
        "<Obj S=\"information\"><ToString>Pi was installed</ToString></Obj>",
        "<S S=\"Error\">Write-Error : &lt;boom&gt; &amp; &amp;lt;tag&amp;gt;_x000D__x000A_</S>",
        "<S S=\"Error\">At line:1 char:1_x000D__x000A_</S>",
        "</Objs>"
    );
    let output = Output {
        status: failed_status,
        stdout: b"ignored stdout".to_vec(),
        stderr: clixml_with_error.as_bytes().to_vec(),
    };
    let err = finish_lifecycle_output(&output).unwrap_err();
    assert!(!err.contains("#< CLIXML"), "{err}");
    assert!(!err.contains("<Objs"), "{err}");
    assert!(err.contains("Write-Error : <boom> & &lt;tag&gt;"), "{err}");
    assert!(err.contains("At line:1 char:1"), "{err}");

    let clixml_info_only = concat!(
        "#< CLIXML\n",
        "<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\">",
        "<Obj S=\"progress\"><PR N=\"Record\"><AV>Preparing</AV></PR></Obj>",
        "<Obj S=\"information\"><ToString>Pi was installed</ToString></Obj>",
        "</Objs>"
    );
    let fallback_output = Output {
        status: failed_status,
        stdout: b"installer failed on stdout\n".to_vec(),
        stderr: clixml_info_only.as_bytes().to_vec(),
    };
    assert_eq!(
        finish_lifecycle_output(&fallback_output).unwrap_err(),
        "installer failed on stdout"
    );

    let generic_wrapper = Output {
        status: failed_status,
        stdout: b"line 1\nnetwork timeout reaching downloads.claude.ai\n".to_vec(),
        stderr: b"Installation failed (exit code 1)\n".to_vec(),
    };
    assert_eq!(
        finish_lifecycle_output(&generic_wrapper).unwrap_err(),
        "line 1\nnetwork timeout reaching downloads.claude.ai\nInstallation failed (exit code 1)"
    );

    let mixed_plain_and_clixml = concat!(
            "#< CLIXML\r\n",
            "curl: (35) schannel: next InitializeSecurityContext failed: CRYPT_E_REVOCATION_OFFLINE\r\n",
            "error: Node.js archive download failed validation.\r\n",
            "<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\">",
            "<Obj S=\"progress\"><PR N=\"Record\"><AV>Preparing</AV></PR></Obj>",
            "<S S=\"warning\">Node.js archive download failed (attempt 1/3)</S>",
            "</Objs>\r\n",
            "MiniMax Code installation failed.\r\n"
        );
    let mixed_output = Output {
        status: failed_status,
        stdout: b"==> Downloading https://nodejs.org/dist/v22.19.0/node-v22.19.0-win-x64.zip\n"
            .to_vec(),
        stderr: mixed_plain_and_clixml.as_bytes().to_vec(),
    };
    let mixed_err = finish_lifecycle_output(&mixed_output).unwrap_err();
    assert!(!mixed_err.contains("#< CLIXML"), "{mixed_err}");
    assert!(!mixed_err.contains("<Objs"), "{mixed_err}");
    assert!(!mixed_err.contains("attempt 1/3"), "{mixed_err}");
    assert!(
        mixed_err.contains("CRYPT_E_REVOCATION_OFFLINE"),
        "{mixed_err}"
    );
    assert!(
        mixed_err.contains("error: Node.js archive download failed validation."),
        "{mixed_err}"
    );
    assert!(
        mixed_err.contains("MiniMax Code installation failed."),
        "{mixed_err}"
    );

    let plain_before_clixml = concat!(
        "native stderr before marker\n",
        "#< CLIXML\n",
        "<Objs Version=\"1.1.0.1\"><S S=\"Error\">script error_x000D__x000A_</S></Objs>\n"
    );
    let pre_marker_output = Output {
        status: failed_status,
        stdout: Vec::new(),
        stderr: plain_before_clixml.as_bytes().to_vec(),
    };
    assert_eq!(
        finish_lifecycle_output(&pre_marker_output).unwrap_err(),
        "native stderr before marker\nscript error"
    );
}

#[test]
fn windows_curl_revocation_config_preserves_user_curlrc_and_respects_explicit_choice() {
    assert!(!curlrc_sets_revocation_option(
        "# ssl-no-revoke\nproxy = http://127.0.0.1:7890\n"
    ));
    assert!(curlrc_sets_revocation_option("ssl-revoke-best-effort\n"));
    assert!(curlrc_sets_revocation_option(
        "  --no-ssl-revoke-best-effort\n"
    ));
    assert!(curlrc_sets_revocation_option("ssl-no-revoke\n"));
    assert!(curlrc_sets_revocation_option("--no-ssl-no-revoke\n"));
    assert!(curlrc_sets_revocation_option("\u{feff}ssl-no-revoke\n"));

    let root = tempfile::tempdir().unwrap();
    let empty_home = root.path().join("empty_home");
    let script_dir = root.path().join("script_fresh");
    std::fs::create_dir_all(&empty_home).unwrap();
    std::fs::create_dir_all(&script_dir).unwrap();
    let empty_candidates =
        build_windows_curlrc_candidates(None, None, None, Some(&empty_home), None, &[]);
    assert_eq!(
        prepare_windows_curl_home(&script_dir, &empty_candidates),
        Some(script_dir.clone())
    );
    assert_eq!(
        std::fs::read_to_string(script_dir.join("_curlrc")).unwrap(),
        "ssl-revoke-best-effort\n"
    );
    assert_eq!(
        std::fs::read_to_string(script_dir.join(".curlrc")).unwrap(),
        "ssl-revoke-best-effort\n"
    );

    let user_home = root.path().join("user_home");
    let script_merge = root.path().join("script_merge");
    std::fs::create_dir_all(&user_home).unwrap();
    std::fs::create_dir_all(&script_merge).unwrap();
    std::fs::write(
        user_home.join("_curlrc"),
        "\u{feff}# custom\nconnect-timeout = 20",
    )
    .unwrap();
    let user_candidates =
        build_windows_curlrc_candidates(None, None, None, Some(&user_home), None, &[]);
    assert_eq!(
        prepare_windows_curl_home(&script_merge, &user_candidates),
        Some(script_merge.clone())
    );
    assert_eq!(
        std::fs::read_to_string(script_merge.join("_curlrc")).unwrap(),
        "# custom\nconnect-timeout = 20\nssl-revoke-best-effort\n"
    );

    // XDG_CONFIG_HOME uses `curlrc` without a leading dot (not `.curlrc` / `_curlrc`).
    let xdg_dir = root.path().join("xdg");
    let script_xdg = root.path().join("script_xdg");
    std::fs::create_dir_all(&xdg_dir).unwrap();
    std::fs::create_dir_all(&script_xdg).unwrap();
    std::fs::write(xdg_dir.join(".curlrc"), "proxy = http://ignored:1\n").unwrap();
    std::fs::write(xdg_dir.join("_curlrc"), "proxy = http://ignored:2\n").unwrap();
    let xdg_candidates =
        build_windows_curlrc_candidates(None, Some(&xdg_dir), None, None, None, &[]);
    assert_eq!(find_existing_windows_curlrc(&xdg_candidates), None);
    std::fs::write(xdg_dir.join("curlrc"), "proxy = http://127.0.0.1:7890\n").unwrap();
    assert_eq!(
        prepare_windows_curl_home(&script_xdg, &xdg_candidates),
        Some(script_xdg.clone())
    );
    assert_eq!(
        std::fs::read_to_string(script_xdg.join("_curlrc")).unwrap(),
        "proxy = http://127.0.0.1:7890\nssl-revoke-best-effort\n"
    );

    // When XDG_CONFIG_HOME is unset, `HOME/.config/curlrc` is checked after `USERPROFILE`.
    let home_dir = root.path().join("home");
    let up_dir = root.path().join("userprofile");
    std::fs::create_dir_all(home_dir.join(".config")).unwrap();
    std::fs::create_dir_all(&up_dir).unwrap();
    std::fs::write(
        home_dir.join(".config").join("curlrc"),
        "proxy = http://home-cfg\n",
    )
    .unwrap();
    let home_cfg_candidates =
        build_windows_curlrc_candidates(None, None, Some(&home_dir), Some(&up_dir), None, &[]);
    assert_eq!(
        find_existing_windows_curlrc(&home_cfg_candidates),
        Some(home_dir.join(".config").join("curlrc"))
    );
    std::fs::write(up_dir.join("_curlrc"), "proxy = http://up\n").unwrap();
    assert_eq!(
        find_existing_windows_curlrc(&home_cfg_candidates),
        Some(up_dir.join("_curlrc"))
    );

    // Directory containing `curl.exe` on PATH is checked last for `.curlrc` / `_curlrc`,
    // skipping relative/empty PATH entries and following a Scoop `curl.shim` target dir.
    let curl_bin = root.path().join("curl_bin");
    let script_exe = root.path().join("script_exe");
    std::fs::create_dir_all(&curl_bin).unwrap();
    std::fs::create_dir_all(&script_exe).unwrap();
    std::fs::write(curl_bin.join("curl.exe"), b"").unwrap();
    std::fs::write(curl_bin.join("_curlrc"), "proxy = http://127.0.0.1:9999\n").unwrap();
    let path_env = std::env::join_paths([Path::new(""), Path::new("."), &curl_bin]).unwrap();
    let exe_dirs = find_curl_exe_dirs_in_path(&path_env.to_string_lossy());
    let exe_candidates = build_windows_curlrc_candidates(None, None, None, None, None, &exe_dirs);
    assert_eq!(
        prepare_windows_curl_home(&script_exe, &exe_candidates),
        Some(script_exe.clone())
    );
    assert_eq!(
        std::fs::read_to_string(script_exe.join("_curlrc")).unwrap(),
        "proxy = http://127.0.0.1:9999\nssl-revoke-best-effort\n"
    );

    let scoop_shims = root.path().join("scoop_shims");
    let scoop_real = root.path().join("scoop_curl_bin");
    std::fs::create_dir_all(&scoop_shims).unwrap();
    std::fs::create_dir_all(&scoop_real).unwrap();
    std::fs::write(scoop_shims.join("curl.exe"), b"").unwrap();
    // UTF-8 BOM in curl.shim (old Scoop / PowerShell 5.1 Set-Content) must still parse,
    // and the real Scoop curl dir must take priority over the shim dir when both have curlrc.
    std::fs::write(
        scoop_shims.join("curl.shim"),
        format!(
            "\u{feff}path = \"{}\"\r\n",
            scoop_real.join("curl.exe").display()
        ),
    )
    .unwrap();
    std::fs::write(scoop_shims.join("_curlrc"), "proxy = http://shim-dir\n").unwrap();
    std::fs::write(scoop_real.join("_curlrc"), "proxy = http://scoop-curl\n").unwrap();
    let scoop_path = std::env::join_paths([&scoop_shims]).unwrap();
    let scoop_dirs = find_curl_exe_dirs_in_path(&scoop_path.to_string_lossy());
    assert_eq!(scoop_dirs.first(), Some(&scoop_real));
    let scoop_candidates =
        build_windows_curlrc_candidates(None, None, None, None, None, &scoop_dirs);
    assert_eq!(
        find_existing_windows_curlrc(&scoop_candidates),
        Some(scoop_real.join("_curlrc"))
    );

    let explicit_home = root.path().join("explicit_home");
    let script_skip = root.path().join("script_skip");
    std::fs::create_dir_all(&explicit_home).unwrap();
    std::fs::create_dir_all(&script_skip).unwrap();
    std::fs::write(explicit_home.join(".curlrc"), "no-ssl-revoke-best-effort\n").unwrap();
    let explicit_candidates =
        build_windows_curlrc_candidates(Some(&explicit_home), None, None, None, None, &[]);
    assert_eq!(
        prepare_windows_curl_home(&script_skip, &explicit_candidates),
        None
    );
    assert!(!script_skip.join("_curlrc").exists());

    #[cfg(target_os = "windows")]
    {
        let unicode_dir = root.path().join("cc_switch_测试_curl");
        std::fs::create_dir_all(&unicode_dir).unwrap();
        let resolved = windows_curl_home_path(&unicode_dir);
        assert!(resolved.is_dir(), "{resolved:?}");
        assert_eq!(
            resolved.canonicalize().unwrap(),
            unicode_dir.canonicalize().unwrap()
        );
    }
}

#[test]
fn windows_system_proxy_and_git_bash_helpers_handle_common_layouts() {
    assert_eq!(
        parse_windows_system_proxy("127.0.0.1:10809", 15721),
        (
            Some("http://127.0.0.1:10809".to_string()),
            Some("http://127.0.0.1:10809".to_string()),
        )
    );
    assert_eq!(
        parse_windows_system_proxy(
            "http=127.0.0.1:8080;https=127.0.0.1:8443;socks=127.0.0.1:1080",
            15721
        ),
        (
            Some("http://127.0.0.1:8080".to_string()),
            Some("http://127.0.0.1:8443".to_string()),
        )
    );
    assert_eq!(
        parse_windows_system_proxy("127.0.0.1:15721", 15721),
        (None, None)
    );
    assert_eq!(
        windows_proxy_override_to_no_proxy(Some("localhost;192.168.*;<local>;127.0.0.1")),
        "localhost,192.168.*,127.0.0.1,::1"
    );
    assert_eq!(
        windows_proxy_override_to_no_proxy(None),
        "localhost,127.0.0.1,::1"
    );

    let root = tempfile::tempdir().unwrap();
    let git_root = root.path().join("Git");
    let git_cmd = git_root.join("cmd");
    let git_bin = git_root.join("bin");
    std::fs::create_dir_all(&git_cmd).unwrap();
    std::fs::create_dir_all(&git_bin).unwrap();
    std::fs::write(git_cmd.join("git.exe"), "").unwrap();
    let bash = git_bin.join("bash.exe");
    std::fs::write(&bash, "").unwrap();
    let joined = std::env::join_paths([git_cmd]).unwrap();
    assert_eq!(find_git_bash_in_path(&joined.to_string_lossy()), Some(bash));
}

#[cfg(target_os = "windows")]
#[test]
fn windows_powershell_prelude_accepts_default_read_host_and_breaks_prompt_loops() {
    let launcher = resolve_windows_powershell().expect("PowerShell should exist on Windows");
    let launcher_path = windows_shell_compatible_path(&launcher);
    let exe = win_double_quote(&launcher_path.to_string_lossy().replace('%', "%%"));
    let root = tempfile::tempdir().unwrap();
    let system_dir = std::env::var_os("SystemRoot").unwrap();

    let accept_body = concat!(
            "Set-StrictMode -Version Latest; ",
            "$answer = Read-Host 'Add C:\\pi\\bin to your user PATH now? [Y/n]'; ",
            "if (-not $answer -or $answer -notmatch '^(n|no)$') { Write-Output 'PATH_ACCEPTED' } else { exit 2 }"
        );
    let accept_encoded = tool_lifecycle_command::powershell_encoded_command(
        &windows_powershell_non_interactive_script(accept_body),
    );
    let accept_bat = root.path().join("accept.bat");
    std::fs::write(
            &accept_bat,
            format!(
                "@echo off\r\n@chcp 65001>nul\r\n{exe} -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {accept_encoded}\r\n"
            ),
        )
        .unwrap();
    let accept_out = windows_lifecycle_command(&accept_bat, &effective_path_string())
        .current_dir(&system_dir)
        .output()
        .unwrap();
    assert!(accept_out.status.success(), "{accept_out:?}");
    assert_eq!(
        decode_command_output(&accept_out.stdout).trim(),
        "PATH_ACCEPTED"
    );

    let loop_body = "Set-StrictMode -Version Latest; while ($true) { $a = Read-Host 'Enter y'; if ($a -eq 'y') { break } }";
    let loop_encoded = tool_lifecycle_command::powershell_encoded_command(
        &windows_powershell_non_interactive_script(loop_body),
    );
    let loop_bat = root.path().join("loop.bat");
    std::fs::write(
            &loop_bat,
            format!(
                "@echo off\r\n@chcp 65001>nul\r\n{exe} -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {loop_encoded}\r\n"
            ),
        )
        .unwrap();
    let loop_out = windows_lifecycle_command(&loop_bat, &effective_path_string())
        .current_dir(&system_dir)
        .output()
        .unwrap();
    assert!(!loop_out.status.success());
    let err = finish_lifecycle_output(&loop_out).unwrap_err();
    assert!(
        err.contains("Non-interactive installer requires input: Enter y"),
        "{err}"
    );
    assert!(!err.contains("#< CLIXML"), "{err}");

    let claude_like_body = "Set-StrictMode -Version Latest; $ErrorActionPreference = 'Stop'; Write-Output 'real error from binary'; Write-Error 'Installation failed (exit code 1)'; exit 1";
    let claude_encoded = tool_lifecycle_command::powershell_encoded_command(
        &windows_powershell_non_interactive_script(claude_like_body),
    );
    let claude_bat = root.path().join("claude_like.bat");
    std::fs::write(
            &claude_bat,
            format!(
                "@echo off\r\n@chcp 65001>nul\r\n{exe} -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {claude_encoded}\r\n"
            ),
        )
        .unwrap();
    let claude_out = windows_lifecycle_command(&claude_bat, &effective_path_string())
        .current_dir(&system_dir)
        .output()
        .unwrap();
    assert!(!claude_out.status.success());
    let claude_stderr = decode_command_output(&claude_out.stderr);
    assert!(!claude_stderr.contains("#< CLIXML"), "{claude_stderr}");
    assert!(!claude_stderr.contains("_total -gt 16"), "{claude_stderr}");
    assert_eq!(
        finish_lifecycle_output(&claude_out).unwrap_err(),
        "real error from binary\nInstallation failed (exit code 1)"
    );
}

fn mcode_custom_install(
    root_name: &str,
    layout: McodeLayout,
) -> (tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("apps").join(root_name);
    let entry = match layout {
        McodeLayout::Posix => root.join("bin").join("mcode"),
        McodeLayout::Windows => root.join("mcode.cmd"),
    };
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, "").unwrap();
    (
        dir,
        root.to_string_lossy().to_string(),
        entry.to_string_lossy().to_string(),
    )
}

fn write_mcode_receipt(root: &str, product: &str, owner: &str, prefix: &str, bom: bool) {
    let json = serde_json::json!({
        "schemaVersion": 2,
        "product": product,
        "updateOwner": owner,
        "prefix": prefix,
    })
    .to_string();
    let text = if bom { format!("\u{feff}{json}") } else { json };
    std::fs::write(Path::new(root).join("install.json"), text).unwrap();
}

#[test]
fn mcode_receipt_validation() {
    // Claims custom POSIX/Windows dirs (including root named `bin` and UTF-8 BOM).
    for (root_name, layout, bom) in [
        ("mcode", McodeLayout::Posix, false),
        ("bin", McodeLayout::Posix, false),
        ("mcode", McodeLayout::Windows, true),
        ("bin", McodeLayout::Windows, false),
    ] {
        let (_dir, root, entry) = mcode_custom_install(root_name, layout);
        write_mcode_receipt(&root, "minimax-code", "npm-prefix", &root, bom);
        assert_eq!(
            mcode_receipt_install_root(&entry, layout).as_deref(),
            Some(root.as_str()),
            "{root_name} / {layout:?}"
        );
    }

    // End-to-end: single install reruns installer in place instead of global npm.
    let (_dir, root, entry) = mcode_custom_install("mcode", McodeLayout::NATIVE);
    write_mcode_receipt(&root, "minimax-code", "npm-prefix", &root, false);
    let installs = vec![ToolInstallation {
        path: entry.clone(),
        version: Some("0.5.3".to_string()),
        runnable: true,
        error: None,
        exited_with_error: false,
        source: infer_install_source(Path::new(&entry)).to_string(),
        is_path_default: false,
        real: PathBuf::from(&entry),
    }];
    assert_eq!(
        installs_anchored_command("mcode", &installs),
        Some(mcode_installer_update_command(&root))
    );

    // Missing, foreign, or copied-prefix receipts are rejected.
    let layout = McodeLayout::NATIVE;
    let (_dir, _root, no_receipt) = mcode_custom_install("mcode", layout);
    assert_eq!(mcode_receipt_install_root(&no_receipt, layout), None);
    for (product, owner) in [
        ("other", "npm-prefix"),
        ("minimax-code", "managed-installer"),
    ] {
        let (_dir, root, entry) = mcode_custom_install("mcode", layout);
        write_mcode_receipt(&root, product, owner, &root, false);
        assert_eq!(mcode_receipt_install_root(&entry, layout), None);
    }
    let elsewhere = tempfile::tempdir().unwrap();
    let (_dir, root, entry) = mcode_custom_install("mcode", layout);
    write_mcode_receipt(
        &root,
        "minimax-code",
        "npm-prefix",
        &elsewhere.path().to_string_lossy(),
        false,
    );
    assert_eq!(mcode_receipt_install_root(&entry, layout), None);
}

#[cfg(target_os = "windows")]
#[test]
fn wsl_validation_and_path_helpers() {
    for ok in ["bash", "zsh", "sh", "fish", "dash", "/usr/bin/bash"] {
        assert!(is_valid_shell(ok), "{ok}");
    }
    for bad in ["powershell", "cmd", ""] {
        assert!(!is_valid_shell(bad), "{bad}");
    }
    assert!(is_valid_shell_flag("-c") && is_valid_shell_flag("-lc") && is_valid_shell_flag("-lic"));
    assert!(!is_valid_shell_flag("-x") && !is_valid_shell_flag("--login"));
    assert_eq!(default_flag_for_shell("/bin/dash"), "-c");
    assert_eq!(default_flag_for_shell("fish"), "-lc");
    assert_eq!(default_flag_for_shell("/usr/bin/zsh"), "-lic");

    assert!(is_valid_wsl_distro_name("Ubuntu-22.04") && is_valid_wsl_distro_name("my_distro"));
    assert!(
        !is_valid_wsl_distro_name("")
            && !is_valid_wsl_distro_name("distro with spaces")
            && !is_valid_wsl_distro_name(&"a".repeat(65))
    );

    assert_eq!(
        merge_path_segments_win(&[r"C:\a;C:\B;%SystemRoot%\system32", r"C:\b;C:\a", "",]),
        r"C:\a;C:\B;%SystemRoot%\system32"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn effective_path_keeps_process_entries_with_non_unicode_path() {
    use std::os::windows::ffi::OsStringExt;

    const CHILD: &str = "CC_SWITCH_TEST_NON_UNICODE_PATH";
    if std::env::var_os(CHILD).is_some() {
        assert!(std::env::var("PATH").is_err());
        let effective = effective_path_string();
        assert!(effective.starts_with(r"C:\cc-switch-path-test;"));
        assert!(effective.contains(r";D:\cc-switch-path-test"));
        return;
    }
    let mut path: Vec<u16> = r"C:\cc-switch-path-test;C:\".encode_utf16().collect();
    path.push(0xD800); // Unpaired UTF-16 surrogate.
    path.extend(r";D:\cc-switch-path-test".encode_utf16());
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "commands::misc::tests::effective_path_keeps_process_entries_with_non_unicode_path",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("PATH", std::ffi::OsString::from_wide(&path))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[test]
fn tool_documents_install_channel_matches_official_catalog() {
    for (tool, channel, platform, expected) in [
        ("claude", "npm", "windows", true),
        ("claude", "scoop", "windows", true),
        ("claude", "winget", "windows", true),
        ("claude", "choco", "windows", false),
        ("codex", "scoop", "windows", true),
        ("codex", "winget", "windows", true),
        ("opencode", "vite", "macos", true),
        ("opencode", "vite", "windows", true),
        ("opencode", "choco", "windows", true),
        ("opencode", "scoop", "windows", true),
        ("opencode", "homebrew", "macos", true),
        ("openclaw", "bun", "macos", true),
        ("openclaw", "bun", "windows", false),
        ("openclaw", "nix", "linux", true),
        ("openclaw", "nix", "windows", false),
        ("mcode", "npm", "windows", true),
        ("mcode", "bun", "macos", false),
        ("mcode", "pnpm", "windows", false),
        ("dsh", "yarn", "macos", false),
        ("dsh", "bun", "windows", true),
        ("hermes", "nix", "macos", true),
        ("hermes", "npm", "macos", false),
        ("agy", "homebrew", "macos", true),
        ("agy", "homebrew", "linux", false),
        ("agy", "npm", "windows", false),
        ("omp", "scoop", "windows", false),
        ("omp", "nix", "linux", true),
        ("omp", "mise", "macos", true),
        ("omp", "mise", "windows", false),
        ("gemini", "macports", "macos", true),
        ("gemini", "macports", "linux", false),
        ("copilot", "winget", "windows", true),
        ("copilot", "msi", "windows", true),
        ("copilot", "msi", "macos", false),
        ("claude", "msi", "windows", false),
        ("copilot", "homebrew", "macos", true),
        ("copilot", "homebrew", "linux", true),
        ("copilot", "homebrew", "windows", false),
    ] {
        assert_eq!(
            tool_documents_install_channel(tool, channel, platform),
            expected,
            "{tool} {channel} {platform}"
        );
    }
}
