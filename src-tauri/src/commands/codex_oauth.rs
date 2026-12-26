//! Codex OAuth Tauri Commands
//!
//! 提供 OpenAI ChatGPT Plus/Pro OAuth 认证相关的 Tauri 命令。
//!
//! 大部分认证命令通过通用 `auth_*` 命令（参见 `commands::auth`）暴露给前端，
//! 此处定义 State wrapper 以及 Codex OAuth 专属的订阅额度和模型列表查询命令。

use crate::proxy::providers::codex_oauth_auth::{CodexOAuthError, CodexOAuthManager};
use crate::services::codex_oauth_warmup::{
    next_batch_jitter_delay, warmup_account, CodexWarmupAccountResult, CodexWarmupBatchResult,
    CodexWarmupStatus,
};
use crate::services::model_fetch::FetchedModel;
use crate::services::subscription::{query_codex_quota, CredentialStatus, SubscriptionQuota};
use std::sync::Arc;
use tauri::State;

/// Codex OAuth 认证状态
///
/// `CodexOAuthManager` 内部已使用细粒度锁且所有方法均为 `&self`，因此这里
/// 直接持有 `Arc`，不再包一层 `RwLock`——避免任一命令持有粗粒度锁跨网络刷新
/// 时阻塞其他命令（切换 / 认证中心操作 / token 读取）。
pub struct CodexOAuthState(pub Arc<CodexOAuthManager>);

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

/// 预热单个托管 Codex OAuth 账号（触发 5 小时 / 7 天重置窗口计时）
#[tauri::command(rename_all = "camelCase")]
pub async fn warmup_codex_oauth_account(
    app: tauri::AppHandle,
    app_state: State<'_, crate::store::AppState>,
    account_id: Option<String>,
    force: Option<bool>,
    state: State<'_, CodexOAuthState>,
) -> Result<CodexWarmupAccountResult, String> {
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

    let account = manager
        .list_accounts()
        .await
        .into_iter()
        .find(|item| item.id == id);

    let email_hint = account.as_ref().map(|item| item.login.clone());
    if account.as_ref().is_some_and(|item| item.reauth_required) {
        return Ok(CodexWarmupAccountResult {
            account_id: id,
            email: email_hint.unwrap_or_default(),
            status: CodexWarmupStatus::Failed,
            model: None,
            error: Some(
                "Account requires re-authentication in Auth Center before warmup.".to_string(),
            ),
            quota: None,
        });
    }

    let result = warmup_account(manager, &id, email_hint, force.unwrap_or(false)).await;
    if let Some(ref quota) = result.quota {
        app_state.usage_cache.put_codex_oauth(id, quota.clone());
        crate::tray::schedule_tray_refresh(&app);
    }
    Ok(result)
}

/// 一键预热全部托管 Codex OAuth 官方账号（自动跳过第三方中转与已开始计时的账号）
#[tauri::command(rename_all = "camelCase")]
pub async fn warmup_all_codex_oauth_accounts(
    app: tauri::AppHandle,
    app_state: State<'_, crate::store::AppState>,
    force: Option<bool>,
    state: State<'_, CodexOAuthState>,
) -> Result<CodexWarmupBatchResult, String> {
    let manager = &state.0;
    let accounts = manager.list_accounts().await;
    let force_warmup = force.unwrap_or(false);

    let mut results = Vec::with_capacity(accounts.len());
    let mut warmed = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut sent_upstream = false;
    let mut cache_updated = false;

    for account in accounts {
        if account.reauth_required {
            failed += 1;
            results.push(CodexWarmupAccountResult {
                account_id: account.id,
                email: account.login,
                status: CodexWarmupStatus::Failed,
                model: None,
                error: Some(
                    "Account requires re-authentication in Auth Center before warmup.".to_string(),
                ),
                quota: None,
            });
            continue;
        }

        if sent_upstream {
            tokio::time::sleep(next_batch_jitter_delay()).await;
        }

        let res = warmup_account(
            manager,
            &account.id,
            Some(account.login.clone()),
            force_warmup,
        )
        .await;

        if let Some(ref quota) = res.quota {
            app_state
                .usage_cache
                .put_codex_oauth(account.id.clone(), quota.clone());
            cache_updated = true;
        }

        match res.status {
            CodexWarmupStatus::Warmed => {
                warmed += 1;
                sent_upstream = true;
            }
            CodexWarmupStatus::AlreadyWarm => {
                skipped += 1;
                sent_upstream = false;
            }
            CodexWarmupStatus::Failed => {
                failed += 1;
                sent_upstream = false;
            }
        }
        results.push(res);
    }

    if cache_updated {
        crate::tray::schedule_tray_refresh(&app);
    }

    Ok(CodexWarmupBatchResult {
        total: results.len(),
        warmed,
        skipped,
        failed,
        results,
    })
}
