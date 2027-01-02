use crate::error::AppError;
use std::time::Duration;
use tauri::{AppHandle, State};

use super::run_db_task;
use crate::hermes_config;
use crate::store::AppState;

/// Error string returned when `open_hermes_web_ui` cannot reach the Hermes
/// FastAPI server. Kept in sync with the `HERMES_WEB_OFFLINE_ERROR` constant
/// in `src/hooks/useHermes.ts` so the frontend can branch on it.
const HERMES_WEB_OFFLINE_ERROR: &str = "hermes_web_offline";

// ============================================================================
// Hermes Provider Commands
// ============================================================================

/// Import providers from Hermes live config to database.
///
/// Hermes uses additive mode — users may already have providers
/// configured in config.yaml.
#[tauri::command]
pub async fn import_hermes_providers_from_live(
    state: State<'_, AppState>,
) -> Result<usize, String> {
    run_db_task(&state, |state| {
        crate::services::provider::import_hermes_providers_from_live(state)
    })
    .await
}

/// Get provider names in the Hermes live config.
#[tauri::command]
pub fn get_hermes_live_provider_ids() -> Result<Vec<String>, AppError> {
    hermes_config::get_providers().map(|providers| providers.keys().cloned().collect())
}

// ============================================================================
// Model Configuration Commands
// ============================================================================

/// Get Hermes model config (model section of config.yaml). Read-only — writes
/// happen implicitly through `apply_switch_defaults` when switching providers.
#[tauri::command]
pub fn get_hermes_model_config() -> Result<Option<hermes_config::HermesModelConfig>, AppError> {
    hermes_config::get_model_config()
}

// ============================================================================
// Memory Files Commands
// ============================================================================

#[tauri::command]
pub fn get_hermes_memory(kind: hermes_config::MemoryKind) -> Result<String, AppError> {
    hermes_config::read_memory(kind)
}

#[tauri::command]
pub fn set_hermes_memory(kind: hermes_config::MemoryKind, content: String) -> Result<(), AppError> {
    hermes_config::write_memory(kind, &content)
}

#[tauri::command]
pub fn get_hermes_memory_limits() -> Result<hermes_config::HermesMemoryLimits, AppError> {
    hermes_config::read_memory_limits()
}

#[tauri::command]
pub fn set_hermes_memory_enabled(
    kind: hermes_config::MemoryKind,
    enabled: bool,
) -> Result<hermes_config::HermesWriteOutcome, AppError> {
    hermes_config::set_memory_enabled(kind, enabled)
}

// ============================================================================
// Hermes Web UI launcher
// ============================================================================

/// Probe the local Hermes Web UI (FastAPI) and open it in the system browser.
///
/// Port discovery priority:
///   1. `HERMES_WEB_PORT` environment variable
///   2. Default 9119
///
/// Older Hermes injects its session token into the page, so opening the bare
/// address is enough. Newer Hermes signs a tab in only through a one-use link
/// printed by its own command: there the address leads nowhere, so this reports
/// offline and lets the frontend offer to run that command instead.
#[tauri::command]
pub async fn open_hermes_web_ui(app: AppHandle, path: Option<String>) -> Result<(), String> {
    let port = std::env::var("HERMES_WEB_PORT")
        .ok()
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .unwrap_or(9119);

    let base = format!("http://127.0.0.1:{port}");

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(1200))
        .no_proxy()
        .build()
        .map_err(|e| format!("failed to build probe client: {e}"))?;
    if !web_ui_opens_by_address(&client, &base).await {
        return Err(HERMES_WEB_OFFLINE_ERROR.to_string());
    }

    let target = match path.as_deref() {
        Some(p) if p.starts_with('/') => format!("{base}{p}"),
        Some(p) if !p.is_empty() => format!("{base}/{p}"),
        _ => format!("{base}/"),
    };

    crate::host_open::open_url(&app, &target)
        .map_err(|e| format!("failed to open Hermes Web UI: {e}"))
}

/// Whether a browser tab opened at the bare address can actually be used: the
/// page carries its session token, or the server asks for a sign-in.
async fn web_ui_opens_by_address(client: &reqwest::Client, base: &str) -> bool {
    let get = |path: &str| client.get(format!("{base}{path}")).send();

    let Ok(status) = get("/api/status").await else {
        return false; // nothing is listening
    };
    let asks_for_sign_in = status
        .json::<serde_json::Value>()
        .await
        .is_ok_and(|status| status["auth_required"] == true);
    if asks_for_sign_in {
        return true;
    }
    let Ok(page) = get("/").await else {
        return false;
    };
    page.text()
        .await
        .is_ok_and(|html| html.contains("__HERMES_SESSION_TOKEN__="))
}

/// Open the preferred terminal and start the Hermes web page there. Non-blocking:
/// Hermes opens the browser itself once it is ready, which can take a while (the
/// first `hermes webapp` builds the page and starts the gateway).
#[tauri::command]
pub async fn launch_hermes_dashboard() -> Result<(), String> {
    tokio::task::spawn_blocking(|| {
        let command_line =
            crate::commands::terminal_launch::hermes_web_command_line(hermes_web_subcommand())?;
        crate::commands::terminal_launch::launch_terminal_running(&command_line, "hermes_web")
    })
    .await
    .map_err(|e| format!("launch task join error: {e}"))?
}

/// `webapp` replaces the deprecated `dashboard`; older versions only have the
/// latter and exit non-zero on an unknown command. When Hermes cannot be asked,
/// use the one every version still accepts.
fn hermes_web_subcommand() -> &'static str {
    let has_webapp = super::run_detected_tool_command_with_timeout(
        "hermes",
        &["webapp", "--help"],
        Some(Duration::from_secs(15)),
        &[],
        &crate::config::get_home_dir(),
    )
    .is_ok_and(|output| output.status.success());
    if has_webapp {
        "webapp"
    } else {
        "dashboard"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Json, Router};
    use serde_json::json;

    async fn opens(status: serde_json::Value, page: &'static str) -> bool {
        let app = Router::new()
            .route("/api/status", get(move || async move { Json(status) }))
            .route("/", get(move || async move { page }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let opens = web_ui_opens_by_address(&client, &base).await;
        server.abort();
        opens
    }

    #[tokio::test]
    async fn only_a_page_that_works_by_address_is_opened() {
        let with_token = r#"<script>window.__HERMES_SESSION_TOKEN__="t";</script>"#;
        let without_token = "<script>window.__HERMES_AUTH_REQUIRED__=false;</script>";
        // 旧版：页面自带令牌
        assert!(opens(json!({ "version": "0.21.7" }), with_token).await);
        // 新版：要用命令给的一次性链接，直接打开地址进不去
        assert!(!opens(json!({ "auth_required": false }), without_token).await);
        // 开了登录：打开后是登录页
        assert!(opens(json!({ "auth_required": true }), "login").await);

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert!(!web_ui_opens_by_address(&client, "http://127.0.0.1:1").await);
    }
}
