//! Codex OAuth Tauri Commands
//!
//! 提供 OpenAI ChatGPT Plus/Pro OAuth 认证相关的 Tauri 命令。
//!
//! 大部分认证命令通过通用 `auth_*` 命令（参见 `commands::auth`）暴露给前端，
//! 此处定义 State wrapper 以及 Codex OAuth 专属的订阅额度和模型列表查询命令。

use crate::proxy::providers::codex_oauth_auth::{CodexOAuthError, CodexOAuthManager};
use crate::services::codex_oauth_models::{fetch_models_with_token_checked, CodexOAuthModelsError};
use crate::services::codex_workspaces::fetch_workspace_names;
use crate::services::model_fetch::FetchedModel;
use crate::services::subscription::{
    query_codex_quota_with_auth_status, CredentialStatus, SubscriptionQuota,
};
use std::future::Future;
use std::sync::Arc;
use tauri::{Emitter, State};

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
        app_state
            .usage_cache
            .put_codex_oauth(id.clone(), quota.clone());
        crate::tray::schedule_tray_refresh(&app);
        if quota.success {
            refresh_workspace_names_in_background(app, Arc::clone(manager), id);
        }
    }
    result
}

/// 账号表在后台变了（前端据此重新读取），payload 是 auth provider
const MANAGED_AUTH_UPDATED_EVENT: &str = "managed-auth-updated";

/// 额度查成功后顺带补 workspace 名称（#11023）。放后台：不拖慢额度显示，查不到也只是
/// 继续显示邮箱，下次刷新额度再试。
fn refresh_workspace_names_in_background(
    app: tauri::AppHandle,
    manager: Arc<CodexOAuthManager>,
    id: String,
) {
    tauri::async_runtime::spawn(async move {
        let refreshed = manager
            .refresh_workspace_names(&id, |token, workspace| async move {
                fetch_workspace_names(&token, &workspace).await
            })
            .await;
        match refreshed {
            Ok(true) => {
                if let Err(e) = app.emit(MANAGED_AUTH_UPDATED_EVENT, "codex_oauth") {
                    log::warn!("[CodexOAuth] 通知前端账号更新失败: {e}");
                }
                crate::tray::schedule_tray_refresh(&app);
            }
            Ok(false) => {}
            Err(e) => log::warn!("[CodexOAuth] 查询 workspace 名称失败: {e}"),
        }
    });
}

async fn resolve_account_token_for_quota(
    manager: &CodexOAuthManager,
    id: &str,
) -> Result<Result<String, SubscriptionQuota>, String> {
    match manager.get_valid_token_for_account(id).await {
        Ok(token) => Ok(Ok(token)),
        // 网络 / 刷新端点暂时失败不代表登录失效：以 Err 传播，前端 retry 并保留
        // 上次成功值，托盘缓存也不被覆盖；只有确定的凭据问题才标成过期。
        Err(e) if is_transient_token_error(&e) => {
            Err(format!("Codex OAuth token unavailable: {e}"))
        }
        Err(e) => Ok(Err(SubscriptionQuota::error(
            "codex_oauth",
            CredentialStatus::Expired,
            format!("Codex OAuth token unavailable: {e}"),
        ))),
    }
}

async fn query_codex_oauth_quota_with<F, Fut>(
    manager: &CodexOAuthManager,
    id: &str,
    mut fetcher: F,
) -> Result<SubscriptionQuota, String>
where
    F: FnMut(String, String) -> Fut,
    Fut: Future<Output = Result<(SubscriptionQuota, bool), String>>,
{
    let token = match resolve_account_token_for_quota(manager, id).await? {
        Ok(t) => t,
        Err(expired) => return Ok(expired),
    };
    let chatgpt_account_id = manager
        .chatgpt_account_id_for_account(id)
        .await
        .map_err(|e| e.to_string())?;

    // 瞬时传输失败以 Err 传播（前端 reject → retry + 保留上次成功值）。
    let (quota, unauthorized) = fetcher(token.clone(), chatgpt_account_id).await?;
    if !unauthorized {
        return Ok(quota);
    }

    // 仅上游明确返回 401 时失效持久化 access_token，刷新一次后重试额度查询
    manager.invalidate_access_token_if_matches(id, &token).await;
    let new_token = match resolve_account_token_for_quota(manager, id).await? {
        Ok(t) => t,
        Err(expired) => return Ok(expired),
    };
    if new_token.trim() == token.trim() {
        return Ok(quota);
    }
    let new_chatgpt_account_id = manager
        .chatgpt_account_id_for_account(id)
        .await
        .map_err(|e| e.to_string())?;
    fetcher(new_token, new_chatgpt_account_id)
        .await
        .map(|(retry_quota, _)| retry_quota)
}

