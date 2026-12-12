//! Codex OAuth Tauri Commands
//!
//! 提供 OpenAI ChatGPT Plus/Pro OAuth 认证相关的 Tauri 命令。
//!
//! 大部分认证命令通过通用 `auth_*` 命令（参见 `commands::auth`）暴露给前端，
//! 此处定义 State wrapper 以及 Codex OAuth 专属的订阅额度和模型列表查询命令。

use crate::proxy::providers::codex_oauth_auth::{CodexOAuthError, CodexOAuthManager, ResetCheck};
use crate::services::model_fetch::FetchedModel;
use crate::services::subscription::{query_codex_quota, CredentialStatus, SubscriptionQuota};
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

/// Codex OAuth 认证状态
///
/// `CodexOAuthManager` 内部已使用细粒度锁且所有方法均为 `&self`，因此这里
/// 直接持有 `Arc`，不再包一层 `RwLock`——避免任一命令持有粗粒度锁跨网络刷新
/// 时阻塞其他命令（切换 / 认证中心操作 / token 读取）。
pub struct CodexOAuthState(pub Arc<CodexOAuthManager>);

#[tauri::command]
pub async fn get_codex_auto_reset(
    state: State<'_, CodexOAuthState>,
) -> Result<Vec<String>, String> {
    Ok(state.0.auto_reset_accounts().await)
}

#[tauri::command]
pub async fn set_codex_auto_reset(
    state: State<'_, CodexOAuthState>,
    account_id: String,
    enabled: bool,
) -> Result<(), String> {
    state
        .0
        .set_auto_reset(&account_id, enabled)
        .await
        .map_err(|e| e.to_string())
}

/// One worker per application, including while the main window is hidden.
pub(crate) fn start_codex_reset_worker(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let manager = app.state::<CodexOAuthState>().0.clone();
        let mut next_check = std::collections::HashMap::new();
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(60));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            let enabled = manager.auto_reset_accounts().await;
            next_check.retain(|id, _| enabled.contains(id));
            for id in enabled {
                if crate::settings::get_settings().official_quota_manual_only {
                    next_check.clear();
                    break;
                }
                if next_check
                    .get(&id)
                    .is_some_and(|at| *at > chrono::Utc::now())
                {
                    continue;
                }
                match manager.redeem_expiring_credit(&id).await {
                    Ok(ResetCheck::Skipped) => continue,
                    Ok(ResetCheck::RecheckAt(at)) => {
                        next_check.insert(id, at);
                        continue;
                    }
                    Err(reason) => {
                        log::warn!("[Codex] Auto reset skipped: {reason}");
                        continue;
                    }
                    Ok(ResetCheck::Redeemed) => {
                        log::info!("[Codex] Redeemed an expiring reset credit")
                    }
                }
                if crate::settings::get_settings().official_quota_manual_only {
                    continue;
                }
                // Use the regular refresh path so quota protection and the tray
                // also observe the new window for this exact account.
                if let Ok(quota) =
                    get_codex_oauth_quota(app.clone(), app.state(), Some(id.clone()), app.state())
                        .await
                {
                    let _ = app.emit("codex-auto-reset-quota", (id, quota));
                }
            }
        }
    });
}

/// 查询 Codex OAuth (ChatGPT Plus/Pro) 订阅额度
///
/// - `account_id` 未指定时回退到 `CodexOAuthManager` 的默认账号
/// - 没有任何账号时返回 `not_found`，前端 `SubscriptionQuotaView` 会静默不渲染
/// - 复用 `services::subscription::query_codex_quota`，因此 wham/usage 端点协议
///   与 Codex CLI 路径完全一致
#[tauri::command(rename_all = "camelCase")]
pub async fn get_codex_oauth_quota(
    app: tauri::AppHandle,
    app_state: State<'_, crate::store::AppState>,
    account_id: Option<String>,
    state: State<'_, CodexOAuthState>,
) -> Result<SubscriptionQuota, String> {
    let manager = &state.0;

    // 解析最终使用的账号 ID：显式 > 默认账号 > 无账号 (not_found)
    let resolved = match account_id {
        Some(id) => Some(id.trim().to_string()),
        None => manager.default_account_id().await,
    };
    let Some(id) = resolved else {
        return Ok(SubscriptionQuota::not_found("codex_oauth"));
    };

    let result = query_codex_oauth_quota_for(manager, &id).await;
    // Cache by the resolved account, even if the default/binding changes while
    // the request is in flight. Transport errors retain the last good snapshot;
    // authentication/HTTP failures replace it so the tray hides invalid quotas.
    if let Ok(quota) = &result {
        app_state.usage_cache.put_codex_oauth(id, quota.clone());
        crate::tray::schedule_tray_refresh(&app);
    }
    result
}

async fn query_codex_oauth_quota_for(
    manager: &CodexOAuthManager,
    id: &str,
) -> Result<SubscriptionQuota, String> {
    // 获取（必要时自动刷新）access_token
    let token = match manager.get_valid_token_for_account(id).await {
        Ok(t) => t,
        // 网络 / 刷新端点暂时失败不代表登录失效：以 Err 传播，前端 retry 并保留
        // 上次成功值，托盘缓存也不被覆盖；只有确定的凭据问题才标成过期。
        Err(e) if is_transient_token_error(&e) => {
            return Err(format!("Codex OAuth token unavailable: {e}"));
        }
        Err(e) => {
            return Ok(SubscriptionQuota::error(
                "codex_oauth",
                CredentialStatus::Expired,
                format!("Codex OAuth token unavailable: {e}"),
            ));
        }
    };
    let chatgpt_account_id = manager
        .chatgpt_account_id_for_account(id)
        .await
        .map_err(|e| e.to_string())?;

    // 瞬时传输失败以 Err 传播（前端 reject → retry + 保留上次成功值）。
    query_codex_quota(
        &token,
        Some(&chatgpt_account_id),
        "codex_oauth",
        "Codex OAuth access token expired or rejected. Please re-login via cc-switch.",
    )
    .await
}

fn is_transient_token_error(error: &CodexOAuthError) -> bool {
    matches!(
        error,
        CodexOAuthError::NetworkError(_)
            | CodexOAuthError::TokenFetchFailed(_)
            | CodexOAuthError::IoError(_)
    )
}

/// 获取 Codex OAuth (ChatGPT Plus/Pro) 可用模型列表
///
/// ChatGPT Codex 反代使用 `chatgpt.com/backend-api/codex/*`，不是 OpenAI 兼容
/// `/v1/models`。这里复用托管 OAuth 账号的 access_token，直接读取 Codex 后端
/// 暴露的模型列表端点。
#[tauri::command(rename_all = "camelCase")]
pub async fn get_codex_oauth_models(
    account_id: Option<String>,
    state: State<'_, CodexOAuthState>,
) -> Result<Vec<FetchedModel>, String> {
    let manager = &state.0;
    let resolved = match account_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(id) => Some(id.to_string()),
        None => manager.default_account_id().await,
    };
    let Some(id) = resolved else {
        return Err("No ChatGPT account available".to_string());
    };

    let token = manager
        .get_valid_token_for_account(&id)
        .await
        .map_err(|e| format!("Codex OAuth token unavailable: {e}"))?;
    let chatgpt_account_id = manager
        .chatgpt_account_id_for_account(&id)
        .await
        .map_err(|e| e.to_string())?;

    crate::services::codex_oauth_models::fetch_models_with_token(&token, &chatgpt_account_id).await
}
