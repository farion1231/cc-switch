//! GitHub Copilot Tauri Commands
//!
//! 提供 Copilot OAuth 认证相关的 Tauri 命令，支持多账号管理。

use crate::proxy::providers::copilot_auth::{CopilotAuthManager, CopilotModelOptions};
use std::sync::Arc;
use tauri::State;
use tokio::sync::RwLock;

/// Copilot 认证状态
pub struct CopilotAuthState(pub Arc<RwLock<CopilotAuthManager>>);

// ==================== 设备码流程 ====================

// ==================== 多账号管理 ====================

// ==================== 状态查询 ====================

// ==================== Token 获取 ====================

// ==================== 模型和使用量 ====================

/// 获取当前默认账号可供用户选择的 Copilot 模型。
#[tauri::command]
pub async fn copilot_get_models(
    state: State<'_, CopilotAuthState>,
) -> Result<CopilotModelOptions, String> {
    let auth_manager = state.0.read().await;
    auth_manager
        .fetch_model_options()
        .await
        .map_err(|e| e.to_string())
}

/// 获取指定账号可供用户选择的 Copilot 模型。
#[tauri::command(rename_all = "camelCase")]
pub async fn copilot_get_models_for_account(
    account_id: String,
    state: State<'_, CopilotAuthState>,
) -> Result<CopilotModelOptions, String> {
    let auth_manager = state.0.read().await;
    auth_manager
        .fetch_model_options_for_account(&account_id)
        .await
        .map_err(|e| e.to_string())
}

// ==================== Copilot CLI 当前登录 ====================

/// 读 `~/.copilot/config.json` 的 `lastLoggedInUser`（Copilot 写的是带注释的 JSON）。
pub(crate) fn copilot_cli_login() -> Option<(String, String)> {
    let path = crate::copilot_config::copilot_dir().join("config.json");
    let config = crate::copilot_config::read_json_document(&path).ok()??;
    let user = config.get("lastLoggedInUser")?;
    let login = user.get("login")?.as_str()?.trim().to_string();
    if login.is_empty() {
        return None;
    }
    let host = user
        .get("host")
        .and_then(|value| value.as_str())
        .unwrap_or("https://github.com");
    let domain = url::Url::parse(host)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| host.trim().trim_end_matches('/').to_string());
    Some((login, domain))
}
