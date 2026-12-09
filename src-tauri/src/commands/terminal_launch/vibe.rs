use super::ProviderLaunch;
use crate::commands::misc::tool_discovery::locate_cli_for_terminal;
use crate::{provider::Provider, vibe_config};
use std::path::Path;

pub(super) fn terminal_launch(provider: &Provider) -> Result<ProviderLaunch, String> {
    let model = vibe_config::launch_model(&provider.id, &provider.settings_config)
        .map_err(|e| e.to_string())?;
    let home = vibe_config::config_dir();
    #[cfg(windows)]
    if let Some(distro) = crate::commands::misc::wsl_distro_from_path(&home) {
        return wsl_launch(&distro, &home, &model);
    }
    let executable = locate_cli_for_terminal("vibe");
    #[cfg(windows)]
    if executable.is_none() {
        return Err(
            "Mistral Vibe CLI was not found. Install mistral-vibe with uv on the Apps page.".into(),
        );
    }
    native_launch(
        executable.as_deref().unwrap_or(Path::new("vibe")),
        &home,
        &model,
    )
}

fn native_launch(executable: &Path, home: &Path, model: &str) -> Result<ProviderLaunch, String> {
    let program = executable.to_string_lossy().into_owned();
    let home = home.to_string_lossy().into_owned();
    if [model, &home, &program]
        .iter()
        .any(|value| value.chars().any(char::is_control))
    {
        return Err("Vibe paths and model aliases cannot contain control characters.".into());
    }
    if cfg!(windows)
        && [model, &program, &home]
            .iter()
            .any(|value| value.contains(['"', '%', '^']))
    {
        return Err(
            "The Vibe terminal cannot pass a Windows path or model alias containing \", % or ^."
                .into(),
        );
    }
    let batch_model = format!(
        "{model}{}",
        "\\".repeat(model.len() - model.trim_end_matches('\\').len())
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
        args: vec![format!("--model={model}")],
        batch_command: format!(
            r#"{prefix}"%CC_SWITCH_VIBE_CLI%" "--model=%CC_SWITCH_VIBE_MODEL%""#
        ),
        env: vec![("VIBE_HOME", Some(home))],
        batch_vars: vec![
            ("CC_SWITCH_VIBE_CLI", program),
            ("CC_SWITCH_VIBE_MODEL", batch_model),
        ],
        proxy_env: Vec::new(),
        cleanup: Vec::new(),
    })
}

#[cfg(windows)]
fn wsl_launch(distro: &str, home: &Path, model: &str) -> Result<ProviderLaunch, String> {
    use crate::commands::misc::{
        is_valid_wsl_distro_name, tool_process::wsl_unc_path_to_linux, windows_cmd_double_quote_arg,
    };
    if !is_valid_wsl_distro_name(distro) {
        return Err("Invalid WSL distribution for Vibe.".into());
    }
    let home =
        wsl_unc_path_to_linux(home).ok_or("Invalid WSL configuration directory for Vibe.")?;
    let mut launch = native_launch(Path::new("wsl.exe"), Path::new(&home), model)?;
    // uv's default bin directory need not be on the PATH of a non-interactive WSL process.
    // Keep the selected model and extra arguments as positional parameters.
    let command =
        windows_cmd_double_quote_arg(r#"export PATH="$HOME/.local/bin:$PATH"; exec vibe "$@""#);
    launch.batch_command = format!(
        r#"wsl.exe -d "{distro}" --exec env "VIBE_HOME=%VIBE_HOME%" sh -c {command} sh "--model=%CC_SWITCH_VIBE_MODEL%""#
    );
    launch
        .batch_vars
        .retain(|(name, _)| *name != "CC_SWITCH_VIBE_CLI");
    Ok(launch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_launch_pins_one_session_to_the_alias_without_exporting_credentials() {
        let launch = native_launch(
            Path::new("/tools with spaces/vibe"),
            Path::new("/vibe home"),
            "card-a",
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
            "card-a",
        )
        .unwrap();
        assert_eq!(
            launch.env,
            [("VIBE_HOME", Some("/home/test/.vibe".to_owned()))]
        );
        assert!(launch
            .batch_command
            .starts_with("wsl.exe -d \"Ubuntu\" --exec env"));
    }
}
