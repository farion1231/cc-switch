//! 小浣熊 OAuth 托管账号专用命令（登录通用流程走 commands::auth 的 ManagedAuth 系列）。

use std::sync::Arc;
use tauri::State;

use crate::commands::auth::ManagedAuthAccount;
use crate::proxy::providers::raccoon_oauth_auth::{
    RaccoonAccountInfo, RaccoonGrantResult, RaccoonModelInfo, RaccoonOAuthManager,
    RaccoonQuotaSnapshot, RACCOON_OAUTH_PROVIDER,
};
use crate::services::model_fetch::FetchedModel;

pub struct RaccoonOAuthState(pub Arc<RaccoonOAuthManager>);

pub(crate) fn map_raccoon_account(info: RaccoonAccountInfo) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: info.is_default,
        id: info.id,
        provider: RACCOON_OAUTH_PROVIDER.to_string(),
        login: info.login,
        avatar_url: info.avatar_url,
        authenticated_at: info.authenticated_at,
        github_domain: "xiaohuanxiong.com".to_string(),
        reauth_required: false,
        requires_reauth: info.requires_reauth,
        account_kind: None,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_raccoon_oauth_models(
    account_id: Option<String>,
    state: State<'_, RaccoonOAuthState>,
) -> Result<Vec<FetchedModel>, String> {
    let models = state
        .0
        .fetch_models_with_auto_refresh(account_id.as_deref())
        .await
        .map_err(|error| format!("获取小浣熊模型列表失败: {error}"))?;
    Ok(models
        .into_iter()
        .map(|model| FetchedModel {
            id: model.id,
            owned_by: Some("xiaohuanxiong".to_string()),
        })
        .collect())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_raccoon_oauth_models_detailed(
    account_id: Option<String>,
    state: State<'_, RaccoonOAuthState>,
) -> Result<Vec<RaccoonModelInfo>, String> {
    state
        .0
        .fetch_models_with_auto_refresh(account_id.as_deref())
        .await
        .map_err(|error| format!("获取小浣熊模型目录失败: {error}"))
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_raccoon_oauth_quota(
    account_id: Option<String>,
    state: State<'_, RaccoonOAuthState>,
) -> Result<RaccoonQuotaSnapshot, String> {
    state
        .0
        .fetch_balance_for_account(account_id.as_deref())
        .await
        .map_err(|error| format!("查询小浣熊积分失败: {error}"))
}

#[tauri::command(rename_all = "camelCase")]
pub async fn raccoon_oauth_claim_login_reward(
    account_id: Option<String>,
    state: State<'_, RaccoonOAuthState>,
) -> Result<RaccoonGrantResult, String> {
    state
        .0
        .claim_login_reward(account_id.as_deref())
        .await
        .map_err(|error| format!("领取小浣熊登录奖励失败: {error}"))
}

#[tauri::command(rename_all = "camelCase")]
pub async fn raccoon_oauth_submit_callback(
    flow_id: String,
    callback_url: String,
    state: State<'_, RaccoonOAuthState>,
) -> Result<ManagedAuthAccount, String> {
    let account = state
        .0
        .submit_callback_url(&flow_id, &callback_url)
        .await
        .map_err(|error| error.to_string())?;
    Ok(map_raccoon_account(account))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::providers::raccoon_oauth_auth::{RaccoonEndpoints, RaccoonOAuthError};
    use axum::{
        extract::State as AxumState,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::{get, post},
        Json, Router,
    };
    use serde_json::{json, Value};
    use std::sync::Mutex as StdMutex;

    struct MockState {
        grant_headers: StdMutex<Vec<(String, Option<String>, String)>>,
    }

    async fn spawn_mock_upstream() -> (String, Arc<MockState>, tokio::task::JoinHandle<()>) {
        let mock = Arc::new(MockState {
            grant_headers: StdMutex::new(Vec::new()),
        });
        let app = Router::new()
            .route(
                "/api/web/auth/v1/login_with_authorization_code",
                post(|Json(body): Json<Value>| async move {
                    let code = body.get("authorization_code").and_then(Value::as_str).unwrap_or("");
                    if code == "bad-code" {
                        return (
                            StatusCode::OK,
                            Json(json!({ "code": 200035, "message": "authorization_code_not_found", "data": null })),
                        )
                            .into_response();
                    }
                    Json(json!({
                        "code": 0,
                        "data": {
                            "access_token": "jwt-access-1",
                            "refresh_token": "refresh-1",
                            "expires_at": (chrono::Utc::now().timestamp() + 3600) * 1000,
                            "user_id": "u-1"
                        }
                    }))
                    .into_response()
                }),
            )
            .route(
                "/api/web/auth/v1/user_info",
                get(|headers: HeaderMap| async move {
                    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                    if auth != "Bearer jwt-access-1" && auth != "Bearer jwt-access-2" {
                        return (StatusCode::UNAUTHORIZED, Json(json!({ "code": 200003, "message": "authorization_verify_error" }))).into_response();
                    }
                    Json(json!({ "code": 0, "data": { "id": "u-1", "name": "小浣熊测试号", "office_identity": "personal", "avatar": "https://cdn.example.com/a.png" } })).into_response()
                }),
            )
            .route(
                "/api/web/auth/v1/refresh",
                post(|Json(body): Json<Value>| async move {
                    let rt = body.get("refresh_token").and_then(Value::as_str).unwrap_or("");
                    if rt == "revoked-refresh" {
                        return (StatusCode::UNAUTHORIZED, Json(json!({ "code": 401, "message": "unauthorized" }))).into_response();
                    }
                    if rt != "refresh-1" && rt != "refresh-rotated" {
                        return (StatusCode::UNAUTHORIZED, Json(json!({ "code": 401 }))).into_response();
                    }
                    Json(json!({ "code": 0, "data": { "access_token": "jwt-access-2", "refresh_token": "refresh-rotated" } })).into_response()
                }),
            )
            .route(
                "/api/web/points/v1/balance",
                get(|headers: HeaderMap| async move {
                    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                    if auth == "Bearer jwt-access-1" {
                        // 模拟本地还没到期但上游已吊销 access token，触发强制续期重试
                        return (StatusCode::UNAUTHORIZED, Json(json!({ "code": 200003 }))).into_response();
                    }
                    if auth != "Bearer jwt-access-2" {
                        return (StatusCode::UNAUTHORIZED, Json(json!({ "code": 200003 }))).into_response();
                    }
                    Json(json!({ "code": 0, "data": { "available_points": "12345" } })).into_response()
                }),
            )
            .route(
                "/api/web/desktop/v1/login/points/grant",
                post(
                    |AxumState(mock): AxumState<Arc<MockState>>, headers: HeaderMap, body: axum::body::Bytes| async move {
                        assert!(body.is_empty(), "grant POST must have empty body");
                        mock.grant_headers.lock().unwrap().push((
                            headers.get("x-client-platform").and_then(|v| v.to_str().ok()).unwrap_or("").to_string(),
                            headers.get("x-org-code").and_then(|v| v.to_str().ok()).map(str::to_string),
                            headers.get("x-raccoon-language").and_then(|v| v.to_str().ok()).unwrap_or("").to_string(),
                        ));
                        Json(json!({ "code": 0, "data": { "granted": true, "popup": { "points": 300 } } })).into_response()
                    },
                )
                .with_state(mock.clone()),
            )
            .route(
                "/api/web/llm/v2/model_catalog",
                get(|headers: HeaderMap| async move {
                    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                    if !auth.starts_with("Bearer ") {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    Json(json!({
                        "code": 0,
                        "data": {
                            "categories": [{
                                "models": [
                                    { "name": "raccoon-8c4485", "description": "Raccoon Chat", "context_window": 180000, "billing_multiplier": "0.8" },
                                    { "name": "sn-deepseek-v4-flash", "display_name": "DeepSeek V4 Flash", "context_window": 1000000, "tags": ["vision"] }
                                ]
                            }]
                        }
                    })).into_response()
                }),
            )
            .with_state(mock.clone());

        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}"), mock, handle)
    }

    #[tokio::test]
    async fn full_oauth_refresh_balance_grant_and_model_flow() {
        let (base, mock, server) = spawn_mock_upstream().await;
        let temp = tempfile::tempdir().unwrap();
        let endpoints = RaccoonEndpoints {
            origin: base.clone(),
            llm_base: format!("{base}/api/web/llm/v2"),
            auth_base: format!("{base}/api/web/auth/v1"),
            points_base: format!("{base}/api/web/points/v1"),
        };
        let manager =
            RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints.clone(), 0);

        let started = manager.start_login().await.unwrap();
        assert!(started.auth_url.contains("login_source=desktop"));
        assert!(started.auth_url.contains("appname="));
        assert!(started.auth_url.contains("desktop_callback=loopback"));

        // state 不一致的手动回调必须被拒绝
        let mismatch = manager
            .submit_callback_url(
                &started.flow_id,
                "http://127.0.0.1:9999/auth/callback?code=ok&state=wrong",
            )
            .await;
        assert!(matches!(
            mismatch,
            Err(RaccoonOAuthError::CallbackStateMismatch)
        ));

        // 模拟同机浏览器 loopback 回调
        let redirect_uri = &started.redirect_uri;
        let state_param = url::Url::parse(&started.auth_url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1;
        // 关闭系统代理对本机回环的影响：loopback 请求直连
        let resp = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("{redirect_uri}?code=good-code&state={state_param}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);

        let account = manager
            .poll_for_token(&started.flow_id)
            .await
            .unwrap()
            .expect("loopback 应完成登录");
        assert_eq!(account.id, "u-1");
        assert_eq!(account.login, "小浣熊测试号");
        assert!(account.is_default);
        assert!(!account.requires_reauth);

        // 落盘文件不含明文多余字段且可重新加载
        let reloaded =
            RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints.clone(), 0);
        assert_eq!(reloaded.get_valid_token().await.unwrap(), "jwt-access-1");

        // balance 首次用 jwt-access-1 被上游 401，管理器应自动刷新为 jwt-access-2 并重试成功
        let quota = manager
            .fetch_balance_for_account(Some("u-1"))
            .await
            .unwrap();
        assert!(quota.success);
        assert_eq!(quota.available_points, Some(12345));
        // reloaded 是旧实例，重新加载磁盘确认轮换后的 refresh_token 已持久化
        let reloaded2 = RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints, 0);
        let token_after_refresh = reloaded2.get_valid_token().await.unwrap();
        assert_eq!(token_after_refresh, "jwt-access-2");
        assert_eq!(
            reloaded2.get_status().await.default_account_id.as_deref(),
            Some("u-1")
        );

        // 领取登录奖励（验证专用头与空 body）
        let grant = manager.claim_login_reward(Some("u-1")).await.unwrap();
        assert!(grant.granted);
        assert_eq!(grant.points, 300);
        {
            let gh = mock.grant_headers.lock().unwrap();
            assert_eq!(gh.len(), 1);
            assert_eq!(gh[0].0, "desktop-windows");
            assert_eq!(gh[0].1.as_deref(), Some("personal"));
            assert_eq!(gh[0].2, "zh");
        }

        // 模型目录
        let models = manager.fetch_models(Some("u-1")).await.unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "raccoon-8c4485");
        assert!(models[1].supports_images);

        // 删除账号与登出
        manager.remove_account("u-1").await.unwrap();
        assert!(manager.list_accounts().await.is_empty());
        assert!(manager.remove_account("u-1").await.is_err());

        // 手动粘贴回调完成登录，且后台轮询也能读到相同结果
        let started2 = manager.start_login().await.unwrap();
        let state2 = url::Url::parse(&started2.auth_url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1;
        let pasted = manager
            .submit_callback_url(
                &started2.flow_id,
                &format!("office-raccoon://auth/callback?code=manual-code&state={state2}"),
            )
            .await
            .unwrap();
        assert_eq!(pasted.id, "u-1");
        let polled = manager
            .poll_for_token(&started2.flow_id)
            .await
            .unwrap()
            .expect("粘贴后后台轮询也应读到结果");
        assert_eq!(polled.id, pasted.id);
        assert!(manager.cancel_login(&started2.flow_id).await);
        assert!(matches!(
            manager.poll_for_token(&started2.flow_id).await,
            Err(RaccoonOAuthError::LoginSessionNotFound)
        ));

        server.abort();
    }
}