async fn query_codex_oauth_quota_for(
    manager: &CodexOAuthManager,
    id: &str,
) -> Result<SubscriptionQuota, String> {
    query_codex_oauth_quota_with(manager, id, |token, chatgpt_account_id| async move {
        query_codex_quota_with_auth_status(
            &token,
            Some(&chatgpt_account_id),
            "codex_oauth",
            "Codex OAuth access token expired or rejected. Please re-login via cc-switch.",
        )
        .await
    })
    .await
}

pub(super) fn is_transient_token_error(error: &CodexOAuthError) -> bool {
    matches!(
        error,
        CodexOAuthError::NetworkError(_)
            | CodexOAuthError::TokenFetchFailed(_)
            | CodexOAuthError::IoError(_)
    )
}

async fn get_codex_oauth_models_with<F, Fut>(
    manager: &CodexOAuthManager,
    id: &str,
    mut fetcher: F,
) -> Result<Vec<FetchedModel>, String>
where
    F: FnMut(String, String) -> Fut,
    Fut: Future<Output = Result<Vec<FetchedModel>, CodexOAuthModelsError>>,
{
    let token = manager
        .get_valid_token_for_account(id)
        .await
        .map_err(|e| format!("Codex OAuth token unavailable: {e}"))?;
    let chatgpt_account_id = manager
        .chatgpt_account_id_for_account(id)
        .await
        .map_err(|e| e.to_string())?;

    match fetcher(token.clone(), chatgpt_account_id).await {
        Ok(models) => Ok(models),
        Err(CodexOAuthModelsError::Other(msg)) => Err(msg),
        Err(CodexOAuthModelsError::Unauthorized(msg)) => {
            manager.invalidate_access_token_if_matches(id, &token).await;
            let new_token = manager
                .get_valid_token_for_account(id)
                .await
                .map_err(|e| format!("Codex OAuth token unavailable: {e}"))?;
            if new_token.trim() == token.trim() {
                return Err(msg);
            }
            let new_chatgpt_account_id = manager
                .chatgpt_account_id_for_account(id)
                .await
                .map_err(|e| e.to_string())?;
            fetcher(new_token, new_chatgpt_account_id)
                .await
                .map_err(CodexOAuthModelsError::into_message)
        }
    }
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

    get_codex_oauth_models_with(manager, &id, |token, chatgpt_account_id| async move {
        fetch_models_with_token_checked(&token, &chatgpt_account_id).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::providers::codex_oauth_auth::tests::{
        new_mock_test_manager, seed_mock_account_with_persisted_token, spawn_mock_oauth_server,
    };
    use crate::test_support::TestHome;
    use serial_test::serial;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test]
    #[serial]
    async fn quota_401_invalidates_persisted_token_refreshes_and_retries_once() {
        let _home = TestHome::new();
        let (url, mock, server) = spawn_mock_oauth_server(Duration::ZERO).await;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().to_path_buf();
        let now_ms = chrono::Utc::now().timestamp_millis();

        let manager = new_mock_test_manager(path.clone(), url.clone());
        let account = seed_mock_account_with_persisted_token(
            &manager,
            "quota401",
            "rt-initial",
            Some((
                "at-stale",
                now_ms + 5 * 24 * 3_600_000,
                now_ms - 24 * 3_600_000,
            )),
        )
        .await;

        let calls = Arc::new(AtomicUsize::new(0));
        let seen_tokens = Arc::new(std::sync::Mutex::new(Vec::new()));
        let quota = query_codex_oauth_quota_with(&manager, &account.id, {
            let calls = Arc::clone(&calls);
            let seen_tokens = Arc::clone(&seen_tokens);
            move |token, _| {
                let calls = Arc::clone(&calls);
                let seen_tokens = Arc::clone(&seen_tokens);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    seen_tokens.lock().unwrap().push(token.clone());
                    if token == "at-stale" {
                        Ok((
                            SubscriptionQuota::error(
                                "codex_oauth",
                                CredentialStatus::Expired,
                                "HTTP 401".to_string(),
                            ),
                            true,
                        ))
                    } else {
                        Ok((
                            SubscriptionQuota {
                                tool: "codex_oauth".to_string(),
                                credential_status: CredentialStatus::Valid,
                                credential_message: None,
                                success: true,
                                tiers: vec![],
                                extra_usage: None,
                                reset_credits: None,
                                credits_balance: None,
                                plan_name: Some("Plus".to_string()),
                                error: None,
                                queried_at: None,
                            },
                            false,
                        ))
                    }
                }
            }
        })
        .await
        .unwrap();

        assert!(quota.success);
        assert!(matches!(quota.credential_status, CredentialStatus::Valid));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            *seen_tokens.lock().unwrap(),
            vec!["at-stale".to_string(), "at-rotated-1".to_string()]
        );
        assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

        let reloaded = new_mock_test_manager(path, url);
        assert_eq!(
            reloaded
                .get_valid_token_for_account(&account.id)
                .await
                .unwrap(),
            "at-rotated-1"
        );
        assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

        server.abort();
    }

    /// 换了新 token 仍然 401：后续自动查额度不能每次都再轮换一次 refresh_token。
    #[tokio::test]
    #[serial]
    async fn persistent_quota_401_rotates_the_refresh_token_only_once() {
        let _home = TestHome::new();
        let (url, mock, server) = spawn_mock_oauth_server(Duration::ZERO).await;
        let temp = tempfile::tempdir().unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();

        let manager = new_mock_test_manager(temp.path().to_path_buf(), url);
        let account = seed_mock_account_with_persisted_token(
            &manager,
            "quota401loop",
            "rt-initial",
            Some((
                "at-stale",
                now_ms + 5 * 24 * 3_600_000,
                now_ms - 24 * 3_600_000,
            )),
        )
        .await;

        for _ in 0..5 {
            let quota = query_codex_oauth_quota_with(&manager, &account.id, |_, _| async {
                Ok((
                    SubscriptionQuota::error(
                        "codex_oauth",
                        CredentialStatus::Expired,
                        "HTTP 401".to_string(),
                    ),
                    true,
                ))
            })
            .await
            .unwrap();
            assert!(matches!(quota.credential_status, CredentialStatus::Expired));
        }
        assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

        server.abort();
    }

    #[tokio::test]
    #[serial]
    async fn quota_403_does_not_invalidate_persisted_token_or_retry() {
        let _home = TestHome::new();
        let (url, mock, server) = spawn_mock_oauth_server(Duration::ZERO).await;
        let temp = tempfile::tempdir().unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();

        let manager = new_mock_test_manager(temp.path().to_path_buf(), url);
        let account = seed_mock_account_with_persisted_token(
            &manager,
            "quota403",
            "rt-initial",
            Some(("at-valid", now_ms + 5 * 24 * 3_600_000, now_ms)),
        )
        .await;

        let calls = Arc::new(AtomicUsize::new(0));
        let quota = query_codex_oauth_quota_with(&manager, &account.id, {
            let calls = Arc::clone(&calls);
            move |_, _| {
                let calls = Arc::clone(&calls);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok((
                        SubscriptionQuota::error(
                            "codex_oauth",
                            CredentialStatus::Expired,
                            "HTTP 403".to_string(),
                        ),
                        false,
                    ))
                }
            }
        })
        .await
        .unwrap();

        assert!(!quota.success);
        assert!(matches!(quota.credential_status, CredentialStatus::Expired));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(mock.hits.load(Ordering::SeqCst), 0);
        assert_eq!(
            manager
                .get_valid_token_for_account(&account.id)
                .await
                .unwrap(),
            "at-valid"
        );

        server.abort();
    }

    #[tokio::test]
    #[serial]
    async fn models_401_invalidates_persisted_token_refreshes_and_retries_once() {
        let _home = TestHome::new();
        let (url, mock, server) = spawn_mock_oauth_server(Duration::ZERO).await;
        let temp = tempfile::tempdir().unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();

        let manager = new_mock_test_manager(temp.path().to_path_buf(), url);
        let account = seed_mock_account_with_persisted_token(
            &manager,
            "models401",
            "rt-initial",
            Some((
                "at-stale",
                now_ms + 5 * 24 * 3_600_000,
                now_ms - 24 * 3_600_000,
            )),
        )
        .await;

        let calls = Arc::new(AtomicUsize::new(0));
        let models = get_codex_oauth_models_with(&manager, &account.id, {
            let calls = Arc::clone(&calls);
            move |token, _| {
                let calls = Arc::clone(&calls);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    if token == "at-stale" {
                        Err(CodexOAuthModelsError::Unauthorized(
                            "HTTP 401 Unauthorized".to_string(),
                        ))
                    } else {
                        Ok(vec![FetchedModel {
                            id: "gpt-5".to_string(),
                            owned_by: Some("openai".to_string()),
                        }])
                    }
                }
            }
        })
        .await
        .unwrap();

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-5");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(mock.hits.load(Ordering::SeqCst), 1);

        server.abort();
    }
}
