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
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex as StdMutex,
    },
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
    target_account_id: Option<String>,
    cancelled: AtomicBool,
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
        self.start_login_for_target(None).await
    }

    pub async fn start_login_for_target(
        &self,
        target_account_id: Option<String>,
    ) -> Result<StartRaccoonLogin, RaccoonOAuthError> {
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
            target_account_id: target_account_id
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty()),
            cancelled: AtomicBool::new(false),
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
        if session.cancelled.load(Ordering::SeqCst) {
            return Err(RaccoonOAuthError::LoginSessionNotFound);
        }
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
                let account = self
                    .complete_login_tokens(flow_id, &session, exchanged)
                    .await?;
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
        if session.cancelled.load(Ordering::SeqCst) {
            return Err(RaccoonOAuthError::LoginSessionNotFound);
        }
        if let Some(info) = self.completed_info(&session).await {
            return Ok(info);
        }

        let exchanged = self.exchange_code(&code).await?;
        let account = self
            .complete_login_tokens(flow_id, &session, exchanged)
            .await?;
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
        // 与 complete_login_tokens 的最终提交共用 mutation_lock，保证取消返回后不再写入账号。
        let _mutation_guard = self.mutation_lock.lock().await;
        let session = self.pending.lock().await.remove(flow_id);
        match session {
            Some(session) => {
                session.cancelled.store(true, Ordering::SeqCst);
                session.stop_listener();
                true
            }
            None => false,
        }
    }

    async fn remove_pending(&self, flow_id: &str) {
        let session = self.pending.lock().await.remove(flow_id);
        if let Some(session) = session {
            session.cancelled.store(true, Ordering::SeqCst);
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
        flow_id: &str,
        session: &Arc<PendingLogin>,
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

        if let Some(expected) = session.target_account_id.as_deref() {
            if uid != expected {
                return Err(RaccoonOAuthError::InvalidGrant(format!(
                    "本次授权登录的账号与需要重新认证的账号不一致（期望账号 {expected}），未写入任何账号；请切换回原账号后重新授权"
                )));
            }
        }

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

        // 与 cancel_login / clear_auth 共用 mutation_lock 决定先后：
        // 取消或登出先拿锁则这里直接中止；提交先拿锁落盘则随后取消/登出负责清掉该账号。
        let _guard = self.mutation_lock.lock().await;
        {
            let pending = self.pending.lock().await;
            let still_active = pending
                .get(flow_id)
                .is_some_and(|current| Arc::ptr_eq(current, session));
            if session.cancelled.load(Ordering::SeqCst)
                || !still_active
                || session.is_expired(chrono::Utc::now().timestamp_millis())
            {
                return Err(RaccoonOAuthError::LoginSessionNotFound);
            }
        }

        let mut accounts = self.accounts.read().await.clone();
        accounts.insert(data.account_id.clone(), data.clone());
        let current_default = self.default_account_id.read().await.clone();
        let default_account_id = match current_default {
            Some(id) if accounts.contains_key(&id) => Some(id),
            _ => Some(data.account_id.clone()),
        };
        self.persist_and_commit(accounts, default_account_id)
            .await?;
        Ok(data)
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
            self.mark_reauth_if_refresh_token_matches(account_id, &account.refresh_token)
                .await?;
            return Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()));
        }

        let expected_refresh_token = account.refresh_token.clone();
        match self.refresh_upstream(&account).await {
            Ok(tokens) => {
                self.commit_refreshed_tokens(account_id, &expected_refresh_token, tokens)
                    .await
            }
            Err(RaccoonOAuthError::RefreshTokenInvalid) => {
                self.handle_invalid_refresh(account_id, &expected_refresh_token)
                    .await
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
        self.force_refresh_locked(account_id, account).await
    }

    /// 对话请求收到上游 401 时调用：若并发请求已经把被拒的 access_token 换掉了，
    /// 直接复用新 token 避免重复刷新；否则在 refresh_lock 下强制刷新一次。
    pub async fn refresh_after_upstream_401(
        &self,
        account_id: &str,
        rejected_access_token: &str,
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
        if !account.requires_reauth
            && !account.access_token.trim().is_empty()
            && account.access_token != rejected_access_token
        {
            return Ok(account.access_token);
        }
        self.force_refresh_locked(account_id, account).await
    }

    /// 调用方必须持有该账号的 refresh_lock。
    async fn force_refresh_locked(
        &self,
        account_id: &str,
        account: RaccoonAccountData,
    ) -> Result<String, RaccoonOAuthError> {
        if account.requires_reauth || account.refresh_token.trim().is_empty() {
            return Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()));
        }
        let expected_refresh_token = account.refresh_token.clone();
        match self.refresh_upstream(&account).await {
            Ok(tokens) => {
                self.commit_refreshed_tokens(account_id, &expected_refresh_token, tokens)
                    .await
            }
            Err(RaccoonOAuthError::RefreshTokenInvalid) => {
                self.handle_invalid_refresh(account_id, &expected_refresh_token)
                    .await
            }
            Err(error) => Err(error),
        }
    }

    /// 在 mutation_lock 下提交刷新结果，仅当 refresh_token 仍是发起刷新时使用的那个才覆盖，
    /// 避免覆盖并发重新登录写入的新凭证。若 refresh_token 已变，直接返回当前有效的新 access_token。
    async fn commit_refreshed_tokens(
        &self,
        account_id: &str,
        expected_refresh_token: &str,
        tokens: ExchangedTokens,
    ) -> Result<String, RaccoonOAuthError> {
        let _guard = self.mutation_lock.lock().await;
        let current = self
            .accounts
            .read()
            .await
            .get(account_id)
            .cloned()
            .ok_or_else(|| RaccoonOAuthError::AccountNotFound(account_id.to_string()))?;
        if current.refresh_token != expected_refresh_token {
            if !current.requires_reauth && !current.access_token.trim().is_empty() {
                return Ok(current.access_token);
            }
            return Err(RaccoonOAuthError::TokenFetchFailed(
                "账号认证状态已变化，请重试请求".to_string(),
            ));
        }
        if current.requires_reauth {
            return Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()));
        }

        let mut updated = current;
        updated.access_token = tokens.access_token.clone();
        if !tokens.refresh_token.trim().is_empty() {
            updated.refresh_token = tokens.refresh_token;
        }
        updated.expires_at = merge_token_expiry(tokens.expires_at, &updated.access_token);
        updated.requires_reauth = false;

        let mut accounts = self.accounts.read().await.clone();
        accounts.insert(account_id.to_string(), updated);
        let default_account_id = self.default_account_id.read().await.clone();
        self.persist_and_commit(accounts, default_account_id)
            .await?;
        Ok(tokens.access_token)
    }

    /// 仅当 refresh_token 未变时把账号标为 requires_reauth 并落盘；返回是否已处于待重登状态。
    async fn mark_reauth_if_refresh_token_matches(
        &self,
        account_id: &str,
        expected_refresh_token: &str,
    ) -> Result<bool, RaccoonOAuthError> {
        let _guard = self.mutation_lock.lock().await;
        let Some(current) = self.accounts.read().await.get(account_id).cloned() else {
            return Ok(false);
        };
        if current.refresh_token != expected_refresh_token {
            return Ok(false);
        }
        if !current.requires_reauth {
            let mut updated = current;
            updated.requires_reauth = true;
            let mut accounts = self.accounts.read().await.clone();
            accounts.insert(account_id.to_string(), updated);
            let default_account_id = self.default_account_id.read().await.clone();
            self.persist_and_commit(accounts, default_account_id)
                .await?;
        }
        Ok(true)
    }

    /// 上游拒绝 refresh_token 时的统一收尾：仅在凭证未被并发更新时持久化 requires_reauth。
    /// 必须在持有该账号 refresh_lock 时调用，内部不会再重复获取 refresh_lock。
    async fn handle_invalid_refresh(
        &self,
        account_id: &str,
        expected_refresh_token: &str,
    ) -> Result<String, RaccoonOAuthError> {
        if self
            .mark_reauth_if_refresh_token_matches(account_id, expected_refresh_token)
            .await?
        {
            return Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()));
        }
        let current = self
            .accounts
            .read()
            .await
            .get(account_id)
            .cloned()
            .ok_or_else(|| RaccoonOAuthError::AccountNotFound(account_id.to_string()))?;
        if current.requires_reauth {
            return Err(RaccoonOAuthError::ReauthRequired(account_id.to_string()));
        }
        if let Some(token) = self.fresh_token_for(account_id).await {
            return Ok(token);
        }
        Err(RaccoonOAuthError::TokenFetchFailed(
            "账号认证状态已变化，请重试请求".to_string(),
        ))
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

    /// 指定 ID > 默认 ID > 第一个可用（非待重登）账号。显式指定存在的 ID 时保留原 ID（待重登由
    /// 取 token 环节返回 ReauthRequired，便于额度展示重登提示）；显式指定不存在的 ID 时返回 None。
    pub async fn resolve_account_id(&self, requested: Option<&str>) -> Option<String> {
        let accounts = self.accounts.read().await;
        if let Some(id) = requested.map(str::trim).filter(|s| !s.is_empty()) {
            return accounts.contains_key(id).then(|| id.to_string());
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
        let sessions: Vec<Arc<PendingLogin>> = {
            let mut pending = self.pending.lock().await;
            pending.drain().map(|(_, session)| session).collect()
        };
        for session in sessions {
            session.cancelled.store(true, Ordering::SeqCst);
            session.stop_listener();
        }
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
                    Err(RaccoonOAuthError::ReauthRequired(_))
                    | Err(RaccoonOAuthError::RefreshTokenInvalid) => {
                        // force_refresh 已在凭证未变时持久化 requires_reauth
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

/// 只有携带唯一且与本次会话一致的 state 的回调才属于本次登录会话。
fn has_expected_state(raw_query: &str, expected_state: &str) -> bool {
    let mut found = false;
    for (key, value) in url::form_urlencoded::parse(raw_query.as_bytes()) {
        if key == "state" {
            if found || value != expected_state {
                return false;
            }
            found = true;
        }
    }
    found
}

async fn handle_loopback_callback(
    AxumState(ctx): AxumState<CallbackContext>,
    RawQuery(query): RawQuery,
) -> axum::response::Response {
    let raw_query = query.as_deref().unwrap_or("");
    // state 不匹配的请求（本机其他进程或网页误打/伪造）直接拒绝，不写入回调槽位、不打断登录。
    if !has_expected_state(raw_query, &ctx.expected_state) {
        return (
            StatusCode::BAD_REQUEST,
            "OAuth state mismatch; this request does not belong to the pending login.",
        )
            .into_response();
    }
    let result = parse_callback_query(raw_query, &ctx.expected_state);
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
    // stage_write 先关闭临时文件句柄（Unix 在替换前设好 0o600），commit 走 ReplaceFileW/原子 rename，
    // 不再先删目标文件，失败时临时文件也由 StagedWrite::commit 清理。
    crate::config::stage_write(path, content.as_bytes(), Some(0o600), true)
        .and_then(crate::config::StagedWrite::commit)
        .map_err(|error| RaccoonOAuthError::IoError(error.to_string()))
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
        if code == ERR_CODE_AUTH_VERIFY_FAILED {
            return Err(RaccoonOAuthError::RefreshTokenInvalid);
        }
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

    #[test]
    fn expected_state_requires_unique_exact_match() {
        assert!(has_expected_state("code=c&state=s1", "s1"));
        assert!(!has_expected_state("code=c&state=s2", "s1"));
        assert!(!has_expected_state("code=c", "s1"));
        assert!(!has_expected_state("state=s1&state=s1", "s1"));
    }

    #[test]
    fn catalog_auth_code_200003_maps_to_refresh_token_invalid() {
        let body = br#"{"code":200003,"message":"authorization_verify_error"}"#;
        assert!(matches!(
            parse_model_catalog(200, body),
            Err(RaccoonOAuthError::RefreshTokenInvalid)
        ));
        let other = br#"{"code":50001,"message":"boom"}"#;
        assert!(matches!(
            parse_model_catalog(200, other),
            Err(RaccoonOAuthError::TokenFetchFailed(_))
        ));
    }

    #[test]
    fn write_store_atomic_replaces_without_leftover_temp_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("store.json");
        write_store_atomic(&path, "{\"v\":1}").unwrap();
        write_store_atomic(&path, "{\"v\":2}").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"v\":2}");
        let entries: Vec<_> = fs::read_dir(temp.path()).unwrap().collect();
        assert_eq!(entries.len(), 1, "临时文件应已清理");
    }

    struct TestUpstream {
        delay_exchange: AtomicBool,
        exchange_entered: tokio::sync::Notify,
        exchange_release: tokio::sync::Notify,
        delay_refresh: AtomicBool,
        refresh_entered: tokio::sync::Notify,
        refresh_release: tokio::sync::Notify,
    }

    impl TestUpstream {
        fn new() -> Self {
            Self {
                delay_exchange: AtomicBool::new(false),
                exchange_entered: tokio::sync::Notify::new(),
                exchange_release: tokio::sync::Notify::new(),
                delay_refresh: AtomicBool::new(false),
                refresh_entered: tokio::sync::Notify::new(),
                refresh_release: tokio::sync::Notify::new(),
            }
        }
    }

    async fn spawn_test_upstream() -> (
        RaccoonEndpoints,
        Arc<TestUpstream>,
        tokio::task::JoinHandle<()>,
    ) {
        use axum::routing::post;
        let state = Arc::new(TestUpstream::new());
        let app = Router::new()
            .route(
                "/login_with_authorization_code",
                axum::routing::post(
                    |AxumState(st): AxumState<Arc<TestUpstream>>, axum::Json(body): axum::Json<Value>| {
                        let st = st.clone();
                        async move {
                            let code = body
                                .get("authorization_code")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            if st.delay_exchange.load(Ordering::SeqCst) {
                                st.exchange_entered.notify_one();
                                st.exchange_release.notified().await;
                            }
                            let (at, rt, uid) = match code.as_str() {
                                "code-b" => ("at-b", "rt-b", "u-b"),
                                "code-a2" => ("at-a2", "rt-a2", "u-a"),
                                _ => ("at-a", "rt-a", "u-a"),
                            };
                            axum::Json(json!({
                                "code": 0,
                                "data": { "access_token": at, "refresh_token": rt, "user_id": uid }
                            }))
                            .into_response()
                        }
                    },
                ),
            )
            .route(
                "/user_info",
                get(|headers: HeaderMap| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    let uid = if auth == "Bearer at-b" { "u-b" } else { "u-a" };
                    axum::Json(json!({ "code": 0, "data": { "id": uid, "name": uid } }))
                }),
            )
            .route(
                "/refresh",
                post(
                    |AxumState(st): AxumState<Arc<TestUpstream>>, axum::Json(body): axum::Json<Value>| {
                        let st = st.clone();
                        async move {
                            if st.delay_refresh.load(Ordering::SeqCst) {
                                st.refresh_entered.notify_one();
                                st.refresh_release.notified().await;
                            }
                            let rt =
                                body.get("refresh_token").and_then(Value::as_str).unwrap_or("");
                            if rt == "rt-revoked" {
                                return (
                                    StatusCode::UNAUTHORIZED,
                                    axum::Json(json!({ "code": 200003, "message": "unauthorized" })),
                                )
                                    .into_response();
                            }
                            axum::Json(json!({
                                "code": 0,
                                "data": { "access_token": "at-refreshed", "refresh_token": "rt-rotated" }
                            }))
                            .into_response()
                        }
                    },
                ),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (
            RaccoonEndpoints {
                origin: base.clone(),
                llm_base: format!("{base}/llm"),
                auth_base: base.clone(),
                points_base: format!("{base}/points"),
            },
            state,
            handle,
        )
    }

    fn direct_http_client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    fn state_from_auth_url(auth_url: &str) -> String {
        url::Url::parse(auth_url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
    }

    async fn post_loopback_query(redirect_uri: &str, query: &str) -> StatusCode {
        direct_http_client()
            .get(format!("{redirect_uri}?{query}"))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn timeout5<F: std::future::Future>(fut: F) -> F::Output {
        tokio::time::timeout(std::time::Duration::from_secs(5), fut)
            .await
            .expect("操作超时")
    }

    #[tokio::test]
    async fn loopback_mismatched_state_does_not_poison_session() {
        let endpoints = RaccoonEndpoints {
            origin: "http://127.0.0.1:1".into(),
            llm_base: "http://127.0.0.1:1".into(),
            auth_base: "http://127.0.0.1:1".into(),
            points_base: "http://127.0.0.1:1".into(),
        };
        let temp = tempfile::tempdir().unwrap();
        let manager = RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints, 0);
        let started = manager.start_login().await.unwrap();
        let state = state_from_auth_url(&started.auth_url);

        assert_eq!(
            post_loopback_query(&started.redirect_uri, "code=evil-code&state=wrong-state").await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            post_loopback_query(&started.redirect_uri, "code=evil-code").await,
            StatusCode::BAD_REQUEST
        );
        // 乱 state 请求后本轮登录仍在，未被写 slot、未被删除
        assert!(manager
            .poll_for_token(&started.flow_id)
            .await
            .unwrap()
            .is_none());

        // state 匹配的拒绝授权回调仍然结束本轮登录
        assert_eq!(
            post_loopback_query(
                &started.redirect_uri,
                &format!("error=access_denied&state={state}"),
            )
            .await,
            StatusCode::BAD_REQUEST
        );
        assert!(manager.poll_for_token(&started.flow_id).await.is_err());
        manager.cancel_login(&started.flow_id).await;
    }

    #[tokio::test]
    async fn cancel_and_logout_during_exchange_prevent_account_restore() {
        for use_logout in [false, true] {
            let (endpoints, upstream, server) = spawn_test_upstream().await;
            let temp = tempfile::tempdir().unwrap();
            let manager = Arc::new(RaccoonOAuthManager::with_config(
                temp.path().to_path_buf(),
                endpoints.clone(),
                0,
            ));
            upstream.delay_exchange.store(true, Ordering::SeqCst);

            let started = manager.start_login().await.unwrap();
            let state = state_from_auth_url(&started.auth_url);
            assert_eq!(
                post_loopback_query(&started.redirect_uri, &format!("code=code-a&state={state}"))
                    .await,
                StatusCode::OK
            );

            let mgr2 = Arc::clone(&manager);
            let fid = started.flow_id.clone();
            let poll_task = tokio::spawn(async move { mgr2.poll_for_token(&fid).await });
            timeout5(upstream.exchange_entered.notified()).await;

            if use_logout {
                manager.clear_auth().await.unwrap();
            } else {
                assert!(manager.cancel_login(&started.flow_id).await);
            }
            upstream.exchange_release.notify_one();

            let polled = timeout5(poll_task).await.unwrap();
            assert!(
                matches!(polled, Err(RaccoonOAuthError::LoginSessionNotFound)),
                "取消/登出后不得返回登录成功: {polled:?}"
            );
            assert!(manager.list_accounts().await.is_empty());
            let reloaded =
                RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints, 0);
            assert!(reloaded.list_accounts().await.is_empty());
            server.abort();
        }
    }

    #[tokio::test]
    async fn targeted_reauth_rejects_different_account_before_saving() {
        let (endpoints, _upstream, server) = spawn_test_upstream().await;
        let temp = tempfile::tempdir().unwrap();
        let manager =
            RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints.clone(), 0);

        let first = manager.start_login().await.unwrap();
        manager
            .submit_callback_url(
                &first.flow_id,
                &format!(
                    "office-raccoon://auth/callback?code=code-a&state={}",
                    first_url_state(&first.auth_url)
                ),
            )
            .await
            .unwrap();
        assert_eq!(manager.list_accounts().await.len(), 1);

        // 定向重登 u-a，但授权回来的是 u-b：拒绝写入且不影响 u-a
        let flow = manager
            .start_login_for_target(Some("u-a".to_string()))
            .await
            .unwrap();
        let err = manager
            .submit_callback_url(
                &flow.flow_id,
                &format!(
                    "office-raccoon://auth/callback?code=code-b&state={}",
                    first_url_state(&flow.auth_url)
                ),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RaccoonOAuthError::InvalidGrant(_)));
        let accounts = manager.list_accounts().await;
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, "u-a");

        // 定向重登 u-a 且确实登录 u-a：正常更新原账号
        let ok_flow = manager
            .start_login_for_target(Some("u-a".to_string()))
            .await
            .unwrap();
        let updated = manager
            .submit_callback_url(
                &ok_flow.flow_id,
                &format!(
                    "office-raccoon://auth/callback?code=code-a2&state={}",
                    first_url_state(&ok_flow.auth_url)
                ),
            )
            .await
            .unwrap();
        assert_eq!(updated.id, "u-a");
        assert_eq!(manager.list_accounts().await.len(), 1);

        let reloaded = RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints, 0);
        assert_eq!(
            reloaded.get_valid_token_for_account("u-a").await.unwrap(),
            "at-a2"
        );
        server.abort();
    }

    fn first_url_state(auth_url: &str) -> String {
        state_from_auth_url(auth_url)
    }

    #[tokio::test]
    async fn refresh_invalid_does_not_clobber_concurrent_relogin() {
        let (endpoints, upstream, server) = spawn_test_upstream().await;
        let temp = tempfile::tempdir().unwrap();
        let manager = Arc::new(RaccoonOAuthManager::with_config(
            temp.path().to_path_buf(),
            endpoints.clone(),
            0,
        ));

        let first = manager.start_login().await.unwrap();
        manager
            .submit_callback_url(
                &first.flow_id,
                &format!(
                    "office-raccoon://auth/callback?code=code-a&state={}",
                    state_from_auth_url(&first.auth_url)
                ),
            )
            .await
            .unwrap();
        {
            let mut accounts = manager.accounts.write().await;
            accounts.get_mut("u-a").unwrap().refresh_token = "rt-revoked".to_string();
        }

        upstream.delay_refresh.store(true, Ordering::SeqCst);
        let mgr2 = Arc::clone(&manager);
        let refresh_task =
            tokio::spawn(async move { mgr2.force_refresh_token_for_account("u-a").await });
        timeout5(upstream.refresh_entered.notified()).await;

        // 刷新还在等上游时，完成一次定向重新登录写入新凭证（rt-a2 / at-a2）
        let relogin = manager
            .start_login_for_target(Some("u-a".to_string()))
            .await
            .unwrap();
        manager
            .submit_callback_url(
                &relogin.flow_id,
                &format!(
                    "office-raccoon://auth/callback?code=code-a2&state={}",
                    state_from_auth_url(&relogin.auth_url)
                ),
            )
            .await
            .unwrap();

        upstream.refresh_release.notify_one();
        let result = timeout5(refresh_task).await.unwrap();
        assert_eq!(result.unwrap(), "at-a2", "凭证已更新时应返回新登录的 token");

        assert!(!manager.list_accounts().await[0].requires_reauth);
        let reloaded = RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints, 0);
        let acc = reloaded.accounts.read().await.get("u-a").cloned().unwrap();
        assert!(!acc.requires_reauth);
        assert_eq!(acc.refresh_token, "rt-a2");
        server.abort();
    }

    #[tokio::test]
    async fn rejected_force_refresh_persists_requires_reauth_and_keeps_explicit_id() {
        let (endpoints, _upstream, server) = spawn_test_upstream().await;
        let temp = tempfile::tempdir().unwrap();
        let manager =
            RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints.clone(), 0);

        let first = manager.start_login().await.unwrap();
        manager
            .submit_callback_url(
                &first.flow_id,
                &format!(
                    "office-raccoon://auth/callback?code=code-a&state={}",
                    state_from_auth_url(&first.auth_url)
                ),
            )
            .await
            .unwrap();
        {
            let mut accounts = manager.accounts.write().await;
            accounts.get_mut("u-a").unwrap().refresh_token = "rt-revoked".to_string();
        }

        let err = manager
            .force_refresh_token_for_account("u-a")
            .await
            .unwrap_err();
        assert!(matches!(err, RaccoonOAuthError::ReauthRequired(_)));

        let reloaded = RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints, 0);
        assert!(
            reloaded
                .accounts
                .read()
                .await
                .get("u-a")
                .unwrap()
                .requires_reauth,
            "强制刷新被拒后必须落盘 requires_reauth"
        );

        // 显式指定待重登账号：保留 ID 并返回带 requires_reauth 的额度快照而不是 AccountNotFound
        let snapshot = reloaded
            .fetch_balance_for_account(Some("u-a"))
            .await
            .expect("显式存在账号不应误报不存在");
        assert!(!snapshot.success);
        assert!(snapshot.requires_reauth);
        assert_eq!(reloaded.resolve_account_id(Some("missing")).await, None);

        server.abort();
    }

    #[tokio::test]
    async fn refresh_after_401_reuses_token_already_rotated_by_peer() {
        // 上游不可达：若走了刷新网络请求就会报错，返回新 token 说明直接复用了并发刷新的结果
        let endpoints = RaccoonEndpoints {
            origin: "http://127.0.0.1:1".into(),
            llm_base: "http://127.0.0.1:1".into(),
            auth_base: "http://127.0.0.1:1".into(),
            points_base: "http://127.0.0.1:1".into(),
        };
        let temp = tempfile::tempdir().unwrap();
        let manager = RaccoonOAuthManager::with_config(temp.path().to_path_buf(), endpoints, 0);
        let account = RaccoonAccountData {
            account_id: "u-a".to_string(),
            uid: "u-a".to_string(),
            login: "u-a".to_string(),
            avatar_url: None,
            access_token: "at-newer".to_string(),
            refresh_token: "rt-newer".to_string(),
            expires_at: now_secs() + 3600,
            office_identity: String::new(),
            authenticated_at: now_secs(),
            requires_reauth: false,
        };
        let mut map = HashMap::new();
        map.insert("u-a".to_string(), account);
        manager
            .persist_and_commit(map, Some("u-a".to_string()))
            .await
            .unwrap();

        let token = manager
            .refresh_after_upstream_401("u-a", "at-rejected")
            .await
            .unwrap();
        assert_eq!(token, "at-newer");
    }
}
