//! 小浣熊（商汤办公小浣熊，xiaohuanxiong.com）托管账号与 OAuth。
//!
//! 协议口径对齐官方桌面客户端与 cpa-freetier2api-plugin：
//! - 授权页：{origin}/code/authorize?login_source=desktop&appname=办公小浣熊客户端&state=…&desktop_callback=loopback&redirect=…
//!   强制 loopback 回调，避免 office-raccoon:// 深链被官方客户端截走；回调打不到本机时
//!   支持手动粘贴完整回调链接（http loopback 或 office-raccoon:// 深链，严格校验 state）。
//!   旧的微信扫码通道上游已下线（404），不实现。
//! - 换票：POST {auth_base}/login_with_authorization_code body {"authorization_code":…}
//! - 续期：POST {auth_base}/refresh body {"refresh_token":…}，refresh_token 可能轮换，必须写回
//! - 资料：GET {auth_base}/user_info（id / name / office_identity）
//! - 积分：GET {points_base}/balance（available_points）
//! - 登录奖励：POST {origin}/api/web/desktop/v1/login/points/grant（无 body，每号一次，幂等）。
//!   小浣熊没有每日签到端点，每日积分由服务端自动发放。
//! - 对话：{llm_base}/chat/completions，OpenAI Chat Completions 形状，由本地代理转发并注入凭据。

use axum::{
    extract::{RawQuery, State as AxumState},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{Html, IntoResponse},
    routing::get,
    Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex},
};
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::proxy::error::ProxyError;

pub const RACCOON_OAUTH_PROVIDER: &str = "raccoon_oauth";
pub const RACCOON_ORIGIN: &str = "https://xiaohuanxiong.com";
pub const RACCOON_LLM_BASE: &str = "https://xiaohuanxiong.com/api/web/llm/v2";
pub const RACCOON_AUTH_BASE: &str = "https://xiaohuanxiong.com/api/web/auth/v1";
pub const RACCOON_POINTS_BASE: &str = "https://xiaohuanxiong.com/api/web/points/v1";

const AUTHORIZE_PATH: &str = "/code/authorize";
const LOGIN_APP_NAME: &str = "办公小浣熊客户端";
const CALLBACK_PATH: &str = "/auth/callback";
const PREFERRED_CALLBACK_PORT: u16 = 37913;
const LOGIN_TTL_SECS: u64 = 15 * 60;
const TOKEN_REFRESH_BUFFER_SECS: i64 = 120;
const DEFAULT_TOKEN_LIFETIME_SECS: i64 = 3600;
const API_TIMEOUT_SECS: u64 = 30;
const MODELS_TIMEOUT_SECS: u64 = 15;
const MAX_API_BODY_BYTES: usize = 4 * 1024 * 1024;

/// 与官方当前 windows-x64 桌面发布对齐（download/catalog 1.3.7）。
pub const DEFAULT_CLIENT_VERSION: &str = "v1.3.7";
const DEFAULT_CONTEXT_WINDOW: i64 = 1_000_000;
const DEFAULT_MAX_OUTPUT_TOKENS: i64 = 64_000;

const ERR_CODE_AUTH_CODE_EXPIRED: i64 = 200035;
const ERR_CODE_AUTH_VERIFY_FAILED: i64 = 200003;
const GRANT_CLIENT_PLATFORM: &str = "desktop-windows";
const GRANT_CLIENT_VERSION: &str = "v1.3.7";

#[derive(Debug, thiserror::Error)]
pub enum RaccoonOAuthError {
    #[error("小浣熊接口请求失败: {0}")]
    TokenFetchFailed(String),
    #[error("小浣熊刷新令牌或访问令牌已失效，请重新登录该账号")]
    RefreshTokenInvalid,
    #[error("小浣熊账号需要重新登录: {0}")]
    ReauthRequired(String),
    #[error("网络错误: {0}")]
    NetworkError(String),
    #[error("响应解析失败: {0}")]
    ParseError(String),
    #[error("本地存储读写失败: {0}")]
    IoError(String),
    #[error("小浣熊账号不存在: {0}")]
    AccountNotFound(String),
    #[error("登录会话不存在或已结束，请重新发起登录")]
    LoginSessionNotFound,
    #[error("登录已过期，请重新发起登录")]
    LoginExpired,
    #[error("回调链接的 state 与本次登录不一致，请使用本次打开的授权页面，授权后重新复制完整地址")]
    CallbackStateMismatch,
    #[error("{0}")]
    InvalidCallbackUrl(String),
    #[error("{0}")]
    InvalidGrant(String),
}

impl RaccoonOAuthError {
    pub(crate) fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::NetworkError(_)
                | Self::ParseError(_)
                | Self::IoError(_)
                | Self::TokenFetchFailed(_)
        )
    }
}

impl From<reqwest::Error> for RaccoonOAuthError {
    fn from(err: reqwest::Error) -> Self {
        Self::NetworkError(err.to_string())
    }
}

