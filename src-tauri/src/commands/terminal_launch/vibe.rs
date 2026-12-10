use super::ProviderLaunch;
use crate::commands::misc::tool_discovery::locate_cli_for_terminal;
use crate::{provider::Provider, vibe_config};
use std::path::{Path, PathBuf};

type LaunchPlan = (ProviderLaunch, Option<PathBuf>);

pub(super) fn terminal_launch(
    provider: &Provider,
    cwd: Option<String>,
) -> Result<LaunchPlan, String> {
    let model = vibe_config::launch_model(&provider.id, &provider.settings_config)
        .map_err(|e| e.to_string())?;
    launch(Action::Model(&model), cwd)
}

pub(super) enum Action<'a> {
    Model(&'a str),
    Setup,
    Resume(uuid::Uuid),
}
impl Action<'_> {
    fn argument(&self) -> String {
        match self {
            Self::Model(model) => format!("--model={model}"),
            Self::Setup => "--setup".into(),
            Self::Resume(id) => format!("--resume={id}"),
        }
    }
}

pub(super) fn launch(action: Action<'_>, cwd: Option<String>) -> Result<LaunchPlan, String> {
    if cwd
        .as_deref()
        .is_some_and(|p| p.chars().any(char::is_control) || (cfg!(windows) && p.contains('"')))
    {
        return Err("Invalid character in Vibe working directory.".into());
    }
    let cwd = cwd.filter(|value| !value.trim().is_empty());
    let argument = action.argument();
    let home = vibe_config::config_dir();
    #[cfg(windows)]
    if let Some(distro) = crate::commands::misc::wsl_distro_from_path(&home) {
        return Ok((wsl_launch(&distro, &home, &argument, cwd.as_deref())?, None));
    }
    if cwd.as_deref().is_some_and(|p| !Path::new(p).is_absolute()) {
        return Err("Vibe working directory must be an absolute path.".into());
    }
    let cwd = super::resolve_launch_cwd(cwd)?;
    let executable = locate_cli_for_terminal("vibe");
    #[cfg(windows)]
    if executable.is_none() {
        return Err(
            "Mistral Vibe CLI was not found. Install mistral-vibe with uv on the Apps page.".into(),
        );
    }
    let launch = native_launch(
        executable.as_deref().unwrap_or(Path::new("vibe")),
        &home,
        &argument,
    )?;
    #[cfg(windows)]
    let plan = native_windows_cwd(launch, cwd);
    #[cfg(not(windows))]
    let plan = (launch, cwd);
    Ok(plan)
}

#[cfg(windows)]
fn native_windows_cwd(mut launch: ProviderLaunch, cwd: Option<PathBuf>) -> LaunchPlan {
    if let Some(cwd) = cwd {
        let path = cwd.to_string_lossy().into_owned();
        let cd = if super::is_windows_unc_path(&path) {
            "pushd"
        } else {
            "cd /d"
        };
        // Execute inside the launcher's setlocal DisableDelayedExpansion. The
        // checked path stays in a quoted variable, including Unicode, & and !.
        launch.batch_vars.push(("CC_SWITCH_VIBE_CWD", path));
        launch.batch_command = format!(
            "{cd} \"%CC_SWITCH_VIBE_CWD%\" || exit /b 1\r\n{}",
            launch.batch_command
        );
    }
    (launch, None)
}

fn native_launch(executable: &Path, home: &Path, argument: &str) -> Result<ProviderLaunch, String> {
    let program = executable.to_string_lossy().into_owned();
    let home = home.to_string_lossy().into_owned();
    if [argument, &home, &program]
        .iter()
        .any(|value| value.chars().any(char::is_control))
    {
        return Err("Vibe paths and model aliases cannot contain control characters.".into());
    }
    if cfg!(windows)
        && [argument, &program, &home]
            .iter()
            .any(|value| value.contains(['"', '%', '^']))
    {
        return Err(
            "The Vibe terminal cannot pass a Windows path or model alias containing \", % or ^."
                .into(),
        );
    }
    let batch_argument = format!(
        "{argument}{}",
        "\\".repeat(argument.len() - argument.trim_end_matches('\\').len())
    );
    let batch_wrapper = executable
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
    let prefix = if batch_wrapper { "call " } else { "" };
    Ok(ProviderLaunch {
        title: "Starting Mistral Vibe",
        detail: None,
        program: program.clone(),
        args: vec![argument.to_owned()],
        batch_command: format!(r#"{prefix}"%CC_SWITCH_VIBE_CLI%" "%CC_SWITCH_VIBE_ARG%""#),
        env: vec![("VIBE_HOME", Some(home))],
        batch_vars: vec![
            ("CC_SWITCH_VIBE_CLI", program),
            ("CC_SWITCH_VIBE_ARG", batch_argument),
        ],
        proxy_env: Vec::new(),
        cleanup: Vec::new(),
    })
}

#[cfg(windows)]
pub(super) fn forward_wsl_proxy(launch: &mut ProviderLaunch) {
    // Windows variable names are case insensitive. Forward one spelling and
    // set the lowercase equivalents inside Linux. No proxy URL goes in argv.
    let forwarded = [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "CC_SWITCH_VIBE_USE_PROXY",
    ];
    let mut names = std::env::var("WSLENV")
        .unwrap_or_default()
        .split(':')
        .filter(|n| {
            !n.is_empty()
                && !n.contains('"')
                && !n.chars().any(char::is_control)
                && !forwarded.iter().any(|key| {
                    n.split('/')
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case(key))
                })
        })
        .map(str::to_owned)
        .collect::<Vec<_>>();
    names.extend(forwarded.map(|key| format!("{key}/u")));
    launch.env.push(("WSLENV", Some(names.join(":"))));
    launch
        .env
        .push(("CC_SWITCH_VIBE_USE_PROXY", Some("1".into())));
}

