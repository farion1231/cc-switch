use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct TerminalAvailability {
    id: String,
    installed: bool,
}

fn terminal_catalog(platform: &str) -> &'static [(&'static str, &'static str)] {
    match platform {
        "macos" => &[
            ("terminal", "Terminal"),
            ("iterm2", "iTerm"),
            ("alacritty", "Alacritty"),
            ("kitty", "kitty"),
            ("ghostty", "Ghostty"),
            ("otty", "Otty"),
            ("wezterm", "WezTerm"),
            ("kaku", "Kaku"),
            ("warp", "Warp"),
        ],
        "windows" => &[
            ("cmd", "cmd.exe"),
            ("powershell", "powershell.exe"),
            ("wt", "wt.exe"),
        ],
        "linux" => &[
            ("gnome-terminal", "gnome-terminal"),
            ("konsole", "konsole"),
            ("xfce4-terminal", "xfce4-terminal"),
            ("alacritty", "alacritty"),
            ("kitty", "kitty"),
            ("ghostty", "ghostty"),
            ("ptyxis", "ptyxis"),
            ("kgx", "kgx"),
            ("terminator", "terminator"),
            ("wezterm", "wezterm"),
            ("foot", "foot"),
        ],
        _ => &[],
    }
}

// Detection never runs a terminal or a user's shell startup files. Relative PATH
// entries are ignored so an unrelated project cannot supply a matching program.
fn executable_exists(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.is_file()
            && path
                .metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        // Store execution aliases are reparse points. Following them with
        // is_file() can fail even though CreateProcess can launch the alias.
        path.symlink_metadata()
            .is_ok_and(|m| !m.is_dir() && !m.file_type().is_symlink_dir())
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn detect_on_path(platform: &str, paths: &[std::path::PathBuf]) -> Vec<TerminalAvailability> {
    terminal_catalog(platform)
        .iter()
        .map(|(id, name)| TerminalAvailability {
            id: (*id).to_owned(),
            installed: paths.iter().filter(|p| p.is_absolute()).any(|p| {
                executable_exists(&p.join(name))
                    || (platform == "windows"
                        && *id == "powershell"
                        && executable_exists(&p.join("pwsh.exe")))
            }),
        })
        .collect()
}

#[cfg(any(not(target_os = "macos"), test))]
fn terminal_search_paths(
    path: Option<std::ffi::OsString>,
) -> Result<Vec<std::path::PathBuf>, String> {
    let paths: Vec<_> = path
        .map(|value| {
            std::env::split_paths(&value)
                .filter(|p| p.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return Err("Terminal search path is unavailable".into());
    }
    Ok(paths)
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_detection(
    output: &[u8],
    system_terminal_exists: bool,
) -> Result<Vec<TerminalAvailability>, String> {
    let found: Vec<TerminalAvailability> = serde_json::from_slice(output)
        .map_err(|_| "Invalid terminal detection response".to_owned())?;
    if system_terminal_exists && !found.iter().any(|v| v.id == "terminal" && v.installed) {
        // Launch Services may be unavailable in a headless or newly registered
        // session. An installed system Terminal must not be labelled missing.
        return Err("Terminal application lookup is unavailable".into());
    }
    Ok(found)
}

/// Read local installation state without launching any third-party application.
#[tauri::command]
pub async fn detect_available_terminals() -> Result<Vec<TerminalAvailability>, String> {
    #[cfg(target_os = "macos")]
    {
        // Launch Services also finds apps outside /Applications and apps with no
        // CLI in the GUI process's PATH. This asks AppKit directly through JXA,
        // without sending Apple Events to or starting the terminal applications.
        let catalog =
            serde_json::to_string(terminal_catalog("macos")).map_err(|e| e.to_string())?;
        let script = format!(
            r#"ObjC.import('AppKit');
var workspace = $.NSWorkspace.sharedWorkspace;
JSON.stringify({catalog}.map(function(entry) {{
  return {{ id: entry[0], installed: !!ObjC.unwrap(workspace.fullPathForApplication(entry[1])) }};
}}));"#
        );
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            tokio::process::Command::new("/usr/bin/osascript")
                .args(["-l", "JavaScript", "-e", &script])
                .current_dir(std::env::temp_dir())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| "Terminal detection timed out".to_owned())?
        .map_err(|e| format!("Terminal detection failed: {e}"))?;
        if !output.status.success() {
            return Err("Terminal detection failed".into());
        }
        let mut found = parse_macos_detection(
            &output.stdout,
            Path::new("/System/Applications/Utilities/Terminal.app").is_dir(),
        )?;
        // Otty is launched through its CLI, unlike the other macOS app bundles.
        if let Some(otty) = found.iter_mut().find(|v| v.id == "otty") {
            otty.installed = super::terminal_launch::macos_otty_cli_candidates()
                .iter()
                .filter(|p| p.is_absolute())
                .any(|p| executable_exists(p));
        }
        Ok(found)
    }
    #[cfg(not(target_os = "macos"))]
    {
        #[cfg(target_os = "windows")]
        let path = Some(std::ffi::OsString::from(
            super::misc::effective_path_string(),
        ));
        #[cfg(not(target_os = "windows"))]
        let path = std::env::var_os("PATH");
        let paths = terminal_search_paths(path)?;
        #[cfg(target_os = "windows")]
        let paths = {
            let mut paths = paths;
            if let Some(windows) = std::env::var_os("SystemRoot") {
                let system = std::path::PathBuf::from(windows).join("System32");
                paths.push(system.join("WindowsPowerShell/v1.0"));
                paths.push(system);
            }
            paths
        };
        Ok(detect_on_path(std::env::consts::OS, &paths))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_each_supported_program_and_rejects_missing_or_non_executable_paths() {
        for platform in ["windows", "linux"] {
            for (id, program) in terminal_catalog(platform) {
                let temp = tempfile::tempdir().unwrap();
                let file = temp.path().join(program);
                assert!(detect_on_path(platform, &[temp.path().into()])
                    .iter()
                    .all(|v| !v.installed));
                std::fs::write(&file, "never execute this file").unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    assert!(detect_on_path(platform, &[temp.path().into()])
                        .iter()
                        .all(|v| !v.installed));
                    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700))
                        .unwrap();
                }
                let results = detect_on_path(platform, &[temp.path().into()]);
                assert_eq!(
                    results
                        .iter()
                        .filter(|v| v.installed)
                        .map(|v| v.id.as_str())
                        .collect::<Vec<_>>(),
                    [*id]
                );
                std::fs::remove_file(&file).unwrap();
                std::fs::create_dir(&file).unwrap();
                assert!(detect_on_path(platform, &[temp.path().into()])
                    .iter()
                    .all(|v| !v.installed));
            }
        }
    }

    #[test]
    fn absent_or_relative_only_search_paths_are_unverified() {
        assert!(terminal_search_paths(None).is_err());
        assert!(terminal_search_paths(Some("".into())).is_err());
        assert!(terminal_search_paths(Some(".".into())).is_err());
        let directory = tempfile::tempdir().unwrap();
        let path = std::env::join_paths([Path::new("."), directory.path()]).unwrap();
        assert_eq!(
            terminal_search_paths(Some(path)).unwrap(),
            [directory.path()]
        );
    }

    #[test]
    fn macos_lookup_failure_is_unverified_instead_of_missing() {
        let unavailable = br#"[{"id":"terminal","installed":false}]"#;
        assert!(parse_macos_detection(unavailable, true).is_err());
        let valid = br#"[{"id":"terminal","installed":true},{"id":"kaku","installed":false}]"#;
        assert_eq!(parse_macos_detection(valid, true).unwrap().len(), 2);
        assert!(parse_macos_detection(b"not JSON", true).is_err());
    }

    #[test]
    fn detects_powershell_core_without_windows_powershell() {
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("pwsh.exe");
        std::fs::write(&program, "never execute this file").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let results = detect_on_path("windows", &[temp.path().into()]);
        assert!(results.iter().any(|v| v.id == "powershell" && v.installed));
    }

    #[test]
    fn ignores_current_directory_and_unknown_platforms() {
        assert!(detect_on_path("linux", &[std::path::PathBuf::from(".")])
            .iter()
            .all(|v| !v.installed));
        assert!(terminal_catalog("other").is_empty());
    }
}