impl From<std::io::Error> for RaccoonOAuthError {
    fn from(err: std::io::Error) -> Self {
        Self::IoError(err.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaccoonEndpoints {
    pub origin: String,
    pub llm_base: String,
    pub auth_base: String,
    pub points_base: String,
}

impl Default for RaccoonEndpoints {
    fn default() -> Self {
        Self {
            origin: RACCOON_ORIGIN.to_string(),
            llm_base: RACCOON_LLM_BASE.to_string(),
            auth_base: RACCOON_AUTH_BASE.to_string(),
            points_base: RACCOON_POINTS_BASE.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RaccoonAccountData {
    account_id: String,
    #[serde(default)]
    uid: String,
    #[serde(default)]
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_at: i64,
    #[serde(default)]
    office_identity: String,
    #[serde(default)]
    authenticated_at: i64,
    #[serde(default)]
    requires_reauth: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RaccoonOAuthStore {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    accounts: HashMap<String, RaccoonAccountData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_account_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RaccoonAccountInfo {
    pub id: String,
    pub login: String,
    pub avatar_url: Option<String>,
    pub authenticated_at: i64,
    pub is_default: bool,
    pub requires_reauth: bool,
}

#[derive(Debug, Clone)]
pub struct RaccoonAuthStatus {
    pub accounts: Vec<RaccoonAccountInfo>,
    pub default_account_id: Option<String>,
    pub authenticated: bool,
}

pub struct StartRaccoonLogin {
    pub flow_id: String,
    pub auth_url: String,
    pub redirect_uri: String,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RaccoonGrantResult {
    pub granted: bool,
    pub already: bool,
    pub points: i64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RaccoonQuotaSnapshot {
    pub success: bool,
    pub available_points: Option<i64>,
    pub requires_reauth: bool,
    pub error: Option<String>,
    pub queried_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RaccoonModelInfo {
    pub id: String,
    pub name: String,
    pub context_window: i64,
    pub max_tokens: i64,
    pub supports_images: bool,
    pub supports_tools: bool,
    pub billing_multiplier: Option<String>,
}

#[derive(Clone)]
struct CallbackContext {
    expected_state: String,
    slot: Arc<StdMutex<Option<Result<String, String>>>>,
}

struct PendingLogin {
    state: String,
    expires_at_ms: i64,
    callback_result: Arc<StdMutex<Option<Result<String, String>>>>,
    exchange_lock: Mutex<()>,
    completed: StdMutex<Option<RaccoonAccountData>>,
    shutdown: StdMutex<Option<tokio::sync::oneshot::Sender<()>>>,
    task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
}

impl PendingLogin {
    fn stop_listener(&self) {
        if let Ok(mut guard) = self.shutdown.lock() {
            if let Some(sender) = guard.take() {
                let _ = sender.send(());
            }
        }
        if let Ok(mut guard) = self.task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
    }

    fn is_expired(&self, now_ms: i64) -> bool {
        self.expires_at_ms <= now_ms
    }
}

impl Drop for PendingLogin {
    fn drop(&mut self) {
        self.stop_listener();
    }
}

pub struct RaccoonOAuthManager {
    accounts: RwLock<HashMap<String, RaccoonAccountData>>,
    default_account_id: RwLock<Option<String>>,
    refresh_locks: RwLock<HashMap<String, Arc<Mutex<()>>>>,
    mutation_lock: Mutex<()>,
    pending: Mutex<HashMap<String, Arc<PendingLogin>>>,
    storage_path: PathBuf,
    endpoints: RaccoonEndpoints,
    preferred_callback_port: u16,
}

impl RaccoonOAuthManager {
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_config(
            data_dir,
            RaccoonEndpoints::default(),
            PREFERRED_CALLBACK_PORT,
        )
    }

    pub fn with_config(
        data_dir: PathBuf,
        endpoints: RaccoonEndpoints,
        preferred_callback_port: u16,
    ) -> Self {
        let manager = Self {
            accounts: RwLock::new(HashMap::new()),
            default_account_id: RwLock::new(None),
            refresh_locks: RwLock::new(HashMap::new()),
            mutation_lock: Mutex::new(()),
            pending: Mutex::new(HashMap::new()),
            storage_path: data_dir.join("raccoon_oauth_auth.json"),
            endpoints,
            preferred_callback_port,
        };
        if let Err(error) = manager.load_from_disk() {
            log::warn!("[RaccoonOAuth] 加载存储失败: {error}");
        }
        manager
    }

    // ---- 登录 ----

    pub async fn start_login(&self) -> Result<StartRaccoonLogin, RaccoonOAuthError> {
        {
            let now_ms = chrono::Utc::now().timestamp_millis();
            let mut pending = self.pending.lock().await;
            let expired: Vec<String> = pending
                .iter()
                .filter(|(_, session)| session.is_expired(now_ms))
                .map(|(id, _)| id.clone())
                .collect();
            for id in expired {
                if let Some(session) = pending.remove(&id) {
                    session.stop_listener();
                }
            }
        }

        // 64 位小写 hex state
        let state = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let flow_id = Uuid::new_v4().to_string();

        let listener = match tokio::net::TcpListener::bind((
            std::net::Ipv4Addr::LOCALHOST,
            self.preferred_callback_port,
        ))
        .await
        {
            Ok(listener) => listener,
            Err(err) => {
                log::info!(
                    "[RaccoonOAuth] 首选回调端口 {} 不可用（{err}），改用系统分配端口",
                    self.preferred_callback_port
                );
                tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?
            }
        };
        let port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");
        let auth_url = build_authorize_url(
            &self.endpoints.origin,
            LOGIN_APP_NAME,
            &state,
            &redirect_uri,
        )?;

        let callback_result = Arc::new(StdMutex::new(None));
        let ctx = CallbackContext {
            expected_state: state.clone(),
            slot: callback_result.clone(),
        };
        let router = Router::new()
            .route(CALLBACK_PATH, get(handle_loopback_callback))
            .with_state(ctx);
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            if let Err(error) = server.await {
                log::warn!("[RaccoonOAuth] loopback 回调服务异常退出: {error}");
            }
        });

        let session = Arc::new(PendingLogin {
            state,
            expires_at_ms: chrono::Utc::now().timestamp_millis() + (LOGIN_TTL_SECS as i64) * 1000,
            callback_result,
            exchange_lock: Mutex::new(()),
            completed: StdMutex::new(None),
            shutdown: StdMutex::new(Some(shutdown_tx)),
            task: StdMutex::new(Some(task)),
        });
        self.pending.lock().await.insert(flow_id.clone(), session);

        Ok(StartRaccoonLogin {
            flow_id,
            auth_url,
            redirect_uri,
            expires_in: LOGIN_TTL_SECS,
        })
    }

    /// 轮询登录状态：loopback 收到授权码后由这里统一换票；手动粘贴提交的结果也从这里返回，
    /// 保证后台轮询一定能正常收尾。
    pub async fn poll_for_token(
        &self,
        flow_id: &str,
    ) -> Result<Option<RaccoonAccountInfo>, RaccoonOAuthError> {
        let session = self
            .pending
            .lock()
            .await
            .get(flow_id)
            .cloned()
            .ok_or(RaccoonOAuthError::LoginSessionNotFound)?;

        if session.is_expired(chrono::Utc::now().timestamp_millis()) {
            self.remove_pending(flow_id).await;
            return Err(RaccoonOAuthError::LoginExpired);
        }

        if let Some(info) = self.completed_info(&session).await {
            return Ok(Some(info));
        }

        let _exchange_guard = session.exchange_lock.lock().await;
        if let Some(info) = self.completed_info(&session).await {
            return Ok(Some(info));
        }

        let code_result = session
            .callback_result
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        let Some(code_result) = code_result else {
            return Ok(None);
        };

        let code = match code_result {
            Ok(code) => code,
            Err(message) => {
                self.remove_pending(flow_id).await;
                return Err(RaccoonOAuthError::InvalidGrant(message));
            }
        };

        match self.exchange_code(&code).await {
            Ok(exchanged) => {
                let account = self.complete_login_tokens(exchanged).await?;
                self.finish_session(&session, account).await;
                Ok(Some(self.completed_info(&session).await.unwrap()))
            }
            Err(error) => {
                // 授权码一次性且短时效，失败时结束本次会话，避免反复重试已消费 code。
                self.remove_pending(flow_id).await;
                Err(error)
            }
        }
    }

    pub async fn submit_callback_url(
        &self,
        flow_id: &str,
        raw_url: &str,
    ) -> Result<RaccoonAccountInfo, RaccoonOAuthError> {
        let (code, state) = parse_callback_url(raw_url)?;
        let session = self
            .pending
            .lock()
            .await
            .get(flow_id)
            .cloned()
            .ok_or(RaccoonOAuthError::LoginSessionNotFound)?;
        if session.is_expired(chrono::Utc::now().timestamp_millis()) {
            self.remove_pending(flow_id).await;
            return Err(RaccoonOAuthError::LoginExpired);
        }
        if state.trim() != session.state {
            return Err(RaccoonOAuthError::CallbackStateMismatch);
        }

        let _exchange_guard = session.exchange_lock.lock().await;
        if let Some(info) = self.completed_info(&session).await {
            return Ok(info);
        }

        let exchanged = self.exchange_code(&code).await?;
        let account = self.complete_login_tokens(exchanged).await?;
        self.finish_session(&session, account).await;
        self.completed_info(&session)
            .await
            .ok_or_else(|| RaccoonOAuthError::ParseError("登录会话状态异常".to_string()))
    }

    async fn completed_info(&self, session: &PendingLogin) -> Option<RaccoonAccountInfo> {
        let data = session.completed.lock().ok()?.clone()?;
        let default_id = self.default_account_id.read().await.clone();
        Some(build_account_info(&data, default_id.as_deref()))
    }

    async fn finish_session(&self, session: &PendingLogin, account: RaccoonAccountData) {
        session.stop_listener();
        if let Ok(mut guard) = session.callback_result.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = session.completed.lock() {
            *guard = Some(account);
        }
    }

    pub async fn cancel_login(&self, flow_id: &str) -> bool {
        let session = self.pending.lock().await.remove(flow_id);
        match session {
            Some(session) => {
                session.stop_listener();
                true
            }
            None => false,
        }
    }

    async fn remove_pending(&self, flow_id: &str) {
        if let Some(session) = self.pending.lock().await.remove(flow_id) {
            session.stop_listener();
        }
    }

    async fn exchange_code(&self, code: &str) -> Result<ExchangedTokens, RaccoonOAuthError> {
        let url = format!(
            "{}/login_with_authorization_code",
            self.endpoints.auth_base.trim_end_matches('/')
        );
        let response = api_client()
            .post(&url)
            .timeout(std::time::Duration::from_secs(API_TIMEOUT_SECS))
            .headers(api_headers("")?)
            .json(&json!({ "authorization_code": code }))
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = read_limited_body(response).await?;
        if status == 401 || status == 403 {
            return Err(RaccoonOAuthError::InvalidGrant(
                "授权码无效或已过期，请重新发起登录".to_string(),
            ));
        }
        let data = parse_envelope_data(status, &body)?.unwrap_or(Value::Null);
        let access_token = json_string(&data, "access_token").unwrap_or_default();
        let refresh_token = json_string(&data, "refresh_token").unwrap_or_default();
        if access_token.is_empty() || refresh_token.is_empty() {
            return Err(RaccoonOAuthError::TokenFetchFailed(
                "小浣熊换票响应缺少完整凭证（access_token / refresh_token）".to_string(),
            ));
        }
        Ok(ExchangedTokens {
            access_token,
            refresh_token,
            expires_at: normalize_expires_at(data.get("expires_at")),
            uid_hint: json_string(&data, "user_id").unwrap_or_default(),
        })
    }

    async fn complete_login_tokens(
        &self,
        tokens: ExchangedTokens,
    ) -> Result<RaccoonAccountData, RaccoonOAuthError> {
        let expires_at = merge_token_expiry(tokens.expires_at, &tokens.access_token);
        let profile = self.fetch_user_profile(&tokens.access_token).await.ok();
        let uid = profile
            .as_ref()
            .map(|p| p.uid.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| (!tokens.uid_hint.is_empty()).then(|| tokens.uid_hint.clone()))
            .or_else(|| jwt_claims(&tokens.access_token).and_then(|c| json_string(&c, "sub")))
            .unwrap_or_else(|| short_sha256_hex(&tokens.access_token));

        let login = profile
            .as_ref()
            .map(|p| p.nickname.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("小浣熊 ({})", uid.chars().take(8).collect::<String>()));
        let avatar_url = profile
            .as_ref()
            .and_then(|p| p.avatar_url.clone())
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
        let office_identity = profile
            .as_ref()
            .map(|p| p.office_identity.clone())
            .unwrap_or_default();

        let data = RaccoonAccountData {
            account_id: uid.clone(),
            uid,
            login,
            avatar_url,
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at,
            office_identity,
            authenticated_at: now_secs(),
            requires_reauth: false,
        };
        self.upsert_account(data.clone()).await?;
        Ok(data)
    }

    async fn upsert_account(&self, data: RaccoonAccountData) -> Result<(), RaccoonOAuthError> {
        let _guard = self.mutation_lock.lock().await;
        let mut accounts = self.accounts.read().await.clone();
        accounts.insert(data.account_id.clone(), data.clone());
        let current_default = self.default_account_id.read().await.clone();
        let default_account_id = match current_default {
            Some(id) if accounts.contains_key(&id) => Some(id),
            _ => Some(data.account_id.clone()),
        };
        self.persist_and_commit(accounts, default_account_id).await
    }

    // ---- 凭据与自动续期 ----

    pub async fn get_valid_token(&self) -> Result<String, RaccoonOAuthError> {
        let id = self
            .resolve_account_id(None)
            .await
            .ok_or_else(|| RaccoonOAuthError::AccountNotFound("default".to_string()))?;
        self.get_valid_token_for_account(&id).await
    }

    pub async fn get_valid_token_for_account(
        &self,
        account_id: &str,
    ) -> Result<String, RaccoonOAuthError> {
        if let Some(token) = self.fresh_token_for(account_id).await {
            return Ok(token);
        }

        let refresh_lock = self.get_refresh_lock(account_id).await;
        let _refresh_guard = refresh_lock.lock().await;
        if let Some(token) = self.fresh_token_for(account_id).await {
            return Ok(token);
        }

        let account = self
            .accounts
            .read()
            .await
            .get(account_id)
            .cloned()
            .ok_or_else(|| RaccoonOAuthError::AccountNotFound(account_id.to_string()))?;
        if account.requires_reauth {
            return Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()));
        }
        if account.refresh_token.trim().is_empty() {
            let mut updated = account.clone();
            updated.requires_reauth = true;
            self.replace_account(updated).await?;
            return Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()));
        }

        match self.refresh_upstream(&account).await {
            Ok(tokens) => {
                let mut updated = account.clone();
                updated.access_token = tokens.access_token.clone();
                if !tokens.refresh_token.trim().is_empty() {
                    updated.refresh_token = tokens.refresh_token.clone();
                }
                updated.expires_at = merge_token_expiry(tokens.expires_at, &updated.access_token);
                updated.requires_reauth = false;
                self.replace_account(updated).await?;
                Ok(tokens.access_token)
            }
            Err(RaccoonOAuthError::RefreshTokenInvalid) => {
                let mut updated = account.clone();
                updated.requires_reauth = true;
                self.replace_account(updated).await?;
                Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()))
            }
            Err(error) => Err(error),
        }
    }

    /// 上游 401 时强制续期一次（即便本地判断还没到期），避免上游提前吊销 token 后反复 401。
    pub async fn force_refresh_token_for_account(
        &self,
        account_id: &str,
    ) -> Result<String, RaccoonOAuthError> {
        let refresh_lock = self.get_refresh_lock(account_id).await;
        let _refresh_guard = refresh_lock.lock().await;
        let account = self
            .accounts
            .read()
            .await
            .get(account_id)
            .cloned()
            .ok_or_else(|| RaccoonOAuthError::AccountNotFound(account_id.to_string()))?;
        if account.requires_reauth || account.refresh_token.trim().is_empty() {
            return Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()));
        }
        let tokens = self.refresh_upstream(&account).await?;
        let mut updated = account;
        updated.access_token = tokens.access_token.clone();
        if !tokens.refresh_token.trim().is_empty() {
            updated.refresh_token = tokens.refresh_token;
        }
        updated.expires_at = merge_token_expiry(tokens.expires_at, &updated.access_token);
        self.replace_account(updated).await?;
        Ok(tokens.access_token)
    }