#[cfg(windows)]
fn wsl_launch(
    distro: &str,
    home: &Path,
    argument: &str,
    cwd: Option<&str>,
) -> Result<ProviderLaunch, String> {
    use crate::commands::misc::{
        is_valid_wsl_distro_name, tool_process::wsl_unc_path_to_linux, windows_cmd_double_quote_arg,
    };
    if !is_valid_wsl_distro_name(distro) {
        return Err("Invalid WSL distribution for Vibe.".into());
    }
    let linux_home =
        wsl_unc_path_to_linux(home).ok_or("Invalid WSL configuration directory for Vibe.")?;
    // Verify guest directories through the selected distribution's share. The Windows
    // terminal must never try to cd into the Linux path before starting wsl.exe.
    let guest_cwd = cwd
        .map(|path| -> Result<String, String> {
            if path.chars().any(char::is_control) || path.contains('"') {
                return Err("Invalid character in Vibe WSL working directory.".into());
            }
            let native = Path::new(path);
            let linux = if let Some(other) = crate::commands::misc::wsl_distro_from_path(native) {
                if !other.eq_ignore_ascii_case(distro) {
                    return Err("The working directory belongs to another WSL distribution.".into());
                }
                wsl_unc_path_to_linux(native).ok_or("Invalid Vibe WSL working directory.")?
            } else if path.starts_with('/') {
                path.to_owned()
            } else if native.is_absolute() && matches!(native.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))) {
                // wsl --cd also accepts an absolute Windows path selected in the folder dialog.
                return super::resolve_launch_cwd(Some(path.to_owned()))?
                    .and_then(|p| p.to_str().map(str::to_owned))
                    .ok_or_else(|| "Invalid Vibe working directory.".to_owned());
            } else {
                return Err("Vibe WSL working directory must be absolute.".into());
            };
            if !wsl_guest_path(home, &linux)?.is_dir() {
                return Err(
                    "Vibe working directory does not exist in the selected WSL distribution."
                        .into(),
                );
            }
            Ok(linux)
        })
        .transpose()?;
    let mut launch = native_launch(Path::new("wsl.exe"), Path::new(&linux_home), argument)?;
    // uv's default bin directory need not be on the PATH of a non-interactive WSL process.
    // Keep the selected model and extra arguments as positional parameters.
    let command = windows_cmd_double_quote_arg(
        r#"if [ "$CC_SWITCH_VIBE_USE_PROXY" = 1 ]; then export http_proxy="$HTTP_PROXY" https_proxy="$HTTPS_PROXY" no_proxy="$NO_PROXY"; fi; export PATH="$HOME/.local/bin:$PATH"; exec vibe "$@""#,
    );
    let cd = if let Some(cwd) = guest_cwd {
        let trailing = cwd.len() - cwd.trim_end_matches('\\').len();
        launch
            .batch_vars
            .push(("CC_SWITCH_VIBE_CWD", cwd + &"\\".repeat(trailing)));
        r#" --cd "%CC_SWITCH_VIBE_CWD%""#
    } else {
        ""
    };
    // wsl.exe can treat quotes around a simple distribution name as part of
    // the name when called from cmd. The validated identifier needs no quoting.
    launch.batch_command = format!(
        r#"wsl.exe -d {distro}{cd} --exec env "VIBE_HOME=%VIBE_HOME%" sh -c {command} sh "%CC_SWITCH_VIBE_ARG%""#
    );
    launch
        .batch_vars
        .retain(|(name, _)| *name != "CC_SWITCH_VIBE_CLI");
    Ok(launch)
}

