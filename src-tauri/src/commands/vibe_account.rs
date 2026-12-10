use serde::Serialize;
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VibeAccountStatus {
    credential_source: Option<String>,
    supports_browser_sign_in: bool,
}

fn command(home: &Path) -> Result<Command, String> {
    #[cfg(windows)]
    if let Some(distro) = super::misc::wsl_distro_from_path(home) {
        if !super::misc::is_valid_wsl_distro_name(&distro) {
            return Err("Invalid WSL distribution".into());
        }
        let dir = super::misc::tool_process::wsl_unc_path_to_linux(home)
            .ok_or("Invalid Vibe WSL home")?;
        let mut cmd = Command::new("wsl.exe");
        cmd.args([
            "-d",
            &distro,
            "--cd",
            "~",
            "--exec",
            "env",
            &format!("VIBE_HOME={dir}"),
            "sh",
            "-c",
            r#"export PATH="$HOME/.local/bin:$PATH"; exec vibe-app-server"#,
        ]);
        return Ok(cmd);
    }
    let sibling = super::misc::tool_discovery::locate_cli_for_terminal("vibe")
        .and_then(|p| {
            p.parent().map(|d| {
                d.join(if cfg!(windows) {
                    "vibe-app-server.exe"
                } else {
                    "vibe-app-server"
                })
            })
        })
        .filter(|p| p.is_file());
    #[cfg(windows)]
    let sibling = sibling.or_else(|| {
        dirs::data_local_dir()
            .map(|p| {
                p.join("Programs/le-chat-desktop/resources/bin/vibe-app-server/vibe-app-server.exe")
            })
            .filter(|p| p.is_file())
    });
    let program = sibling.ok_or(
        "Vibe app-server was not found. Install mistral-vibe with uv or use Vibe Desktop.",
    )?;
    let mut cmd = Command::new(program);
    cmd.env("VIBE_HOME", home);
    if let Some(dir) = dirs::home_dir() {
        cmd.current_dir(dir);
    }
    Ok(cmd)
}
#[tauri::command]
pub async fn get_vibe_account_status() -> Result<VibeAccountStatus, String> {
    let mut cmd = command(&crate::vibe_config::config_dir())?;
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let result = tokio::time::timeout(Duration::from_secs(25), read_status(&mut child))
        .await
        .unwrap_or_else(|_| Err("Vibe account status timed out".into()));
    let _ = child.kill().await;
    result
}

async fn read_status(child: &mut tokio::process::Child) -> Result<VibeAccountStatus, String> {
    let mut input = child.stdin.take().ok_or("Vibe stdin unavailable")?;
    let output = child.stdout.take().ok_or("Vibe stdout unavailable")?;
    let mut lines = BufReader::new(output.take(1024 * 1024)).lines();
    let init = json!({
        "clientInfo": {"name": "cc-switch", "title": "CC Switch", "version": env!("CARGO_PKG_VERSION"), "entrypoint": "desktop"},
        "capabilities": {}
    });
    let request = |id, method: &str, params| {
        format!(
            "{}\n",
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        )
    };
    input
        .write_all(request(1, "initialize", init).as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    reply(&mut lines, 1).await?;
    input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{}}\n")
        .await
        .map_err(|e| e.to_string())?;
    input
        .write_all(request(2, "setup/status", json!({"provider":"mistral"})).as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let result = reply(&mut lines, 2).await?;
    let browser = result["supportsBrowserSignIn"]
        .as_bool()
        .ok_or("Unsupported Vibe account protocol")?;
    let source = result["activeCredentialSource"]
        .as_str()
        .filter(|s| {
            matches!(
                *s,
                "process_env" | "vibe_home_env_file" | "os_keyring" | "cli_oidc"
            )
        })
        .map(str::to_owned);
    Ok(VibeAccountStatus {
        credential_source: source,
        supports_browser_sign_in: browser,
    })
}

async fn reply<R: tokio::io::AsyncBufRead + Unpin>(
    lines: &mut tokio::io::Lines<R>,
    id: i64,
) -> Result<Value, String> {
    loop {
        let line = lines
            .next_line()
            .await
            .map_err(|e| e.to_string())?
            .ok_or("Vibe closed the status connection")?;
        let message: Value =
            serde_json::from_str(&line).map_err(|_| "Invalid Vibe status response")?;
        if message["id"].as_i64() == Some(id) {
            return message
                .get("result")
                .cloned()
                .ok_or_else(|| "Vibe could not read official account status".into());
        }
    }
}