    async fn fresh_token_for(&self, account_id: &str) -> Option<String> {
        let accounts = self.accounts.read().await;
        let account = accounts.get(account_id)?;
        if account.requires_reauth || account.access_token.trim().is_empty() {
            return None;
        }
        let expires_at = effective_expires_at(account);
        if expires_at - now_secs() > TOKEN_REFRESH_BUFFER_SECS {
            Some(account.access_token.clone())
        } else {
            None
        }
    }

    async fn refresh_upstream(
        &self,
        account: &RaccoonAccountData,
    ) -> Result<ExchangedTokens, RaccoonOAuthError> {
        let url = format!("{}/refresh", self.endpoints.auth_base.trim_end_matches('/'));
        let response = api_client()
            .post(&url)
            .timeout(std::time::Duration::from_secs(API_TIMEOUT_SECS))
            .headers(api_headers(&account.access_token)?)
            .json(&json!({ "refresh_token": account.refresh_token }))
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = read_limited_body(response).await?;
        if status == 401 || status == 403 {
            return Err(RaccoonOAuthError::RefreshTokenInvalid);
        }
        let data = parse_envelope_data(status, &body)?.unwrap_or(Value::Null);
        let access_token = json_string(&data, "access_token").unwrap_or_default();
        if access_token.is_empty() {
            return Err(RaccoonOAuthError::TokenFetchFailed(
                "小浣熊续期响应缺少 access_token，旧凭证未被覆盖".to_string(),
            ));
        }
        Ok(ExchangedTokens {
            access_token,
            refresh_token: json_string(&data, "refresh_token").unwrap_or_default(),
            expires_at: normalize_expires_at(data.get("expires_at")),
            uid_hint: json_string(&data, "user_id")
                .or_else(|| json_string(&data, "uid"))
                .unwrap_or_default(),
        })
    }