#[cfg(windows)]
fn wsl_guest_path(home: &Path, linux: &str) -> Result<PathBuf, String> {
    // A WSL UNC path starts with its server/share prefix and root separator.
    let mut path: PathBuf = home.components().take(2).collect();
    for part in linux.split('/').filter(|p| !p.is_empty()) {
        if part == "." || part == ".." || part.contains(['\\', ':']) {
            return Err("Invalid component in Vibe WSL working directory.".into());
        }
        path.push(part);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_launch_pins_one_session_to_the_alias_without_exporting_credentials() {
        let launch = native_launch(
            Path::new("/tools with spaces/vibe"),
            Path::new("/vibe home"),
            "--model=card-a",
        )
        .unwrap();
        assert_eq!(launch.env, [("VIBE_HOME", Some("/vibe home".to_owned()))]);
        assert_eq!(launch.args, ["--model=card-a"]);
        assert!(super::super::unix_launch_command(&launch)
            .contains("'/tools with spaces/vibe' --model=card-a"));
    }

    #[cfg(windows)]
    #[test]
    fn wsl_directory_launches_the_linux_cli_with_its_linux_home() {
        let launch = wsl_launch(
            "Ubuntu",
            Path::new(r"\\wsl.localhost\Ubuntu\home\test\.vibe"),
            "--model=card-a",
            None,
        )
        .unwrap();
        assert_eq!(
            launch.env,
            [("VIBE_HOME", Some("/home/test/.vibe".to_owned()))]
        );
        assert!(launch
            .batch_command
            .starts_with("wsl.exe -d Ubuntu --exec env"));
    }
    #[test]
    fn vibe_resume_rejects_control_characters_and_relative_working_directories() {
        let id = uuid::Uuid::nil();
        for invalid in ["project\nname", "project\rname", "relative/project"] {
            assert!(launch(Action::Resume(id), Some(invalid.to_owned())).is_err());
        }
        #[cfg(windows)]
        assert!(launch(Action::Resume(id), Some("project\"name".into())).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn vibe_guest_working_directory_preserves_the_configured_wsl_share() {
        for root in [
            r"\\wsl$\Ubuntu",
            r"\\wsl.localhost\Ubuntu",
            r"\\?\UNC\wsl$\Ubuntu",
            r"\\?\UNC\wsl.localhost\Ubuntu",
        ] {
            let home = Path::new(root).join(r"home\dev\.vibe");
            assert_eq!(
                wsl_guest_path(&home, "/work/my project").unwrap(),
                Path::new(root).join(r"work\my project")
            );
            assert_eq!(
                wsl_guest_path(&home, "/").unwrap(),
                PathBuf::from(format!("{root}\\"))
            );
            assert!(wsl_guest_path(&home, "/work/../other").is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn vibe_wsl_rejects_foreign_directories_and_forwards_proxy_names_only() {
        let home = Path::new(r"\\wsl.localhost\Ubuntu\home\test\.vibe");
        assert!(wsl_launch("Ubuntu", home, "--setup", Some(r"\\wsl$\Debian\home\test")).is_err());
        assert!(wsl_launch("Ubuntu", home, "--setup", Some("relative")).is_err());
        let mut launch = wsl_launch("Ubuntu", home, "--setup", None).unwrap();
        super::super::add_global_proxy_env(
            &mut launch,
            &crate::app_config::AppType::Vibe,
            std::iter::empty(),
            Some("http://127.0.0.1:8811"),
        );
        assert!(launch
            .env
            .iter()
            .any(|(k, v)| *k == "WSLENV" && v.as_ref().unwrap().contains("HTTPS_PROXY/u")));
        assert!(!launch.batch_command.contains("8811"));
    }
    #[cfg(windows)]
    #[test]
    fn vibe_native_windows_project_is_quoted_after_environment_setup() {
        let project = PathBuf::from(r"C:\Work & 研究!\demo");
        let launch =
            native_launch(Path::new("vibe.exe"), Path::new("vibe-home"), "--setup").unwrap();
        let (launch, host) = native_windows_cwd(launch, Some(project.clone()));
        assert!(host.is_none());
        assert!(launch
            .batch_command
            .starts_with("cd /d \"%CC_SWITCH_VIBE_CWD%\" || exit /b 1\r\n"));
        assert!(launch
            .batch_vars
            .iter()
            .any(|(k, v)| *k == "CC_SWITCH_VIBE_CWD" && Path::new(v) == project));
    }
}