    async fn get_refresh_lock(&self, account_id: &str) -> Arc<Mutex<()>> {
        if let Some(lock) = self.refresh_locks.read().await.get(account_id).cloned() {
            return lock;
        }
        let mut locks = self.refresh_locks.write().await;
        locks
            .entry(account_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn replace_account(&self, data: RaccoonAccountData) -> Result<(), RaccoonOAuthError> {
        let _guard = self.mutation_lock.lock().await;
        let mut accounts = self.accounts.read().await.clone();
        if !accounts.contains_key(&data.account_id) {
            return Err(RaccoonOAuthError::AccountNotFound(data.account_id));
        }
        accounts.insert(data.account_id.clone(), data);
        let default_account_id = self.default_account_id.read().await.clone();
        self.persist_and_commit(accounts, default_account_id).await
    }

    // ---- 账号管理 ----

    pub async fn list_accounts(&self) -> Vec<RaccoonAccountInfo> {
        let accounts = self.accounts.read().await;
        let default_id = self.default_account_id.read().await.clone();
        let mut infos: Vec<RaccoonAccountInfo> = accounts
            .values()
            .map(|data| build_account_info(data, default_id.as_deref()))
            .collect();
        infos.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then(a.authenticated_at.cmp(&b.authenticated_at))
                .then(a.id.cmp(&b.id))
        });
        infos
    }

    pub async fn get_status(&self) -> RaccoonAuthStatus {
        let accounts = self.list_accounts().await;
        let default_account_id = self.resolve_default_account_id().await;
        let authenticated = accounts.iter().any(|account| !account.requires_reauth);
        RaccoonAuthStatus {
            accounts,
            default_account_id,
            authenticated,
        }
    }

    pub async fn default_account_id(&self) -> Option<String> {
        self.resolve_default_account_id().await
    }

    async fn resolve_default_account_id(&self) -> Option<String> {
        self.resolve_account_id(None).await
    }

    /// 指定 ID > 默认 ID > 第一个可用（非待重登）账号。显式指定了不可用 ID 时不悄悄换号，返回 None。
    pub async fn resolve_account_id(&self, requested: Option<&str>) -> Option<String> {
        let accounts = self.accounts.read().await;
        if let Some(id) = requested.map(str::trim).filter(|s| !s.is_empty()) {
            return accounts
                .get(id)
                .filter(|data| !data.requires_reauth)
                .map(|_| id.to_string());
        }
        let default_id = self.default_account_id.read().await.clone();
        if let Some(id) = default_id {
            if accounts.get(&id).is_some_and(|data| !data.requires_reauth) {
                return Some(id);
            }
        }
        let mut fallback: Vec<&RaccoonAccountData> = accounts
            .values()
            .filter(|data| !data.requires_reauth)
            .collect();
        fallback.sort_by(|a, b| a.account_id.cmp(&b.account_id));
        fallback.first().map(|data| data.account_id.clone())
    }

    pub async fn set_default_account(&self, account_id: &str) -> Result<(), RaccoonOAuthError> {
        let _guard = self.mutation_lock.lock().await;
        {
            let accounts = self.accounts.read().await;
            let Some(account) = accounts.get(account_id) else {
                return Err(RaccoonOAuthError::AccountNotFound(account_id.to_string()));
            };
            if account.requires_reauth {
                return Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()));
            }
        }
        let accounts = self.accounts.read().await.clone();
        self.persist_and_commit(accounts, Some(account_id.to_string()))
            .await
    }

    pub async fn remove_account(&self, account_id: &str) -> Result<(), RaccoonOAuthError> {
        let _guard = self.mutation_lock.lock().await;
        let mut accounts = self.accounts.read().await.clone();
        if accounts.remove(account_id).is_none() {
            return Err(RaccoonOAuthError::AccountNotFound(account_id.to_string()));
        }
        let current_default = self.default_account_id.read().await.clone();
        let default_account_id = match current_default {
            Some(id) if accounts.contains_key(&id) => Some(id),
            _ => {
                let mut keys: Vec<String> = accounts.keys().cloned().collect();
                keys.sort();
                keys.into_iter().next()
            }
        };
        self.persist_and_commit(accounts, default_account_id)
            .await?;
        self.refresh_locks.write().await.remove(account_id);
        Ok(())
    }

    pub async fn clear_auth(&self) -> Result<(), RaccoonOAuthError> {
        let _guard = self.mutation_lock.lock().await;
        self.persist_and_commit(HashMap::new(), None).await?;
        self.refresh_locks.write().await.clear();
        Ok(())
    }

    // ---- 账号资料 / 积分 / 奖励 / 模型目录 ----

    async fn fetch_user_profile(
        &self,
        access_token: &str,
    ) -> Result<UserProfile, RaccoonOAuthError> {
        let url = format!(
            "{}/user_info",
            self.endpoints.auth_base.trim_end_matches('/')
        );
        let response = api_client()
            .get(&url)
            .timeout(std::time::Duration::from_secs(API_TIMEOUT_SECS))
            .headers(api_headers(access_token)?)
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = read_limited_body(response).await?;
        if status == 401 || status == 403 {
            return Err(RaccoonOAuthError::RefreshTokenInvalid);
        }
        let data = parse_envelope_data(status, &body)?.unwrap_or(Value::Null);
        Ok(UserProfile {
            uid: json_string(&data, "id")
                .or_else(|| json_string(&data, "uid"))
                .or_else(|| json_string(&data, "user_id"))
                .unwrap_or_default(),
            nickname: json_string(&data, "name")
                .or_else(|| json_string(&data, "nickname"))
                .unwrap_or_default(),
            office_identity: json_string(&data, "office_identity").unwrap_or_default(),
            avatar_url: json_string(&data, "avatar").or_else(|| json_string(&data, "avatar_url")),
        })
    }

    pub async fn fetch_balance_for_account(
        &self,
        account_id: Option<&str>,
    ) -> Result<RaccoonQuotaSnapshot, RaccoonOAuthError> {
        let queried_at = chrono::Utc::now().timestamp_millis();
        let Some(id) = self.resolve_account_id(account_id).await else {
            return Err(if account_id.is_some() {
                RaccoonOAuthError::AccountNotFound(account_id.unwrap_or_default().to_string())
            } else {
                RaccoonOAuthError::AccountNotFound("default".to_string())
            });
        };
        let token = match self.get_valid_token_for_account(&id).await {
            Ok(token) => token,
            Err(error) => {
                if error.is_transient() {
                    return Err(error);
                }
                let requires_reauth = matches!(
                    error,
                    RaccoonOAuthError::ReauthRequired(_) | RaccoonOAuthError::RefreshTokenInvalid
                );
                return Ok(RaccoonQuotaSnapshot {
                    success: false,
                    available_points: None,
                    requires_reauth,
                    error: Some(error.to_string()),
                    queried_at,
                });
            }
        };

        match self.query_balance_with_token(&token).await {
            Ok(points) => Ok(RaccoonQuotaSnapshot {
                success: true,
                available_points: Some(points),
                requires_reauth: false,
                error: None,
                queried_at,
            }),
            Err(RaccoonOAuthError::RefreshTokenInvalid) => {
                // 上游可能提前吊销了 access_token：强制刷新一次后重试，仍失败再提示重新登录。
                match self.force_refresh_token_for_account(&id).await {
                    Ok(fresh_token) => match self.query_balance_with_token(&fresh_token).await {
                        Ok(points) => Ok(RaccoonQuotaSnapshot {
                            success: true,
                            available_points: Some(points),
                            requires_reauth: false,
                            error: None,
                            queried_at,
                        }),
                        Err(error) if error.is_transient() => Err(error),
                        Err(error) => Ok(RaccoonQuotaSnapshot {
                            success: false,
                            available_points: None,
                            requires_reauth: matches!(
                                error,
                                RaccoonOAuthError::RefreshTokenInvalid
                            ),
                            error: Some(error.to_string()),
                            queried_at,
                        }),
                    },
                    Err(RaccoonOAuthError::RefreshTokenInvalid) => {
                        self.mark_reauth(&id).await?;
                        Ok(RaccoonQuotaSnapshot {
                            success: false,
                            available_points: None,
                            requires_reauth: true,
                            error: Some("登录凭据已失效，请重新登录".to_string()),
                            queried_at,
                        })
                    }
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    async fn query_balance_with_token(&self, token: &str) -> Result<i64, RaccoonOAuthError> {
        let url = format!(
            "{}/balance",
            self.endpoints.points_base.trim_end_matches('/')
        );
        let response = api_client()
            .get(&url)
            .timeout(std::time::Duration::from_secs(API_TIMEOUT_SECS))
            .headers(api_headers(token)?)
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = read_limited_body(response).await?;
        if status == 401 || status == 403 {
            return Err(RaccoonOAuthError::RefreshTokenInvalid);
        }
        let data = parse_envelope_data(status, &body)?.unwrap_or(Value::Null);
        Ok(data
            .get("available_points")
            .and_then(value_as_i64)
            .unwrap_or(0))
    }

    async fn mark_reauth(&self, account_id: &str) -> Result<(), RaccoonOAuthError> {
        let account = self.accounts.read().await.get(account_id).cloned();
        if let Some(mut data) = account {
            data.requires_reauth = true;
            self.replace_account(data).await?;
        }
        Ok(())
    }

    pub async fn claim_login_reward(
        &self,
        account_id: Option<&str>,
    ) -> Result<RaccoonGrantResult, RaccoonOAuthError> {
        let id = self.resolve_account_id(account_id).await.ok_or_else(|| {
            RaccoonOAuthError::AccountNotFound(account_id.unwrap_or("default").to_string())
        })?;
        let token = self.get_valid_token_for_account(&id).await?;
        let office_identity = self
            .accounts
            .read()
            .await
            .get(&id)
            .map(|data| data.office_identity.clone())
            .unwrap_or_default();

        let url = format!(
            "{}/api/web/desktop/v1/login/points/grant",
            self.endpoints.origin.trim_end_matches('/')
        );
        // 官方桌面端发的是无 body 的 POST
        let response = api_client()
            .post(&url)
            .timeout(std::time::Duration::from_secs(API_TIMEOUT_SECS))
            .headers(grant_headers(&token, &office_identity)?)
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = read_limited_body(response).await?;
        if status == 401 || status == 403 {
            return Err(RaccoonOAuthError::RefreshTokenInvalid);
        }
        let data = parse_envelope_data(status, &body)?.unwrap_or(Value::Null);
        let granted = data
            .get("granted")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let points = data
            .get("popup")
            .and_then(|popup| popup.get("points"))
            .and_then(value_as_i64)
            .unwrap_or(0);

        if !granted {
            return Ok(RaccoonGrantResult {
                granted: false,
                already: true,
                points: 0,
                message: "该账号已领取过桌面端登录奖励（每号一次）；每日积分由服务端自动发放"
                    .to_string(),
            });
        }
        Ok(RaccoonGrantResult {
            granted: true,
            already: false,
            points,
            message: if points > 0 {
                format!("登录奖励领取成功，+{points} 积分（一次性）")
            } else {
                "登录奖励领取成功（一次性）".to_string()
            },
        })
    }

    pub async fn fetch_models(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<RaccoonModelInfo>, RaccoonOAuthError> {
        let id = self.resolve_account_id(account_id).await.ok_or_else(|| {
            RaccoonOAuthError::AccountNotFound(account_id.unwrap_or("default").to_string())
        })?;
        let token = self.get_valid_token_for_account(&id).await?;
        self.fetch_models_with_token(&token).await
    }

    async fn fetch_models_with_token(
        &self,
        token: &str,
    ) -> Result<Vec<RaccoonModelInfo>, RaccoonOAuthError> {
        let url = format!(
            "{}/model_catalog",
            self.endpoints.llm_base.trim_end_matches('/')
        );
        let response = api_client()
            .get(&url)
            .timeout(std::time::Duration::from_secs(MODELS_TIMEOUT_SECS))
            .headers(api_headers(token)?)
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = read_limited_body(response).await?;
        if status == 401 || status == 403 {
            return Err(RaccoonOAuthError::RefreshTokenInvalid);
        }
        let models = parse_model_catalog(status, &body)?;
        if models.is_empty() {
            return Err(RaccoonOAuthError::TokenFetchFailed(
                "小浣熊模型目录为空".to_string(),
            ));
        }
        Ok(models)
    }

    /// 拉取模型目录；遇到上游 401 时自动强制刷新一次并重试。
    pub async fn fetch_models_with_auto_refresh(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<RaccoonModelInfo>, RaccoonOAuthError> {
        let id = self.resolve_account_id(account_id).await.ok_or_else(|| {
            RaccoonOAuthError::AccountNotFound(account_id.unwrap_or("default").to_string())
        })?;
        match self.fetch_models(Some(&id)).await {
            Ok(models) => Ok(models),
            Err(RaccoonOAuthError::RefreshTokenInvalid) => {
                let fresh = self.force_refresh_token_for_account(&id).await?;
                self.fetch_models_with_token(&fresh).await
            }
            Err(error) => Err(error),
        }
    }

    // ---- 持久化 ----

    fn load_from_disk(&self) -> Result<(), RaccoonOAuthError> {
        let content = match fs::read_to_string(&self.storage_path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(RaccoonOAuthError::IoError(error.to_string())),
        };
        let store: RaccoonOAuthStore = serde_json::from_str(&content)
            .map_err(|error| RaccoonOAuthError::ParseError(error.to_string()))?;
        let default_account_id = match store.default_account_id {
            Some(id) if store.accounts.get(&id).is_some_and(|a| !a.requires_reauth) => Some(id),
            _ => {
                let mut usable: Vec<&RaccoonAccountData> = store
                    .accounts
                    .values()
                    .filter(|a| !a.requires_reauth)
                    .collect();
                usable.sort_by(|a, b| a.account_id.cmp(&b.account_id));
                usable.first().map(|a| a.account_id.clone())
            }
        };
        if let Ok(mut accounts) = self.accounts.try_write() {
            *accounts = store.accounts;
        }
        if let Ok(mut default_id) = self.default_account_id.try_write() {
            *default_id = default_account_id;
        }
        Ok(())
    }

    async fn persist_and_commit(
        &self,
        accounts: HashMap<String, RaccoonAccountData>,
        default_account_id: Option<String>,
    ) -> Result<(), RaccoonOAuthError> {
        let store = RaccoonOAuthStore {
            version: 1,
            accounts: accounts.clone(),
            default_account_id: default_account_id.clone(),
        };
        let content = serde_json::to_string_pretty(&store)
            .map_err(|error| RaccoonOAuthError::ParseError(error.to_string()))?;
        let path = self.storage_path.clone();
        tokio::task::spawn_blocking(move || write_store_atomic(&path, &content))
            .await
            .map_err(|error| RaccoonOAuthError::IoError(error.to_string()))??;

        *self.accounts.write().await = accounts;
        *self.default_account_id.write().await = default_account_id;
        Ok(())
    }
}

// ---- HTTP 辅助 ----

struct ExchangedTokens {
    access_token: String,
    refresh_token: String,
    expires_at: Option<i64>,
    uid_hint: String,
}

struct UserProfile {
    uid: String,
    nickname: String,
    office_identity: String,
    avatar_url: Option<String>,
}

fn api_client() -> reqwest::Client {
    crate::proxy::http_client::get().clone()
}

fn build_authorize_url(
    origin: &str,
    app_name: &str,
    state: &str,
    redirect: &str,
) -> Result<String, RaccoonOAuthError> {
    let base = format!("{}{}", origin.trim_end_matches('/'), AUTHORIZE_PATH);
    let mut url =
        url::Url::parse(&base).map_err(|error| RaccoonOAuthError::ParseError(error.to_string()))?;
    url.query_pairs_mut().extend_pairs([
        ("login_source", "desktop"),
        ("appname", app_name),
        ("state", state),
        ("desktop_callback", "loopback"),
        ("redirect", redirect),
    ]);
    Ok(url.into())
}

fn base_client_header_pairs() -> Vec<(HeaderName, HeaderValue)> {
    vec![
        (
            HeaderName::from_static("x-client-name"),
            HeaderValue::from_static("@raccoon/office-desktop"),
        ),
        (
            HeaderName::from_static("x-client-platform"),
            HeaderValue::from_static("desktop-windows-x64"),
        ),
        (
            HeaderName::from_static("x-client-version"),
            HeaderValue::from_static(DEFAULT_CLIENT_VERSION),
        ),
        (
            HeaderName::from_static("x-client-channel"),
            HeaderValue::from_static("official"),
        ),
    ]
}

fn api_headers(token: &str) -> Result<HeaderMap, RaccoonOAuthError> {
    let mut map = HeaderMap::new();
    map.insert(
        axum::http::header::ACCEPT,
        HeaderValue::from_static("application/json"),
    );
    for (name, value) in base_client_header_pairs() {
        map.insert(name, value);
    }
    if !token.trim().is_empty() {
        let bearer = format!("Bearer {}", token.trim());
        let value = HeaderValue::from_str(&bearer)
            .map_err(|error| RaccoonOAuthError::TokenFetchFailed(error.to_string()))?;
        map.insert(axum::http::header::AUTHORIZATION, value);
    }
    Ok(map)
}

fn grant_headers(token: &str, org_code: &str) -> Result<HeaderMap, RaccoonOAuthError> {
    let mut map = api_headers(token)?;
    map.insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    map.insert(
        HeaderName::from_static("x-org-code"),
        HeaderValue::from_str(org_code.trim())
            .map_err(|error| RaccoonOAuthError::TokenFetchFailed(error.to_string()))?,
    );
    map.insert(
        HeaderName::from_static("x-raccoon-language"),
        HeaderValue::from_static("zh"),
    );
    map.insert(
        HeaderName::from_static("x-client-platform"),
        HeaderValue::from_static(GRANT_CLIENT_PLATFORM),
    );
    map.insert(
        HeaderName::from_static("x-client-version"),
        HeaderValue::from_static(GRANT_CLIENT_VERSION),
    );
    Ok(map)
}

/// 供本地代理转发对话时写入认证与客户端识别头。
pub fn raccoon_chat_headers(token: &str) -> Result<Vec<(HeaderName, HeaderValue)>, ProxyError> {
    let bearer = format!("Bearer {}", token.trim());
    let auth_value = HeaderValue::from_str(&bearer)
        .map_err(|error| ProxyError::AuthError(format!("invalid raccoon token header: {error}")))?;
    let mut headers = vec![(HeaderName::from_static("authorization"), auth_value)];
    headers.extend(base_client_header_pairs());
    Ok(headers)
}

/// 只接受官方深链或本机回环地址的固定回调路径，返回 (code, state)。
fn parse_callback_url(raw: &str) -> Result<(String, String), RaccoonOAuthError> {
    let mut trimmed = raw.trim();
    if let Some((head, _)) = trimmed.split_once(['\r', '\n']) {
        trimmed = head.trim();
    }
    let url = url::Url::parse(trimmed).map_err(|_| {
        RaccoonOAuthError::InvalidCallbackUrl(
            "无法解析回调链接，请粘贴包含 code 和 state 的完整浏览器地址".to_string(),
        )
    })?;

    let deep_link = url.scheme().eq_ignore_ascii_case("office-raccoon")
        && url
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("auth"))
        && url.path() == "/callback";
    let loopback = url.scheme().eq_ignore_ascii_case("http")
        && url.host_str().is_some_and(is_loopback_host)
        && url.path() == CALLBACK_PATH;
    if !deep_link && !loopback {
        return Err(RaccoonOAuthError::InvalidCallbackUrl(
            "回调链接域名或路径不正确（仅支持 http://127.0.0.1:<端口>/auth/callback 或 office-raccoon://auth/callback）"
                .to_string(),
        ));
    }

    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" | "authorization_code" if code.is_none() => {
                code = Some(value.trim().to_string());
            }
            "state" if state.is_none() => {
                state = Some(value.to_string());
            }
            _ => {}
        }
    }
    let code = code.filter(|c| !c.is_empty()).ok_or_else(|| {
        RaccoonOAuthError::InvalidCallbackUrl(
            "回调链接中缺少 code 参数，请确认复制了授权后的完整地址栏链接".to_string(),
        )
    })?;
    Ok((code, state.unwrap_or_default()))
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost")
}

fn parse_callback_query(raw_query: &str, expected_state: &str) -> Result<String, String> {
    let mut values: HashMap<String, String> = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(raw_query.as_bytes()) {
        if values
            .insert(key.into_owned(), value.into_owned())
            .is_some()
        {
            return Err("回调参数重复，请返回 CC Switch 重新发起登录".to_string());
        }
    }
    if values.get("state").map(String::as_str) != Some(expected_state) {
        return Err("state 校验不一致，请返回 CC Switch 重新发起登录".to_string());
    }
    if let Some(error) = values.get("error").filter(|e| !e.is_empty()) {
        let description = values
            .get("error_description")
            .filter(|s| !s.is_empty())
            .map(|s| format!("：{s}"))
            .unwrap_or_default();
        return Err(format!("授权未通过（{error}）{description}"));
    }
    values
        .get("code")
        .or_else(|| values.get("authorization_code"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| "回调缺少 code 参数，请返回 CC Switch 重试".to_string())
}

async fn handle_loopback_callback(
    AxumState(ctx): AxumState<CallbackContext>,
    RawQuery(query): RawQuery,
) -> axum::response::Response {
    let result = parse_callback_query(query.as_deref().unwrap_or_default(), &ctx.expected_state);
    let ok = result.is_ok();
    if let Ok(mut slot) = ctx.slot.lock() {
        if slot.is_none() {
            *slot = Some(result);
        }
    }
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let title = if ok {
        "授权成功"
    } else {
        "授权未完成"
    };
    let detail = if ok {
        "CC Switch 正在完成小浣熊账号登录，本页面可以关闭了。"
    } else {
        "请返回 CC Switch 查看失败原因，或改用下方「粘贴回调链接」手动提交。"
    };
    let body = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>{title} - 小浣熊</title>\
        <style>body{{font-family:system-ui,-apple-system,\"Microsoft YaHei\",sans-serif;display:flex;min-height:100vh;align-items:center;justify-content:center;margin:0;background:#f8fafc;color:#0f172a}}\
        main{{background:#fff;padding:40px 48px;border-radius:16px;box-shadow:0 8px 30px rgba(15,23,42,.08);text-align:center}}h1{{font-size:22px;margin:0 0 12px}}p{{color:#475569;margin:0}}</style></head>\
        <body><main><h1>{title}</h1><p>{detail}</p></main></body></html>"
    );
    (status, Html(body)).into_response()
}

fn parse_envelope_data(status: u16, body: &[u8]) -> Result<Option<Value>, RaccoonOAuthError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| {
        let preview: String = String::from_utf8_lossy(body).chars().take(200).collect();
        RaccoonOAuthError::TokenFetchFailed(format!(
            "小浣熊接口返回非 JSON 响应（HTTP {status}）：{preview}"
        ))
    })?;
    let code = value.get("code").and_then(value_as_i64);
    let message = ["message", "msg", "details"]
        .iter()
        .filter_map(|key| value.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(ToString::to_string);

    if let Some(code) = code.filter(|c| *c != 0) {
        if code == ERR_CODE_AUTH_CODE_EXPIRED
            || message
                .as_deref()
                .is_some_and(|m| m.contains("authorization_code_not_found"))
        {
            return Err(RaccoonOAuthError::InvalidGrant(
                "授权码已失效或不存在，请重新发起登录".to_string(),
            ));
        }
        if code == ERR_CODE_AUTH_VERIFY_FAILED {
            return Err(RaccoonOAuthError::RefreshTokenInvalid);
        }
        let msg = message.unwrap_or_else(|| format!("上游业务错误（code={code}）"));
        return Err(RaccoonOAuthError::TokenFetchFailed(format!(
            "{msg}（code={code}）"
        )));
    }

    if !(200..300).contains(&status) {
        return Err(RaccoonOAuthError::TokenFetchFailed(
            message.unwrap_or_else(|| format!("HTTP {status}")),
        ));
    }

    Ok(value.get("data").filter(|v| !v.is_null()).cloned())
}

async fn read_limited_body(response: reqwest::Response) -> Result<Vec<u8>, RaccoonOAuthError> {
    let mut out = Vec::new();
    let bytes = response.bytes().await?;
    if bytes.len() > MAX_API_BODY_BYTES {
        return Err(RaccoonOAuthError::ParseError(
            "响应体过大，已拒绝读取".to_string(),
        ));
    }
    out.extend_from_slice(&bytes);
    Ok(out)
}

fn json_string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn value_as_i64(value: &Value) -> Option<i64> {
    if let Some(n) = value.as_i64() {
        return Some(n);
    }
    if let Some(f) = value.as_f64() {
        return Some(f.round() as i64);
    }
    if let Some(s) = value.as_str() {
        let s = s.trim();
        if let Ok(n) = s.parse::<i64>() {
            return Some(n);
        }
        if let Ok(f) = s.parse::<f64>() {
            return Some(f.round() as i64);
        }
    }
    None
}

/// 上游 expires_at 可能是毫秒或秒，统一归一成 Unix 秒。
fn normalize_expires_at(value: Option<&Value>) -> Option<i64> {
    let raw = value.and_then(value_as_i64).filter(|v| *v > 0)?;
    let secs = if raw >= 100_000_000_000 {
        raw / 1000
    } else {
        raw
    };
    (secs > 0).then_some(secs)
}

fn merge_token_expiry(api_expires_at: Option<i64>, access_token: &str) -> i64 {
    let jwt_exp = jwt_exp(access_token);
    match (
        api_expires_at.filter(|v| *v > 0),
        jwt_exp.filter(|v| *v > 0),
    ) {
        // 两者都有时取更早的那个，防止 session 时间与 JWT exp 不一致导致带过期票请求
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => now_secs() + DEFAULT_TOKEN_LIFETIME_SECS,
    }
}

fn effective_expires_at(account: &RaccoonAccountData) -> i64 {
    match jwt_exp(&account.access_token).filter(|v| *v > 0) {
        Some(jwt_exp) if account.expires_at > 0 => account.expires_at.min(jwt_exp),
        Some(jwt_exp) => jwt_exp,
        None => account.expires_at,
    }
}

fn jwt_exp(token: &str) -> Option<i64> {
    jwt_claims(token)?.get("exp")?.as_i64()
}

fn jwt_claims(token: &str) -> Option<Value> {
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    if parts.next().is_none() || parts.next().is_some() {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok().or_else(|| {
        base64::engine::general_purpose::URL_SAFE
            .decode(payload)
            .ok()
    })?;
    serde_json::from_slice(&bytes).ok()
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn short_sha256_hex(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(input.as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

fn build_account_info(
    data: &RaccoonAccountData,
    default_account_id: Option<&str>,
) -> RaccoonAccountInfo {
    RaccoonAccountInfo {
        id: data.account_id.clone(),
        login: if data.login.is_empty() {
            format!("小浣熊 ({})", data.uid)
        } else {
            data.login.clone()
        },
        avatar_url: data.avatar_url.clone(),
        authenticated_at: data.authenticated_at,
        is_default: default_account_id == Some(data.account_id.as_str()),
        requires_reauth: data.requires_reauth,
    }
}

fn write_store_atomic(path: &Path, content: &str) -> Result<(), RaccoonOAuthError> {
    let parent = path
        .parent()
        .ok_or_else(|| RaccoonOAuthError::IoError("无效的存储路径".to_string()))?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .ok_or_else(|| RaccoonOAuthError::IoError("无效的存储文件名".to_string()))?
        .to_string_lossy();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary_path = parent.join(format!("{file_name}.tmp.{nonce}"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let result = (|| -> Result<(), std::io::Error> {
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&temporary_path)?;
            file.write_all(content.as_bytes())?;
            file.flush()?;
            fs::rename(&temporary_path, path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary_path);
        }
        result?;
    }

    #[cfg(not(unix))]
    {
        let result = (|| -> Result<(), std::io::Error> {
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary_path)?;
            file.write_all(content.as_bytes())?;
            file.flush()?;
            if path.exists() {
                fs::remove_file(path)?;
            }
            fs::rename(&temporary_path, path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary_path);
        }
        result?;
    }
    Ok(())
}

// ---- 模型目录解析 ----

fn parse_model_catalog(
    status: u16,
    body: &[u8],
) -> Result<Vec<RaccoonModelInfo>, RaccoonOAuthError> {
    let root: Value = serde_json::from_slice(body).map_err(|_| {
        RaccoonOAuthError::TokenFetchFailed(format!("小浣熊模型目录不是合法 JSON（HTTP {status}）"))
    })?;
    if let Some(code) = root.get("code").and_then(value_as_i64).filter(|c| *c != 0) {
        return Err(RaccoonOAuthError::TokenFetchFailed(format!(
            "小浣熊模型目录错误（code={code}）"
        )));
    }
    if !(200..300).contains(&status) {
        return Err(RaccoonOAuthError::TokenFetchFailed(format!(
            "小浣熊模型目录请求失败（HTTP {status}）"
        )));
    }

    let data = root.get("data").filter(|v| !v.is_null()).unwrap_or(&root);
    let mut entries: Vec<&Value> = Vec::new();
    if let Some(categories) = data.get("categories").and_then(Value::as_array) {
        for category in categories {
            if let Some(models) = category.get("models").and_then(Value::as_array) {
                entries.extend(models.iter());
            }
        }
    }
    if entries.is_empty() {
        if let Some(models) = data.get("models").and_then(Value::as_array) {
            entries.extend(models.iter());
        }
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in entries {
        if entry.get("visible").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let Some(id) = json_string(entry, "name").or_else(|| json_string(entry, "model_name"))
        else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let display_name = json_string(entry, "display_name")
            .or_else(|| json_string(entry, "description").filter(|s| s.chars().count() <= 64))
            .unwrap_or_else(|| id.clone());
        let params = entry.get("params");
        let context_window = entry
            .get("context_window")
            .and_then(value_as_i64)
            .or_else(|| {
                params
                    .and_then(|p| p.get("context_window"))
                    .and_then(value_as_i64)
            })
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_CONTEXT_WINDOW);
        let max_tokens = entry
            .get("max_tokens")
            .and_then(value_as_i64)
            .or_else(|| {
                params
                    .and_then(|p| p.get("max_tokens"))
                    .and_then(value_as_i64)
            })
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS);
        let billing_multiplier = entry
            .get("billing_effective_multiplier")
            .and_then(value_as_text)
            .or_else(|| entry.get("billing_multiplier").and_then(value_as_text))
            .or_else(|| {
                params
                    .and_then(|p| p.get("billing_multiplier"))
                    .and_then(value_as_text)
            });
        let tags: Vec<String> = entry
            .get("tags")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let supports_images = tags
            .iter()
            .any(|t| matches!(t.as_str(), "vision" | "image" | "image-understanding"));
        let supports_tools = entry
            .get("support_tools")
            .or_else(|| entry.get("supports_tools"))
            .and_then(Value::as_bool)
            .unwrap_or(true);

        out.push(RaccoonModelInfo {
            id,
            name: display_name,
            context_window,
            max_tokens,
            supports_images,
            supports_tools,
            billing_multiplier,
        });
    }
    Ok(out)
}

fn value_as_text(value: &Value) -> Option<String> {
    if let Some(s) = value.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    if value.is_number() {
        return Some(value.to_string());
    }
    None
}

/// 小浣熊对话网关接收标准 OpenAI Chat 请求体（参考实现为纯透传）。
/// 去掉 CC Switch 通用转换层可能补的推理开关/档位与缓存路由字段，统一使用 max_tokens。
pub fn sanitize_raccoon_chat_request(body: &mut Value) {
    if let Some(obj) = body.as_object_mut() {
        for key in [
            "reasoning_effort",
            "reasoning",
            "thinking",
            "enable_thinking",
            "reasoning_split",
            "prompt_cache_key",
        ] {
            obj.remove(key);
        }
        if let Some(max_completion) = obj.remove("max_completion_tokens") {
            if !obj.contains_key("max_tokens") {
                obj.insert("max_tokens".to_string(), max_completion);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_url_accepts_only_official_shapes() {
        let (code, state) = parse_callback_url(
            "  http://127.0.0.1:37913/auth/callback?code=abc%20123&state=st1\r\nignored",
        )
        .unwrap();
        assert_eq!(code, "abc 123");
        assert_eq!(state, "st1");

        let (code, state) =
            parse_callback_url("office-raccoon://auth/callback?authorization_code=c2&state=st2")
                .unwrap();
        assert_eq!(code, "c2");
        assert_eq!(state, "st2");

        let (code, _) =
            parse_callback_url("http://localhost:5555/auth/callback?code=c3&state=s").unwrap();
        assert_eq!(code, "c3");

        for bad in [
            "http://evil.com/auth/callback?code=x&state=s",
            "https://127.0.0.1/auth/callback?code=x&state=s",
            "http://127.0.0.1:37913/other/callback?code=x&state=s",
            "office-raccoon://auth/callback@evil.com?code=x&state=s",
            "office-raccoon://evil.com/callback?code=x&state=s",
            "http://127.0.0.1:37913/auth/callback?state=s",
            "not a url",
        ] {
            assert!(parse_callback_url(bad).is_err(), "should reject: {bad}");
        }
    }

    #[test]
    fn authorize_url_has_official_query_parameters() {
        let url = build_authorize_url(
            "https://xiaohuanxiong.com",
            "办公小浣熊客户端",
            "abcd",
            "http://127.0.0.1:37913/auth/callback",
        )
        .unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        assert_eq!(parsed.path(), "/code/authorize");
        let q: HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(q.get("login_source").map(String::as_str), Some("desktop"));
        assert_eq!(
            q.get("appname").map(String::as_str),
            Some("办公小浣熊客户端")
        );
        assert_eq!(q.get("state").map(String::as_str), Some("abcd"));
        assert_eq!(
            q.get("desktop_callback").map(String::as_str),
            Some("loopback")
        );
        assert_eq!(
            q.get("redirect").map(String::as_str),
            Some("http://127.0.0.1:37913/auth/callback")
        );
    }

    #[test]
    fn headers_match_client_contract() {
        let headers = raccoon_chat_headers("tok").unwrap();
        let map: HashMap<_, _> = headers.into_iter().collect();
        assert_eq!(
            map.get(&HeaderName::from_static("authorization")).unwrap(),
            "Bearer tok"
        );
        assert_eq!(
            map.get(&HeaderName::from_static("x-client-name")).unwrap(),
            "@raccoon/office-desktop"
        );
        assert_eq!(
            map.get(&HeaderName::from_static("x-client-platform"))
                .unwrap(),
            "desktop-windows-x64"
        );
        assert_eq!(
            map.get(&HeaderName::from_static("x-client-version"))
                .unwrap(),
            "v1.3.7"
        );
        assert_eq!(
            map.get(&HeaderName::from_static("x-client-channel"))
                .unwrap(),
            "official"
        );

        let grant = grant_headers("tok", "").unwrap();
        assert!(grant.contains_key("x-org-code"));
        assert_eq!(grant.get("x-org-code").unwrap(), "");
        assert_eq!(grant.get("x-client-platform").unwrap(), "desktop-windows");
        assert_eq!(grant.get("x-raccoon-language").unwrap(), "zh");
    }

    fn make_jwt(exp: i64) -> String {
        let payload = URL_SAFE_NO_PAD.encode(json!({ "exp": exp }).to_string());
        format!("h.{payload}.sig")
    }

    #[test]
    fn expires_at_normalizes_ms_and_cross_checks_jwt() {
        let ms = (now_secs() + 3600) * 1000;
        assert_eq!(
            normalize_expires_at(Some(&json!(ms))),
            Some(now_secs() + 3600)
        );
        assert_eq!(
            normalize_expires_at(Some(&json!("1800000000"))),
            Some(1_800_000_000)
        );
        let jwt_exp = now_secs() + 1800;
        let token = make_jwt(jwt_exp);
        assert_eq!(
            merge_token_expiry(Some(now_secs() + 86_400), &token),
            jwt_exp
        );
    }

    #[test]
    fn model_catalog_parses_envelope_and_fields() {
        let body = json!({
            "code": 0,
            "data": {
                "categories": [
                    {
                        "models": [
                            {
                                "name": "m-a",
                                "model_name": "ignored-wire",
                                "display_name": "模型 A",
                                "visible": true,
                                "context_window": "1000000",
                                "max_tokens": 32000,
                                "tags": ["Vision"],
                                "billing_multiplier": "0.5",
                                "billing_effective_multiplier": "0.25"
                            },
                            {
                                "model_name": "m-hidden",
                                "visible": false
                            },
                            {
                                "name": "m-b",
                                "description": "B-Codename",
                                "params": { "context_window": 200000, "max_tokens": "8000", "billing_multiplier": 0.1 }
                            }
                        ]
                    }
                ]
            }
        })
        .to_string();
        let models = parse_model_catalog(200, body.as_bytes()).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "m-a");
        assert_eq!(models[0].name, "模型 A");
        assert_eq!(models[0].context_window, 1_000_000);
        assert_eq!(models[0].max_tokens, 32_000);
        assert!(models[0].supports_images);
        assert_eq!(models[0].billing_multiplier.as_deref(), Some("0.25"));
        assert_eq!(models[1].id, "m-b");
        assert_eq!(models[1].name, "B-Codename");
        assert_eq!(models[1].context_window, 200_000);
        assert_eq!(models[1].max_tokens, 8_000);
        assert_eq!(models[1].billing_multiplier.as_deref(), Some("0.1"));
    }

    #[test]
    fn sanitize_raccoon_body_strips_reasoning_and_unifies_max_tokens() {
        let mut body = json!({
            "model": "raccoon-8c4485",
            "max_completion_tokens": 4096,
            "reasoning_effort": "high",
            "thinking": { "type": "enabled" },
            "prompt_cache_key": "abc",
            "messages": []
        });
        sanitize_raccoon_chat_request(&mut body);
        assert_eq!(body.get("max_tokens").and_then(Value::as_i64), Some(4096));
        assert!(body.get("max_completion_tokens").is_none());
        assert!(body.get("reasoning_effort").is_none());
        assert!(body.get("thinking").is_none());
        assert!(body.get("prompt_cache_key").is_none());
        assert!(body.get("messages").is_some());
    }
}
