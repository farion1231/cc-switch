//! Codex OAuth Authentication Module
//!
//! 实现 OpenAI ChatGPT Plus/Pro 订阅的 OAuth Device Code 流程。
//! 支持多账号管理，每个 Provider 可关联不同的 ChatGPT 账号。
//!
//! ## 认证流程
//! 1. 启动 Device Code 流程，获取 device_auth_id 和 user_code
//! 2. 用户在浏览器中完成 ChatGPT 授权
//! 3. 轮询获取 authorization_code 和 code_verifier（注意：verifier 由服务端返回）
//! 4. 使用 code + verifier 换取 access_token + refresh_token + id_token
//! 5. 自动刷新 access_token（到期前 60 秒）
//!
//! ## 多账号支持
//! - 每个 ChatGPT 账号独立存储 refresh_token
//! - Provider 通过 meta.authBinding 关联账号（auth_provider = "codex_oauth"）
//! - 本地账号 ID 用于绑定和缓存；chatgpt_account_id 仅表示上游 workspace

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use super::copilot_auth::{GitHubAccount, GitHubDeviceCodeResponse};

mod browser;

/// OpenAI OAuth 客户端 ID（OpenCode 使用，与官方 Codex CLI 相同）
const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

/// Device Code 启动 URL
const DEVICE_AUTH_USERCODE_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/usercode";

/// Device Code 轮询 URL
const DEVICE_AUTH_TOKEN_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/token";

/// OAuth Token URL（用于 code 换 token 和 refresh token）
const OAUTH_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";

/// Device Code 验证 URL（向用户展示）
const DEVICE_VERIFICATION_URL: &str = "https://auth.openai.com/codex/device";

/// Device Code 流程的 redirect_uri（OpenAI 服务端约定）
const DEVICE_REDIRECT_URI: &str = "https://auth.openai.com/deviceauth/callback";

/// Token 刷新提前量（毫秒）
const TOKEN_REFRESH_BUFFER_MS: i64 = 60_000;

/// OAuth token/device 端点的单请求超时。共享 HTTP client 默认 600s 超时是给
/// 大模型流式响应用的，对认证请求过长；网络卡住时应尽快失败而非长时间阻塞。
const OAUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// Device Code 默认有效时长（秒），OpenAI 文档约定 15 分钟
const DEVICE_CODE_DEFAULT_EXPIRES_IN: u64 = 900;

/// 轮询间隔安全余量（秒）
const POLLING_SAFETY_MARGIN_SECS: u64 = 3;

/// User-Agent
const CODEX_USER_AGENT: &str = "cc-switch-codex-oauth";

// Shared by model discovery and generation: ChatGPT gates models by this
// client identity.
// Bump together when a new model raises its minimal_client_version or catalog gate
// (upstream codex-rs/models-manager/models.json; gpt-6.3-astra needs 0.177.0).
pub(crate) const CODEX_OAUTH_ORIGINATOR: &str = "codex_cli_rs";
pub(crate) const CODEX_OAUTH_CLIENT_VERSION: &str = "0.177.3";

/// Codex OAuth 错误
#[derive(Debug, thiserror::Error)]
pub enum CodexOAuthError {
    #[error("等待用户授权中")]
    AuthorizationPending,

    #[error("用户拒绝授权")]
    AccessDenied,

    #[error("Device Code 已过期")]
    ExpiredToken,

    #[error("OAuth Token 获取失败: {0}")]
    TokenFetchFailed(String),

    #[error("codex_oauth_duplicate_account")]
    DuplicateAccount,

    #[error("Refresh Token 失效或已过期")]
    RefreshTokenInvalid,

    #[error(
        "DSH token generation is ambiguous; sign in again in Accounts, then select the account"
    )]
    DshGenerationAmbiguous,

    #[error("DSH credential destination changed during a pending write; restore the original directory or explicitly rebind")]
    DshDestinationChanged,

    #[error("网络错误: {0}")]
    NetworkError(String),

    #[error("解析错误: {0}")]
    ParseError(String),

    #[error("IO 错误: {0}")]
    IoError(String),

    #[error("账号不存在: {0}")]
    AccountNotFound(String),

    #[error("绑定的 ChatGPT 账号不可用，请切换到其他账号卡片，或前往授权中心重新登录: {0}")]
    AccountUnavailable(String),
}

impl From<reqwest::Error> for CodexOAuthError {
    fn from(err: reqwest::Error) -> Self {
        CodexOAuthError::NetworkError(err.to_string())
    }
}

impl From<std::io::Error> for CodexOAuthError {
    fn from(err: std::io::Error) -> Self {
        CodexOAuthError::IoError(err.to_string())
    }
}

/// OpenAI Device Code 响应
#[derive(Debug, Clone, Deserialize)]
struct DeviceCodeResponse {
    device_auth_id: String,
    user_code: String,
    #[serde(default)]
    interval: Option<serde_json::Value>,
    #[serde(default)]
    expires_in: Option<u64>,
}

/// OpenAI Device Code 轮询响应（成功）
#[derive(Debug, Clone, Deserialize)]
struct DevicePollSuccess {
    authorization_code: String,
    code_verifier: String,
}

/// OAuth Token 响应
#[derive(Debug, Clone, Deserialize)]
struct OAuthTokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
}

/// 解析后的 JWT claims（仅关心 chatgpt_account_id 等字段）
#[derive(Debug, Clone, Default, Deserialize)]
struct IdTokenClaims {
    #[serde(default)]
    chatgpt_account_id: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    iat: Option<i64>,
    #[serde(default, rename = "https://api.openai.com/auth")]
    openai_auth: Option<OpenAiAuthClaim>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct OpenAiAuthClaim {
    #[serde(default)]
    chatgpt_account_id: Option<String>,
}

/// 缓存的 access_token（含过期时间）
#[derive(Debug, Clone)]
struct CachedAccessToken {
    token: String,
    /// 过期时间戳（毫秒）
    expires_at_ms: i64,
    /// 获取（刷新）时间戳（毫秒）。用于写入托管 auth.json 的 `last_refresh`，
    /// 使其如实反映 access_token 的真实获取时间，而非写盘时刻——否则 Codex CLI
    /// 会误判一个旧 token 是刚刷新的。
    obtained_at_ms: i64,
}

impl CachedAccessToken {
    fn is_expiring_soon(&self) -> bool {
        let now = chrono::Utc::now().timestamp_millis();
        self.expires_at_ms.saturating_sub(now) < TOKEN_REFRESH_BUFFER_MS
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefreshTokenAdoptionMode {
    /// Normal CLI synchronization: different token material must carry a
    /// strictly newer live timestamp before it can replace manager state.
    TimestampChecked,
    /// The OAuth server has just rejected the manager refresh token. A
    /// different same-account token observed on disk is therefore the only
    /// viable recovery generation and may bypass timestamp ambiguity.
    RejectedManagerToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefreshTokenAdoptionOutcome {
    /// The live and manager token material already describe the same
    /// generation. `state_changed` only reflects timestamp bookkeeping.
    Synchronized { state_changed: bool },
    /// Different live token material was accepted as the newer generation.
    Adopted,
    /// Different live token material carries a timestamp strictly older than
    /// the manager generation and may therefore be overwritten or removed.
    ProvablyOlder,
    /// Different token material could not be ordered safely. Callers that are
    /// about to overwrite/delete auth.json must abort instead of guessing.
    Ambiguous,
    /// The account is not owned by this manager.
    NotManaged,
}

/// Keep a deleted account distinct from an existing account with no managed live token.
pub(crate) enum CodexLiveAuthSwitchGuard {
    ExistingAccount(Option<String>),
    MissingAccount,
}

impl CodexLiveAuthSwitchGuard {
    pub(crate) fn ensure_unchanged(&self, account_id: &str) -> Result<(), crate::error::AppError> {
        if let Self::ExistingAccount(Some(token)) = self {
            crate::codex_config::ensure_codex_live_auth_unchanged_for_managed_account(
                account_id, token,
            )?;
        }
        Ok(())
    }
}

impl RefreshTokenAdoptionOutcome {
    fn state_changed(self) -> bool {
        matches!(
            self,
            Self::Synchronized {
                state_changed: true
            } | Self::Adopted
        )
    }
}

/// 进行中的 Device Code 条目，带过期时间以便清理放弃的登录流程
#[derive(Debug, Clone)]
struct PendingDeviceCode {
    user_code: String,
    /// Unix 毫秒时间戳，超时后可清理
    expires_at_ms: i64,
    /// 仅重新认证时设置；登录完成后原位更新该本地账号，保留 provider 绑定。
    target_account_id: Option<String>,
    /// 同一目标账号只允许最新启动的重新认证流程提交。
    target_generation: Option<u64>,
}

#[derive(Default)]
struct AccountLoginContext<'a> {
    target_account_id: Option<&'a str>,
    pending_device_code: Option<&'a str>,
    target_generation: Option<u64>,
}

/// 持久化的账号数据
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CodexAccountData {
    /// 本地稳定账号 ID（同时作为 HashMap 的 key）
    pub account_id: String,
    /// 上游 ChatGPT workspace ID（用于 chatgpt-account-id 请求头）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chatgpt_account_id: Option<String>,
    /// 账号邮箱（如果可获取）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Refresh Token（持久化）
    pub refresh_token: String,
    /// 认证时间戳（秒）
    pub authenticated_at: i64,
    /// ChatGPT id_token（JWT，持久化）。用于让托管写入的 Codex auth.json
    /// 与原生浏览器登录保持一致的 tokens 字段形状；刷新时若返回新值则更新。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    /// 最近一次取得或采纳这组 OAuth token 的时间。用于在 Codex CLI 与
    /// cc-switch 都可能轮换 refresh_token 时拒绝从 live 采纳更旧的一代。
    #[serde(default)]
    pub token_updated_at_ms: i64,
    /// JWT issuance time for this refresh-token generation, separate from local receipt time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    access_token_issued_at: Option<i64>,
    // Only an explicit false permits managed refresh when both native reads fail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dsh_participant: Option<bool>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pending_dsh_writes: HashMap<String, DshNativeWrite>,
}

// Store only fingerprints, not a second copy of either grant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct DshNativeWrite {
    predecessor: String,
    successor: String,
    rotation: DshRotation,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
enum DshRotation {
    Managed,
    ExistingFingerprintOnly,
    Independent,
}

impl DshNativeWrite {
    // A DSH home can contain non-UTF-8 bytes. Never serialize its path as JSON.
    fn destination(path: &std::path::Path) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()))
    }

    fn matches(&self, previous: &str, current: &str) -> bool {
        use crate::dsh_config::codex_refresh_fingerprint;
        self.predecessor == codex_refresh_fingerprint(previous)
            && self.successor == codex_refresh_fingerprint(current)
    }
}

/// 公开的账号信息（返回给前端，复用 GitHubAccount 结构）
impl From<&CodexAccountData> for GitHubAccount {
    fn from(data: &CodexAccountData) -> Self {
        GitHubAccount {
            id: data.account_id.clone(),
            // 用 email 作为显示名（若无则用上游 workspace ID）
            login: data.email.clone().unwrap_or_else(|| {
                format!(
                    "ChatGPT ({})",
                    data.chatgpt_account_id
                        .as_deref()
                        .unwrap_or(&data.account_id)
                )
            }),
            avatar_url: None,
            authenticated_at: data.authenticated_at,
            github_domain: "github.com".to_string(),
            // 旧账号可能缺少 id_token 或独立的上游 workspace 字段；两者都需要
            // 重新登录后才能安全参与本地 ID → workspace 的托管绑定。
            reauth_required: data
                .id_token
                .as_deref()
                .and_then(crate::codex_config::extract_codex_id_token_user_identity)
                .is_none()
                || data.chatgpt_account_id.is_none(),
        }
    }
}

impl CodexAccountData {
    fn rotate_refresh_token(&mut self, next: String) {
        use crate::dsh_config::codex_refresh_fingerprint;
        for pending in self.pending_dsh_writes.values_mut() {
            if pending.successor == codex_refresh_fingerprint(&self.refresh_token) {
                pending.successor = codex_refresh_fingerprint(&next);
            }
        }
        self.refresh_token = next;
    }

    fn pending_dsh_rotation(&self, path: &std::path::Path, previous: &str) -> Option<DshRotation> {
        self.pending_dsh_writes
            .get(&DshNativeWrite::destination(path))
            .filter(|p| p.matches(previous, &self.refresh_token))
            .map(|p| p.rotation)
    }

    fn record_dsh_write(
        &mut self,
        path: &std::path::Path,
        previous: &str,
        rotation: DshRotation,
    ) -> bool {
        use crate::dsh_config::codex_refresh_fingerprint;
        let key = DshNativeWrite::destination(path);
        if previous == self.refresh_token {
            self.pending_dsh_writes.remove(&key);
            return false;
        }
        if !self
            .pending_dsh_writes
            .get(&key)
            .is_some_and(|p| p.matches(previous, &self.refresh_token))
        {
            self.pending_dsh_writes.insert(
                key,
                DshNativeWrite {
                    predecessor: codex_refresh_fingerprint(previous),
                    successor: codex_refresh_fingerprint(&self.refresh_token),
                    rotation,
                },
            );
        }
        true
    }

    fn dsh_grant_owner(&self) -> Option<crate::dsh_config::CodexGrantOwner> {
        Some(crate::dsh_config::CodexGrantOwner {
            identity: crate::codex_config::extract_codex_id_token_user_identity(
                self.id_token.as_deref()?,
            )?,
            workspace: self.chatgpt_account_id.clone()?,
            refresh_token: self.refresh_token.clone(),
            allow_legacy_match: self.access_token_issued_at.is_none(),
        })
    }

    fn apply_refreshed_tokens(&mut self, tokens: &OAuthTokenResponse) -> bool {
        let refreshed_account_id = extract_account_metadata_from_tokens(tokens).0;
        let mut changed = false;
        if let Some(account_id) = refreshed_account_id {
            // A missing workspace marks a quarantined pre-v2 record. Ordinary
            // refresh cannot prove which same-workspace user an old binding
            // originally represented; only explicit targeted reauth may fill it.
            if self.chatgpt_account_id.is_some()
                && self.chatgpt_account_id.as_deref() != Some(&account_id)
            {
                self.chatgpt_account_id = Some(account_id);
                changed = true;
            }
        }
        if let Some(refresh_token) = tokens
            .refresh_token
            .as_ref()
            .filter(|token| !token.trim().is_empty())
        {
            if self.refresh_token != *refresh_token {
                self.rotate_refresh_token(refresh_token.clone());
                changed = true;
            }
        }

        changed
    }
}

/// 持久化存储结构（v2）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CodexOAuthStore {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    accounts: HashMap<String, CodexAccountData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_account_id: Option<String>,
}

/// 写入托管 Codex `auth.json` 所需的完整可刷新 token 束。
#[derive(Debug, Clone)]
pub(crate) struct ManagedTokenBundle {
    pub chatgpt_account_id: String,
    pub access_token: String,
    pub id_token: Option<String>,
    pub refresh_token: String,
    /// access_token 的真实获取时间，RFC3339 纳秒精度 + `Z`（与原生 auth.json 的
    /// `last_refresh` 形状一致）。反映 token 何时真正刷新，而非写盘时刻。
    pub last_refresh: String,
}

#[derive(Clone)]
struct DshPendingSync {
    expected_cli_refresh: String,
    retry_native: bool,
    expected_native_refresh: Option<(PathBuf, String)>,
}

/// Codex OAuth 认证管理器（多账号）
pub struct CodexOAuthManager {
    accounts: Arc<RwLock<HashMap<String, CodexAccountData>>>,
    default_account_id: Arc<RwLock<Option<String>>>,
    /// 内存缓存的 access_token（不持久化）
    access_tokens: Arc<RwLock<HashMap<String, CachedAccessToken>>>,
    /// Incomplete writes retain the expected CLI generation and native retry state.
    dsh_pending_sync: RwLock<HashMap<String, DshPendingSync>>,
    dsh_reconciled_generations: RwLock<HashMap<(String, PathBuf), String>>,
    #[cfg(test)]
    test_refresh_reply: Mutex<Option<(String, Result<OAuthTokenResponse, CodexOAuthError>)>>,
    /// 每个账号的刷新锁
    refresh_locks: Arc<RwLock<HashMap<String, Arc<Mutex<()>>>>>,
    /// 普通 token 解析/采纳持读锁，账号删除/清空持写锁。删除因此会等待
    /// 已在飞 refresh 完成，也不会因过早清理 refresh_locks 产生第二把账号锁。
    lifecycle_lock: Arc<RwLock<()>>,
    /// 进行中的 Device Code 流程：device_auth_id -> {user_code, expires_at_ms}
    /// 过期条目会在 start_device_flow 时被清理，防止放弃的登录流程导致无界增长
    pending_device_codes: Arc<RwLock<HashMap<String, PendingDeviceCode>>>,
    browser_flows: Arc<RwLock<HashMap<String, Arc<browser::BrowserFlow>>>>,
    browser_start_lock: Mutex<()>,
    /// 清除全部认证时递增，使已经在网络请求中的登录流程无法重新登记。
    login_epoch: AtomicU64,
    /// 每个目标账号最新一次定向重新认证的 generation。
    target_login_generations: Arc<RwLock<HashMap<String, u64>>>,
    next_target_login_generation: AtomicU64,
    storage_path: PathBuf,
    /// 持久化串行锁：`save_to_disk` 与 `clear_auth` 的「快照+写盘/删文件」都在此锁内
    /// 完成。此前由外层 `RwLock<CodexOAuthManager>` 的写锁隐式串行化；去掉外层锁后
    /// 需要它防止并发保存/清除交错，导致已删账号被旧快照复活。
    storage_lock: Arc<Mutex<()>>,
}

impl CodexOAuthManager {
    pub fn new(data_dir: PathBuf) -> Self {
        let storage_path = data_dir.join("codex_oauth_auth.json");

        let manager = Self {
            accounts: Arc::new(RwLock::new(HashMap::new())),
            default_account_id: Arc::new(RwLock::new(None)),
            access_tokens: Arc::new(RwLock::new(HashMap::new())),
            dsh_pending_sync: RwLock::new(HashMap::new()),
            dsh_reconciled_generations: RwLock::new(HashMap::new()),
            #[cfg(test)]
            test_refresh_reply: Mutex::new(None),
            refresh_locks: Arc::new(RwLock::new(HashMap::new())),
            lifecycle_lock: Arc::new(RwLock::new(())),
            pending_device_codes: Arc::new(RwLock::new(HashMap::new())),
            browser_flows: Arc::new(RwLock::new(HashMap::new())),
            browser_start_lock: Mutex::new(()),
            login_epoch: AtomicU64::new(0),
            target_login_generations: Arc::new(RwLock::new(HashMap::new())),
            next_target_login_generation: AtomicU64::new(0),
            storage_path,
            storage_lock: Arc::new(Mutex::new(())),
        };

        if let Err(e) = manager.load_from_disk_sync() {
            log::warn!("[CodexOAuth] 加载存储失败: {e}");
        }

        manager
    }

    // ==================== 设备码流程 ====================

    /// 启动 Device Code 流程
    ///
    /// 返回 GitHubDeviceCodeResponse 复用现有前端结构，但字段含义对应 OpenAI 的字段：
    /// - device_code = device_auth_id
    /// - user_code = user_code
    /// - verification_uri = https://auth.openai.com/codex/device
    pub async fn start_device_flow(
        &self,
        target_account_id: Option<&str>,
    ) -> Result<GitHubDeviceCodeResponse, CodexOAuthError> {
        log::info!("[CodexOAuth] 启动 Device Code 流程");
        let (login_epoch, target_account_id, target_generation) =
            self.prepare_login_target(target_account_id).await?;

        let response = crate::proxy::http_client::get()
            .post(DEVICE_AUTH_USERCODE_URL)
            .timeout(OAUTH_HTTP_TIMEOUT)
            .header("Content-Type", "application/json")
            .header("User-Agent", CODEX_USER_AGENT)
            .json(&serde_json::json!({ "client_id": CODEX_CLIENT_ID }))
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(CodexOAuthError::NetworkError(format!(
                "Device Code 请求失败: {status} - {text}"
            )));
        }

        let device: DeviceCodeResponse = response
            .json()
            .await
            .map_err(|e| CodexOAuthError::ParseError(e.to_string()))?;

        let interval = parse_interval(device.interval.as_ref());
        let expires_in = device.expires_in.unwrap_or(DEVICE_CODE_DEFAULT_EXPIRES_IN);
        let expires_at_ms = chrono::Utc::now().timestamp_millis() + (expires_in as i64) * 1000;

        self.register_pending_device_code(
            device.device_auth_id.clone(),
            device.user_code.clone(),
            expires_at_ms,
            login_epoch,
            target_account_id,
            target_generation,
        )
        .await?;

        log::info!(
            "[CodexOAuth] 获取 Device Code 成功，user_code: {}",
            device.user_code
        );

        Ok(GitHubDeviceCodeResponse {
            device_code: device.device_auth_id,
            user_code: device.user_code,
            verification_uri: DEVICE_VERIFICATION_URL.to_string(),
            expires_in,
            interval,
        })
    }

    async fn prepare_login_target(
        &self,
        target_account_id: Option<&str>,
    ) -> Result<(u64, Option<String>, Option<u64>), CodexOAuthError> {
        let login_epoch = self.login_epoch.load(Ordering::Acquire);
        let target_account_id = target_account_id
            .map(str::trim)
            .filter(|account_id| !account_id.is_empty())
            .map(str::to_string);
        let target_generation = if let Some(account_id) = target_account_id.as_deref() {
            let accounts = self.accounts.read().await;
            if !accounts.contains_key(account_id) {
                return Err(CodexOAuthError::AccountNotFound(account_id.to_string()));
            }
            drop(accounts);
            let generation = self
                .next_target_login_generation
                .fetch_add(1, Ordering::AcqRel)
                .wrapping_add(1);
            let mut generations = self.target_login_generations.write().await;
            generations
                .entry(account_id.to_string())
                .and_modify(|current| *current = (*current).max(generation))
                .or_insert(generation);
            Some(generation)
        } else {
            None
        };

        Ok((login_epoch, target_account_id, target_generation))
    }

    async fn register_pending_device_code(
        &self,
        device_auth_id: String,
        user_code: String,
        expires_at_ms: i64,
        login_epoch: u64,
        target_account_id: Option<String>,
        target_generation: Option<u64>,
    ) -> Result<(), CodexOAuthError> {
        let mut pending = self.pending_device_codes.write().await;
        if self.login_epoch.load(Ordering::Acquire) != login_epoch {
            return Err(CodexOAuthError::ExpiredToken);
        }

        let now_ms = chrono::Utc::now().timestamp_millis();
        pending.retain(|_, entry| entry.expires_at_ms > now_ms);
        pending.insert(
            device_auth_id,
            PendingDeviceCode {
                user_code,
                expires_at_ms,
                target_account_id,
                target_generation,
            },
        );
        Ok(())
    }

    pub async fn cancel_device_flow(&self, device_code: &str) -> bool {
        let cancelled = self
            .pending_device_codes
            .write()
            .await
            .remove(device_code)
            .is_some();
        let browser = self.browser_flows.write().await.remove(device_code);
        if let Some(browser) = browser {
            browser.stop().await;
        }
        cancelled
    }

    /// 轮询 Device Code 状态
    ///
    /// 接收 device_code（即 device_auth_id），返回 Some(account) 表示授权成功
    pub async fn poll_for_token<BeforeCommit, CommitFuture, CommitGuard>(
        &self,
        device_code: &str,
        before_commit: BeforeCommit,
    ) -> Result<Option<GitHubAccount>, CodexOAuthError>
    where
        BeforeCommit: FnOnce() -> CommitFuture,
        CommitFuture: std::future::Future<Output = CommitGuard>,
    {
        if device_code.starts_with("browser:") {
            return self.poll_browser_flow(device_code, before_commit).await;
        }
        let entry = {
            let pending = self.pending_device_codes.read().await;
            pending.get(device_code).cloned()
        };

        let entry = entry.ok_or_else(|| {
            CodexOAuthError::TokenFetchFailed(
                "未找到对应的 user_code，请重新启动登录流程".to_string(),
            )
        })?;

        if entry.expires_at_ms <= chrono::Utc::now().timestamp_millis() {
            let mut pending = self.pending_device_codes.write().await;
            pending.remove(device_code);
            return Err(CodexOAuthError::ExpiredToken);
        }

        let user_code = entry.user_code.clone();

        log::debug!("[CodexOAuth] 轮询 Device Code");

        let poll_response = crate::proxy::http_client::get()
            .post(DEVICE_AUTH_TOKEN_URL)
            .timeout(OAUTH_HTTP_TIMEOUT)
            .header("Content-Type", "application/json")
            .header("User-Agent", CODEX_USER_AGENT)
            .json(&serde_json::json!({
                "device_auth_id": device_code,
                "user_code": user_code,
            }))
            .send()
            .await?;

        let status = poll_response.status();

        // 403/404 表示用户未完成授权，继续轮询
        if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::NOT_FOUND {
            return Err(CodexOAuthError::AuthorizationPending);
        }

        if status == reqwest::StatusCode::GONE {
            return Err(CodexOAuthError::ExpiredToken);
        }

        if !status.is_success() {
            let text = poll_response.text().await.unwrap_or_default();
            return Err(CodexOAuthError::TokenFetchFailed(format!(
                "{status} - {text}"
            )));
        }

        let success: DevicePollSuccess = poll_response
            .json()
            .await
            .map_err(|e| CodexOAuthError::ParseError(e.to_string()))?;

        log::info!("[CodexOAuth] 用户已授权，正在换取 OAuth Token");

        // 用 authorization_code + code_verifier 换 token
        let tokens = self
            .exchange_code_for_tokens(
                &success.authorization_code,
                &success.code_verifier,
                DEVICE_REDIRECT_URI,
            )
            .await?;

        let _commit_guard = before_commit().await;
        self.commit_login_tokens(tokens, device_code, &entry)
            .await
            .map(Some)
    }

    async fn commit_login_tokens(
        &self,
        tokens: OAuthTokenResponse,
        device_code: &str,
        entry: &PendingDeviceCode,
    ) -> Result<GitHubAccount, CodexOAuthError> {
        let refresh_token = tokens.refresh_token.clone().ok_or_else(|| {
            CodexOAuthError::TokenFetchFailed("响应缺少 refresh_token".to_string())
        })?;

        let (chatgpt_account_id, email) = extract_account_metadata_from_tokens(&tokens);
        let chatgpt_account_id = chatgpt_account_id.ok_or_else(|| {
            CodexOAuthError::ParseError("无法从 token 中提取 chatgpt_account_id".to_string())
        })?;

        let id_token = tokens
            .id_token
            .clone()
            .filter(|token| !token.trim().is_empty())
            .ok_or_else(|| {
                CodexOAuthError::TokenFetchFailed(
                    "登录响应缺少 id_token，账号未保存，请重新登录".to_string(),
                )
            })?;
        if crate::codex_config::extract_codex_id_token_subject(&id_token).is_none() {
            return Err(CodexOAuthError::TokenFetchFailed(
                "登录响应无法确认稳定用户身份，账号未保存，请重新登录".to_string(),
            ));
        }

        let obtained_at_ms = chrono::Utc::now().timestamp_millis();
        // 登录提交与该账号的 refresh/adopt 共用一把 generation 锁；账号和
        // access cache 一次写入，旧刷新响应因此不能覆盖新登录链。
        let account = self
            .add_account_internal(
                chatgpt_account_id,
                refresh_token,
                email,
                Some(id_token),
                Some(CachedAccessToken {
                    token: tokens.access_token.clone(),
                    expires_at_ms: compute_expires_at_ms(tokens.expires_in),
                    obtained_at_ms,
                }),
                AccountLoginContext {
                    target_account_id: entry.target_account_id.as_deref(),
                    pending_device_code: Some(device_code),
                    target_generation: entry.target_generation,
                },
            )
            .await?;

        Ok(account)
    }

    /// 用 authorization_code + code_verifier 换取 tokens
    async fn exchange_code_for_tokens(
        &self,
        code: &str,
        code_verifier: &str,
        redirect_uri: &str,
    ) -> Result<OAuthTokenResponse, CodexOAuthError> {
        let response = crate::proxy::http_client::get()
            .post(OAUTH_TOKEN_URL)
            .timeout(OAUTH_HTTP_TIMEOUT)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("User-Agent", CODEX_USER_AGENT)
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect_uri),
                ("client_id", CODEX_CLIENT_ID),
                ("code_verifier", code_verifier),
            ])
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(CodexOAuthError::TokenFetchFailed(format!(
                "Token 交换失败: {status} - {text}"
            )));
        }

        response
            .json()
            .await
            .map_err(|e| CodexOAuthError::ParseError(e.to_string()))
    }

    /// 用 refresh_token 刷新 access_token
    async fn refresh_with_token(
        &self,
        refresh_token: &str,
    ) -> Result<OAuthTokenResponse, CodexOAuthError> {
        #[cfg(test)]
        if let Some((expected, result)) = self.test_refresh_reply.lock().await.take() {
            assert_eq!(refresh_token, expected);
            return result;
        }

        let response = crate::proxy::http_client::get()
            .post(OAUTH_TOKEN_URL)
            .timeout(OAUTH_HTTP_TIMEOUT)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("User-Agent", CODEX_USER_AGENT)
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
                ("client_id", CODEX_CLIENT_ID),
                ("scope", "openid profile email"),
            ])
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            let refresh_error_code = extract_refresh_error_code(&text);
            if refresh_rejection_is_permanent(status, refresh_error_code.as_deref()) {
                log::warn!(
                    "[CodexOAuth] refresh token rejected: HTTP {status}, code={}",
                    refresh_error_code.as_deref().unwrap_or("none")
                );
                return Err(CodexOAuthError::RefreshTokenInvalid);
            }
            return Err(CodexOAuthError::TokenFetchFailed(format!(
                "Refresh 失败: {status} - {text}"
            )));
        }

        response
            .json()
            .await
            .map_err(|e| CodexOAuthError::ParseError(e.to_string()))
    }

    // ==================== Token 获取（含自动刷新） ====================

    /// 获取指定账号的有效 access_token（必要时自动刷新）
    pub async fn get_valid_token_for_account(
        &self,
        account_id: &str,
    ) -> Result<String, CodexOAuthError> {
        let _lifecycle = self.lifecycle_lock.read().await;
        self.ensure_account_ready_for_use(account_id).await?;
        Ok(self.resolve_valid_cached_token(account_id).await?.token)
    }

    pub(crate) async fn get_valid_dsh_token_for_account(
        &self,
        account_id: &str,
    ) -> Result<String, CodexOAuthError> {
        let _lifecycle = self.lifecycle_lock.read().await;
        self.ensure_account_ready_for_use(account_id).await?;
        let lock = self.get_refresh_lock(account_id).await;
        let _guard = lock.lock().await;
        self.resolve_dsh_token_under_lock(account_id, true, false)
            .await?
            .map(|cached| cached.token)
            .ok_or_else(|| CodexOAuthError::ParseError("Select a DSH Codex account first".into()))
    }

    async fn ensure_account_ready_for_use(&self, account_id: &str) -> Result<(), CodexOAuthError> {
        let accounts = self.accounts.read().await;
        let account = accounts
            .get(account_id)
            .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.to_string()))?;
        if account
            .id_token
            .as_deref()
            .and_then(crate::codex_config::extract_codex_id_token_user_identity)
            .is_none()
            || account.chatgpt_account_id.is_none()
        {
            return Err(CodexOAuthError::ParseError(format!(
                "账号 {account_id} 缺少 id_token 中可证明的用户身份或 workspace，请重新认证"
            )));
        }
        Ok(())
    }

    async fn read_managed_live_auth_refresh_for_account(
        &self,
        account_id: &str,
    ) -> Result<Option<crate::codex_config::CodexManagedLiveRefresh>, CodexOAuthError> {
        let (managed_id_token, managed_workspace) = {
            let accounts = self.accounts.read().await;
            let account = accounts
                .get(account_id)
                .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.to_string()))?;
            let workspace = account.chatgpt_account_id.clone().ok_or_else(|| {
                CodexOAuthError::ParseError(format!(
                    "账号 {account_id} 缺少 workspace 身份，请重新认证"
                ))
            })?;
            (account.id_token.clone(), workspace)
        };
        let Some(live_refresh) =
            crate::codex_config::read_codex_live_auth_refresh_for_managed_account(
                account_id,
                managed_id_token.as_deref(),
            )
            .map_err(|error| CodexOAuthError::TokenFetchFailed(error.to_string()))?
        else {
            return Ok(None);
        };

        if managed_workspace != live_refresh.chatgpt_account_id {
            return Err(CodexOAuthError::TokenFetchFailed(format!(
                "Codex OAuth 账号 {account_id} 的 workspace 与磁盘凭据不一致，本次操作已取消"
            )));
        }
        Ok(Some(live_refresh))
    }

    /// 解析账号的有效缓存 token（含真实获取时间），必要时刷新。
    ///
    /// 返回完整 `CachedAccessToken`，使 token 与其 `obtained_at_ms` 天然配套（写托管
    /// auth.json 的 `last_refresh` 直接取用），避免分两次读缓存造成的错配。
    ///
    /// 并发正确性：调用方持 lifecycle 读锁；刷新在 account refresh mutex 下先短暂
    /// 提交 accounts → access_tokens，释放这些锁后再持久化。`save_to_disk` 的实际
    /// 持久化锁序是 storage_lock → accounts/default。remove/clear 持 lifecycle 写锁，
    /// 因而会等待在飞刷新并阻断同 account_id 的 ABA 重建。
    async fn resolve_valid_cached_token(
        &self,
        account_id: &str,
    ) -> Result<CachedAccessToken, CodexOAuthError> {
        if !matches!(
            crate::dsh_config::codex_binding_matches_for_refresh(account_id, false),
            Ok(false)
        ) {
            let lock = self.get_refresh_lock(account_id).await;
            let _guard = lock.lock().await;
            return self.resolve_valid_cached_token_under_lock(account_id).await;
        }
        // 快路径：确认账号存在后读缓存
        {
            let accounts = self.accounts.read().await;
            if !accounts.contains_key(account_id) {
                return Err(CodexOAuthError::AccountNotFound(account_id.to_string()));
            }
            let tokens = self.access_tokens.read().await;
            if let Some(cached) = tokens.get(account_id) {
                if !cached.is_expiring_soon() {
                    return Ok(cached.clone());
                }
            }
        }

        log::info!("[CodexOAuth] 账号 {account_id} 的 access_token 需要刷新");

        let refresh_lock = self.get_refresh_lock(account_id).await;
        let _guard = refresh_lock.lock().await;
        self.resolve_valid_cached_token_under_lock(account_id).await
    }

    /// Resolve a token while the caller owns this account's refresh mutex.
    /// Keeping this separate lets the full auth-bundle path hold one generation
    /// lock across access/id/refresh reads without recursively locking the mutex.
    async fn resolve_valid_cached_token_under_lock(
        &self,
        account_id: &str,
    ) -> Result<CachedAccessToken, CodexOAuthError> {
        let known_independent = self
            .accounts
            .read()
            .await
            .get(account_id)
            .is_some_and(|account| account.dsh_participant == Some(false));
        let dsh = match crate::dsh_config::codex_binding_matches_for_refresh(
            account_id,
            known_independent,
        ) {
            Ok(true) => {
                self.resolve_dsh_token_under_lock(account_id, true, true)
                    .await
            }
            Ok(false) => Ok(None),
            Err(_) => Err(CodexOAuthError::IoError(
                "Cannot read DSH Codex binding".into(),
            )),
        };
        match dsh {
            Ok(Some(token)) => return Ok(token),
            // An invalid or foreign grant does not invalidate a managed login.
            Ok(None) | Err(CodexOAuthError::ParseError(_)) => {}
            Err(error) => {
                // Reuse a valid access token during a DSH outage. Refreshing
                // against an unknown generation could invalidate the native grant.
                let now = chrono::Utc::now().timestamp_millis();
                return self
                    .access_tokens
                    .read()
                    .await
                    .get(account_id)
                    .filter(|cached| cached.expires_at_ms > now)
                    .cloned()
                    .ok_or(error);
            }
        }
        self.resolve_managed_token_under_lock(account_id).await
    }

    async fn resolve_managed_token_under_lock(
        &self,
        account_id: &str,
    ) -> Result<CachedAccessToken, CodexOAuthError> {
        // Snapshot trusted ownership before considering mutable CLI hints.
        let expected = self
            .accounts
            .read()
            .await
            .get(account_id)
            .and_then(CodexAccountData::dsh_grant_owner)
            .ok_or_else(|| {
                CodexOAuthError::ParseError(
                    "Cannot verify refreshed account identity; sign in again".into(),
                )
            })?;
        // Codex CLI may have advanced the shared refresh-token generation since
        // this manager last used the account. Reload it under the same per-account
        // lock before deciding whether a network refresh is necessary.
        if let Some(live) = self
            .read_managed_live_auth_refresh_for_account(account_id)
            .await?
        {
            self.adopt_account_refresh_token_under_lock(
                account_id,
                live.refresh_token,
                live.id_token,
                live.last_refresh_ms,
                live.access_token.as_deref().and_then(token_issued_at),
                RefreshTokenAdoptionMode::TimestampChecked,
            )
            .await?;
        }

        // double-check（同样在 accounts 读锁下）
        {
            let accounts = self.accounts.read().await;
            if !accounts.contains_key(account_id) {
                return Err(CodexOAuthError::AccountNotFound(account_id.to_string()));
            }
            let tokens = self.access_tokens.read().await;
            if let Some(cached) = tokens.get(account_id) {
                if !cached.is_expiring_soon() {
                    return Ok(cached.clone());
                }
            }
        }

        let mut refresh_token = {
            let accounts = self.accounts.read().await;
            accounts
                .get(account_id)
                .map(|a| a.refresh_token.clone())
                .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.to_string()))?
        };

        let new_tokens = match self.refresh_with_token(&refresh_token).await {
            Err(CodexOAuthError::RefreshTokenInvalid) => {
                // If Codex CLI refreshed between our pre-read and request, reload
                // its newer generation and retry exactly once. Error-code handling
                // includes OpenAI's `refresh_token_reused` response.
                let Some(live) = self
                    .read_managed_live_auth_refresh_for_account(account_id)
                    .await?
                    .filter(|live| live.refresh_token.trim() != refresh_token.as_str())
                else {
                    return Err(CodexOAuthError::RefreshTokenInvalid);
                };
                let adoption = self
                    .adopt_account_refresh_token_under_lock(
                        account_id,
                        live.refresh_token.clone(),
                        live.id_token,
                        live.last_refresh_ms,
                        live.access_token.as_deref().and_then(token_issued_at),
                        RefreshTokenAdoptionMode::RejectedManagerToken,
                    )
                    .await?;
                if !matches!(adoption, RefreshTokenAdoptionOutcome::Adopted) {
                    return Err(CodexOAuthError::RefreshTokenInvalid);
                }
                refresh_token = live.refresh_token;
                self.refresh_with_token(&refresh_token).await?
            }
            result => result?,
        };

        // Live CLI metadata is only a routing hint. The issuer response must
        // confirm the selected account before changing managed or native state.
        let claims = parse_jwt_claims(&new_tokens.access_token)
            .ok_or_else(|| CodexOAuthError::ParseError("Invalid refreshed account token".into()))?;
        let workspace = claims
            .openai_auth
            .as_ref()
            .and_then(|auth| auth.chatgpt_account_id.as_deref())
            .or(claims.chatgpt_account_id.as_deref());
        if workspace != Some(expected.workspace.as_str())
            || crate::codex_config::extract_codex_id_token_user_identity(&new_tokens.access_token)
                .as_deref()
                != Some(expected.identity.as_str())
            || new_tokens
                .id_token
                .as_deref()
                .filter(|token| !token.trim().is_empty())
                .is_some_and(|token| {
                    crate::codex_config::extract_codex_id_token_user_identity(token).as_deref()
                        != Some(expected.identity.as_str())
                })
        {
            return Err(CodexOAuthError::ParseError(
                "Refreshed account identity changed; sign in again".into(),
            ));
        }
        let obtained_at_ms = chrono::Utc::now().timestamp_millis();

        // 如果服务端返回了新的 refresh_token 或 id_token，更新存储
        let mut needs_save = false;
        let (stored_refresh_token, stored_id_token, chatgpt_account_id) = {
            let mut accounts = self.accounts.write().await;
            let account = accounts
                .get_mut(account_id)
                .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.to_string()))?;
            // Device re-login and CLI-token adoption use the same account lock,
            // but keep a generation CAS here as defense in depth: a response for
            // R0 must never overwrite a newly committed R1/N0 chain.
            if account.refresh_token != refresh_token {
                return Err(CodexOAuthError::TokenFetchFailed(
                    "账号凭据已更新，已丢弃旧刷新响应".to_string(),
                ));
            }
            if account.apply_refreshed_tokens(&new_tokens) {
                needs_save = true;
            }
            // 刷新使用 openid scope，正常会返回新 id_token；为空则视为缺失，
            // 保留旧值而非覆盖（旧值的 claims 仍可用于账号/套餐显示）。
            if let Some(new_id_token) = new_tokens
                .id_token
                .clone()
                .filter(|token| !token.trim().is_empty())
            {
                if account.id_token.as_deref() != Some(new_id_token.as_str()) {
                    account.id_token = Some(new_id_token);
                    needs_save = true;
                }
            }
            let issued_at = token_issued_at(&new_tokens.access_token);
            if account.access_token_issued_at != issued_at {
                account.access_token_issued_at = issued_at;
                needs_save = true;
            }
            if account.token_updated_at_ms != obtained_at_ms {
                account.token_updated_at_ms = obtained_at_ms;
                needs_save = true;
            }
            (
                account.refresh_token.clone(),
                account.id_token.clone(),
                account.chatgpt_account_id.clone(),
            )
        };
        if needs_save {
            self.save_to_disk().await?;
        }
        let chatgpt_account_id = chatgpt_account_id.ok_or_else(|| {
            CodexOAuthError::ParseError(
                "无法从刷新后的 token 中提取 chatgpt_account_id".to_string(),
            )
        })?;

        let cached = CachedAccessToken {
            token: new_tokens.access_token.clone(),
            expires_at_ms: compute_expires_at_ms(new_tokens.expires_in),
            obtained_at_ms,
        };

        let last_refresh = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(obtained_at_ms)
            .unwrap_or_else(chrono::Utc::now)
            .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        let refreshed_auth = crate::codex_config::codex_managed_oauth_auth_value(
            &chatgpt_account_id,
            &cached.token,
            stored_id_token.as_deref(),
            &stored_refresh_token,
            &last_refresh,
        );
        if let Err(err) = crate::codex_config::sync_codex_managed_oauth_live_auth_after_refresh(
            account_id,
            &refresh_token,
            &refreshed_auth,
        ) {
            // The manager token remains valid; a later provider write will
            // retry the live synchronization without rolling it back.
            log::warn!(
                "[CodexOAuth] 同步刷新后的 Codex live auth 失败（account={account_id}）: {err}"
            );
        }

        // 在 accounts 读锁下确认账号仍存在，再写缓存：与 remove/clear（持 accounts
        // 写锁并原子清缓存）互斥，杜绝把已删账号的 token 写回缓存。
        {
            let accounts = self.accounts.read().await;
            if !accounts.contains_key(account_id) {
                return Err(CodexOAuthError::AccountNotFound(account_id.to_string()));
            }
            let mut tokens = self.access_tokens.write().await;
            tokens.insert(account_id.to_string(), cached.clone());
        }

        Ok(cached)
    }

    /// 获取写入托管 Codex `auth.json` 所需的完整可刷新 token 束
    /// （access_token + id_token + refresh_token）。
    ///
    /// 与仅返回 access_token 不同：写入 Codex CLI 的 auth.json 必须携带
    /// refresh_token，否则 CLI 在 access_token 过期后无法自刷新（详见托管直连
    /// 场景 “裸跑 codex”）。
    pub(crate) async fn get_valid_token_bundle_for_account(
        &self,
        account_id: &str,
    ) -> Result<ManagedTokenBundle, CodexOAuthError> {
        let _lifecycle = self.lifecycle_lock.read().await;
        self.ensure_account_ready_for_use(account_id).await?;
        let refresh_lock = self.get_refresh_lock(account_id).await;
        let _refresh_guard = refresh_lock.lock().await;

        self.token_bundle_under_lock(account_id, true).await
    }

    async fn token_bundle_under_lock(
        &self,
        account_id: &str,
        use_dsh: bool,
    ) -> Result<ManagedTokenBundle, CodexOAuthError> {
        // Resolve and read every persistent token field while holding the same
        // account generation lock. Otherwise an adoption between these reads
        // can create an invalid A0 + R1/ID1 mixed bundle.
        let cached = if use_dsh {
            self.resolve_valid_cached_token_under_lock(account_id)
                .await?
        } else {
            self.resolve_managed_token_under_lock(account_id).await?
        };

        // A managed bundle is about to overwrite auth.json. Re-read under the
        // same manager generation lock after token resolution so an ambiguous
        // same-account disk generation can never be hidden by a valid cached
        // access token. Keeping this check after resolution also preserves the
        // RefreshTokenInvalid recovery path: the server may disprove manager R0,
        // force-adopt disk R1, and only then produce a safe bundle.
        if let Some(live) = self
            .read_managed_live_auth_refresh_for_account(account_id)
            .await?
        {
            let outcome = self
                .adopt_account_refresh_token_under_lock(
                    account_id,
                    live.refresh_token,
                    live.id_token,
                    live.last_refresh_ms,
                    live.access_token.as_deref().and_then(token_issued_at),
                    RefreshTokenAdoptionMode::TimestampChecked,
                )
                .await?;
            match outcome {
                RefreshTokenAdoptionOutcome::Synchronized { .. }
                | RefreshTokenAdoptionOutcome::ProvablyOlder => {}
                RefreshTokenAdoptionOutcome::Ambiguous => {
                    return Err(Self::ambiguous_live_refresh_error(account_id));
                }
                RefreshTokenAdoptionOutcome::Adopted => {
                    return Err(CodexOAuthError::TokenFetchFailed(format!(
                    "Codex CLI 账号 {account_id} 的磁盘凭据在准备写入期间已刷新；为避免写入混合 token bundle，本次操作已取消，请重试"
                )));
                }
                RefreshTokenAdoptionOutcome::NotManaged => {
                    return Err(CodexOAuthError::AccountNotFound(account_id.to_string()));
                }
            }
        }
        let last_refresh =
            chrono::DateTime::<chrono::Utc>::from_timestamp_millis(cached.obtained_at_ms)
                .unwrap_or_else(chrono::Utc::now)
                .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        let (chatgpt_account_id, id_token, refresh_token) = {
            let accounts = self.accounts.read().await;
            let account = accounts
                .get(account_id)
                .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.to_string()))?;
            (
                account.chatgpt_account_id.clone().ok_or_else(|| {
                    CodexOAuthError::ParseError(
                        "账号缺少 chatgpt_account_id，请重新认证".to_string(),
                    )
                })?,
                account.id_token.clone(),
                account.refresh_token.clone(),
            )
        };
        Ok(ManagedTokenBundle {
            chatgpt_account_id,
            access_token: cached.token,
            id_token,
            refresh_token,
            last_refresh,
        })
    }

    pub(crate) async fn prepare_dsh_grant_removal(
        &self,
        home: &std::path::Path,
        account_id: &str,
    ) -> Result<
        (
            Option<crate::dsh_config::CodexGrantOwner>,
            serde_yaml::Value,
        ),
        crate::error::AppError,
    > {
        let _lifecycle = self.lifecycle_lock.read().await;
        let lock = self.get_refresh_lock(account_id).await;
        let _refresh_guard = lock.lock().await;
        // Detaching is a local operation. Snapshot the grant and only delete
        // generations with known provenance in the subsequent transaction.
        let owner = self
            .accounts
            .read()
            .await
            .get(account_id)
            .and_then(CodexAccountData::dsh_grant_owner);
        let snapshot =
            crate::dsh_config::CodexGrantGuard::acquire_for_binding(home, Some(account_id))?
                .snapshot();
        Ok((owner, snapshot))
    }

    /// Explicit replacement/removal can recover an invalid or foreign native login.
    /// An I/O or synchronization failure must leave the grant available for retry.
    async fn reconcile_outgoing_dsh_grant(
        &self,
        home: &std::path::Path,
        account_id: &str,
        refresh_if_expiring: bool,
        allow_ambiguous_replacement: bool,
    ) -> Result<serde_yaml::Value, CodexOAuthError> {
        let mut guard =
            crate::dsh_config::CodexGrantGuard::acquire_for_binding(home, Some(account_id))
                .map_err(|_| {
                    CodexOAuthError::IoError(
                        "Cannot read the current DSH Codex binding; retry".into(),
                    )
                })?;
        if guard.is_bound_to(account_id) {
            match self
                .resolve_dsh_token_with_grant(
                    account_id,
                    refresh_if_expiring,
                    refresh_if_expiring,
                    &mut guard,
                )
                .await
            {
                Ok(_)
                | Err(CodexOAuthError::ParseError(_))
                | Err(CodexOAuthError::AccountNotFound(_))
                | Err(CodexOAuthError::RefreshTokenInvalid) => {}
                // An explicit switch to a different login can replace this
                // snapshot without importing the disputed previous generation.
                Err(CodexOAuthError::DshGenerationAmbiguous) if allow_ambiguous_replacement => {}
                // Only an explicit bind may replace a destination-conflicted
                // snapshot. Other I/O failures must still abort the transaction.
                Err(CodexOAuthError::DshDestinationChanged) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(guard.snapshot())
    }

    /// Native DSH credentials are authoritative for the explicitly bound account.
    /// The DSH document lock spans read / refresh / write, matching pi-ai's modify().
    async fn resolve_dsh_token_under_lock(
        &self,
        account_id: &str,
        refresh_if_expiring: bool,
        managed_access: bool,
    ) -> Result<Option<CachedAccessToken>, CodexOAuthError> {
        let Some(mut guard) =
            crate::dsh_config::CodexGrantGuard::acquire(account_id).map_err(|_| {
                CodexOAuthError::TokenFetchFailed(
                    "DSH credentials are busy or unavailable; retry".into(),
                )
            })?
        else {
            return Ok(None);
        };
        self.resolve_dsh_token_with_grant(
            account_id,
            refresh_if_expiring,
            managed_access,
            &mut guard,
        )
        .await
    }

    async fn resolve_dsh_token_with_grant(
        &self,
        account_id: &str,
        refresh_if_expiring: bool,
        managed_access: bool,
        guard: &mut crate::dsh_config::CodexGrantGuard,
    ) -> Result<Option<CachedAccessToken>, CodexOAuthError> {
        let mut payload = guard.payload().map_err(|_| {
            CodexOAuthError::ParseError(
                "DSH Codex login is missing or invalid; select an account again".into(),
            )
        })?;
        let string = |key: &str| {
            payload[key]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        let access = string("access")
            .ok_or_else(|| CodexOAuthError::ParseError("Missing DSH access token".into()))?;
        let mut refresh = string("refresh")
            .ok_or_else(|| CodexOAuthError::ParseError("Missing DSH refresh token".into()))?;
        let native_refresh = refresh.clone();
        {
            let pending = self.dsh_pending_sync.read().await;
            if let Some(sync) = pending.get(account_id).filter(|sync| sync.retry_native) {
                if !sync
                    .expected_native_refresh
                    .as_ref()
                    .is_some_and(|(path, predecessor)| {
                        path == guard.path() && predecessor == &native_refresh
                    })
                {
                    return Err(CodexOAuthError::DshDestinationChanged);
                }
            }
        }
        let workspace = string("accountId")
            .ok_or_else(|| CodexOAuthError::ParseError("Missing DSH account identity".into()))?;
        let expires = payload["expires"]
            .as_i64()
            .ok_or_else(|| CodexOAuthError::ParseError("Invalid DSH expiry".into()))?;
        let cli_error = match self
            .read_managed_live_auth_refresh_for_account(account_id)
            .await
        {
            Ok(Some(live)) => {
                let observed_refresh = live.refresh_token.clone();
                let outcome = self
                    .adopt_account_refresh_token_under_lock(
                        account_id,
                        live.refresh_token,
                        live.id_token,
                        live.last_refresh_ms,
                        live.access_token.as_deref().and_then(token_issued_at),
                        RefreshTokenAdoptionMode::TimestampChecked,
                    )
                    .await?;
                if matches!(outcome, RefreshTokenAdoptionOutcome::ProvablyOlder) {
                    // Reconstruct a failed CLI write after restart from an owned,
                    // provably older live generation; never guess for ambiguous tokens.
                    self.dsh_pending_sync
                        .write()
                        .await
                        .entry(account_id.into())
                        .and_modify(|pending| {
                            pending.expected_cli_refresh.clone_from(&observed_refresh)
                        })
                        .or_insert(DshPendingSync {
                            expected_cli_refresh: observed_refresh,
                            retry_native: false,
                            expected_native_refresh: None,
                        });
                }
                None
            }
            Ok(None) => None,
            Err(error) => Some(error),
        };
        let (
            expected_workspace,
            identity,
            old_refresh,
            updated_at_ms,
            managed_issued_at,
            persisted_rotation,
        ) = {
            let accounts = self.accounts.read().await;
            let a = accounts
                .get(account_id)
                .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.into()))?;
            (
                a.chatgpt_account_id.clone(),
                a.id_token
                    .as_deref()
                    .and_then(crate::codex_config::extract_codex_id_token_user_identity),
                a.refresh_token.clone(),
                a.token_updated_at_ms,
                a.access_token_issued_at,
                a.pending_dsh_rotation(guard.path(), &native_refresh),
            )
        };
        if payload["type"].as_str() != Some("oauth")
            || expected_workspace.as_deref() != Some(&workspace)
            || identity.is_none()
            || crate::codex_config::extract_codex_id_token_user_identity(&access) != identity
        {
            return Err(CodexOAuthError::ParseError(
                "DSH account identity changed; select the account again".into(),
            ));
        }
        let claims = parse_jwt_claims(&access)
            .ok_or_else(|| CodexOAuthError::ParseError("Invalid DSH access token".into()))?;
        let token_workspace = claims
            .openai_auth
            .as_ref()
            .and_then(|c| c.chatgpt_account_id.as_deref())
            .or(claims.chatgpt_account_id.as_deref());
        if token_workspace != Some(workspace.as_str()) {
            return Err(CodexOAuthError::ParseError(
                "DSH workspace does not match its token".into(),
            ));
        }
        let issued = claims
            .iat
            .filter(|issued| *issued > 0)
            .ok_or_else(|| CodexOAuthError::ParseError("DSH token has no issue time".into()))?;
        let issued_ms = issued
            .checked_mul(1000)
            .ok_or_else(|| CodexOAuthError::ParseError("Invalid DSH token issue time".into()))?;
        let authenticated_cache = self
            .access_tokens
            .read()
            .await
            .get(account_id)
            .filter(|cached| !cached.is_expiring_soon())
            .cloned();
        if let Some(error) = cli_error {
            if !refresh_if_expiring {
                // Unchanged native credentials need only an ownership snapshot.
                // A differing grant may be the last copy of a rotated token.
                return if refresh == old_refresh {
                    Ok(None)
                } else {
                    Err(error)
                };
            }
            if managed_access {
                return authenticated_cache.map(Some).ok_or(error);
            }
            if expires <= chrono::Utc::now().timestamp_millis() {
                // An expired grant cannot be refreshed while the CLI
                // generation is unknown.
                return Err(error);
            }
            return Ok(Some(CachedAccessToken {
                token: access,
                expires_at_ms: expires,
                obtained_at_ms: issued_ms,
            }));
        }
        let generation_order = managed_issued_at.map(|managed| issued.cmp(&managed));
        if refresh != old_refresh && generation_order != Some(std::cmp::Ordering::Greater) {
            // Tied or missing timestamps require both generations and the exact destination.
            if generation_order != Some(std::cmp::Ordering::Less) && persisted_rotation.is_none() {
                return Err(CodexOAuthError::DshGenerationAmbiguous);
            }
            if !refresh_if_expiring {
                return Ok(None);
            }
            let reconciled = self
                .dsh_reconciled_generations
                .read()
                .await
                .get(&(account_id.into(), guard.path().to_owned()))
                == Some(&native_refresh);
            if !guard.owns_current_generation() && persisted_rotation.is_none() && !reconciled {
                // An older JWT does not prove the refresh grant belongs to this
                // binding. Preserve independent DSH logins until explicit rebind.
                return if managed_access {
                    Ok(None)
                } else {
                    Err(CodexOAuthError::DshGenerationAmbiguous)
                };
            }
            let cached = self.resolve_managed_token_under_lock(account_id).await?;
            let accounts = self.accounts.read().await;
            let account = accounts
                .get(account_id)
                .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.into()))?;
            // Managed refresh may have adopted a different CLI login while awaiting the issuer.
            if account.pending_dsh_rotation(guard.path(), &native_refresh) != persisted_rotation {
                return Err(CodexOAuthError::DshGenerationAmbiguous);
            }
            payload["access"] = serde_json::json!(cached.token);
            payload["refresh"] = serde_json::json!(account.refresh_token);
            payload["expires"] = serde_json::json!(cached.expires_at_ms);
            drop(accounts);
            let expected = self
                .dsh_pending_sync
                .read()
                .await
                .get(account_id)
                .map(|pending| pending.expected_cli_refresh.clone())
                .unwrap_or_else(|| old_refresh.clone());
            self.persist_dsh_refresh(
                account_id,
                &workspace,
                &cached,
                expected,
                (guard.path().to_owned(), native_refresh.clone()),
                || {
                    guard.prepare_legacy_provenance(
                        if persisted_rotation == Some(DshRotation::Managed) {
                            &native_refresh
                        } else {
                            &old_refresh
                        },
                    );
                    guard
                        .save(
                            &payload,
                            persisted_rotation != Some(DshRotation::Independent),
                        )
                        .map_err(|_| {
                            CodexOAuthError::IoError(
                                "Cannot synchronize newer DSH credential".into(),
                            )
                        })
                },
            )
            .await?;
            self.remember_dsh_generation(account_id, guard).await;
            return Ok(Some(cached));
        }
        let mut cached = CachedAccessToken {
            token: access,
            expires_at_ms: expires,
            obtained_at_ms: issued_ms,
        };
        let pending = self.dsh_pending_sync.read().await.get(account_id).cloned();
        let verifying_native_rotation = refresh != old_refresh;
        if !verifying_native_rotation {
            if let (Some(pending), Some(authenticated)) = (&pending, &authenticated_cache) {
                let repair_native = pending.retry_native
                    && token_issued_at(&authenticated.token)
                        .is_some_and(|verified| issued <= verified)
                    && (cached.token != authenticated.token
                        || cached.expires_at_ms != authenticated.expires_at_ms);
                self.persist_dsh_refresh(
                    account_id,
                    &workspace,
                    authenticated,
                    pending.expected_cli_refresh.clone(),
                    (guard.path().to_owned(), native_refresh.clone()),
                    || {
                        if repair_native {
                            payload["access"] = serde_json::json!(authenticated.token);
                            payload["expires"] = serde_json::json!(authenticated.expires_at_ms);
                            guard.prepare_legacy_provenance(&old_refresh);
                            guard.save(&payload, false).map_err(|_| {
                                CodexOAuthError::IoError(
                                    "Cannot retry writing the DSH credential".into(),
                                )
                            })?;
                        }
                        Ok(())
                    },
                )
                .await?;
                self.remember_dsh_generation(account_id, guard).await;
                return Ok(Some(
                    if repair_native
                        || managed_access
                        || (refresh_if_expiring && cached.is_expiring_soon())
                    {
                        authenticated.clone()
                    } else {
                        cached
                    },
                ));
            }
        }
        // A local JWT is only a hint about where to look. Never import its
        // adjacent refresh token until the issuer verifies that token and
        // returns the expected user and workspace.
        let must_exchange = verifying_native_rotation
            || (refresh_if_expiring
                && (cached.is_expiring_soon()
                    || managed_issued_at.is_none()
                    || pending.is_some()
                    || (managed_access && authenticated_cache.is_none())));
        if !must_exchange {
            return Ok(Some(if managed_access {
                authenticated_cache.unwrap_or(cached)
            } else {
                cached
            }));
        }
        let mut sync_expected_refresh = pending
            .map(|pending| pending.expected_cli_refresh)
            .unwrap_or_else(|| old_refresh.clone());
        let mut rotated_by_cc_switch = true;

        let tokens = match self.refresh_with_token(&refresh).await {
            Err(CodexOAuthError::RefreshTokenInvalid)
                if verifying_native_rotation && managed_access =>
            {
                // A different rejected native grant cannot invalidate the
                // manager's independently issued login. Do not rewrite DSH.
                return Ok(None);
            }
            Err(CodexOAuthError::RefreshTokenInvalid) if !verifying_native_rotation => {
                // The native Codex CLI may rotate the same grant outside DSH's lock.
                let live = self
                    .read_managed_live_auth_refresh_for_account(account_id)
                    .await?
                    .filter(|live| live.refresh_token != refresh)
                    .ok_or(CodexOAuthError::RefreshTokenInvalid)?;
                // The predecessor came from the CLI, so its lineage is uncertain.
                rotated_by_cc_switch = false;
                refresh = live.refresh_token;
                // Only recovery consumes a newly observed CLI generation.
                sync_expected_refresh = refresh.clone();
                self.refresh_with_token(&refresh).await?
            }
            result => result?,
        };
        refresh = tokens
            .refresh_token
            .filter(|token| !token.trim().is_empty())
            .unwrap_or(refresh);
        let refreshed_claims = parse_jwt_claims(&tokens.access_token)
            .ok_or_else(|| CodexOAuthError::ParseError("Invalid refreshed DSH token".into()))?;
        let refreshed_workspace = refreshed_claims
            .openai_auth
            .as_ref()
            .and_then(|c| c.chatgpt_account_id.as_deref())
            .or(refreshed_claims.chatgpt_account_id.as_deref());
        let refreshed_id = tokens.id_token.filter(|id| !id.trim().is_empty());
        if refreshed_workspace != Some(workspace.as_str())
            || refreshed_id.as_deref().is_some_and(|id| {
                crate::codex_config::extract_codex_id_token_user_identity(id) != identity
            })
            || crate::codex_config::extract_codex_id_token_user_identity(&tokens.access_token)
                != identity
        {
            return Err(CodexOAuthError::ParseError(
                "Refreshed DSH account identity changed; sign in again".into(),
            ));
        }
        let access_token_issued_at = token_issued_at(&tokens.access_token);
        if verifying_native_rotation && access_token_issued_at.is_none() {
            return Err(CodexOAuthError::ParseError(
                "The issuer did not date the refreshed DSH token".into(),
            ));
        }
        cached.token = tokens.access_token;
        cached.obtained_at_ms = chrono::Utc::now().timestamp_millis();
        cached.expires_at_ms = compute_expires_at_ms(tokens.expires_in);
        payload["access"] = serde_json::json!(cached.token);
        payload["refresh"] = serde_json::json!(refresh);
        payload["expires"] = serde_json::json!(cached.expires_at_ms);
        {
            let mut accounts = self.accounts.write().await;
            let a = accounts
                .get_mut(account_id)
                .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.into()))?;
            let rotation = if rotated_by_cc_switch && native_refresh == old_refresh {
                a.rotate_refresh_token(refresh);
                DshRotation::Managed
            } else {
                a.refresh_token = refresh;
                if rotated_by_cc_switch {
                    DshRotation::ExistingFingerprintOnly
                } else {
                    DshRotation::Independent
                }
            };
            a.record_dsh_write(guard.path(), &native_refresh, rotation);
            a.access_token_issued_at = access_token_issued_at;
            if let Some(id) = refreshed_id {
                a.id_token = Some(id);
            }
            a.token_updated_at_ms = cached.obtained_at_ms.max(updated_at_ms);
        }
        self.access_tokens
            .write()
            .await
            .insert(account_id.into(), cached.clone());
        self.persist_dsh_refresh(
            account_id,
            &workspace,
            &cached,
            sync_expected_refresh,
            (guard.path().to_owned(), native_refresh),
            || {
                guard.prepare_legacy_provenance(&old_refresh);
                guard.save(&payload, rotated_by_cc_switch).map_err(|_| {
                    CodexOAuthError::IoError("Cannot save refreshed DSH credential".into())
                })
            },
        )
        .await?;
        self.remember_dsh_generation(account_id, guard).await;
        Ok(Some(cached))
    }

    async fn remember_dsh_generation(
        &self,
        account_id: &str,
        guard: &crate::dsh_config::CodexGrantGuard,
    ) {
        if let Ok(payload) = guard.payload() {
            if let Some(refresh) = payload["refresh"].as_str() {
                self.dsh_reconciled_generations
                    .write()
                    .await
                    .insert((account_id.into(), guard.path().to_owned()), refresh.into());
            }
        }
    }

    async fn persist_dsh_refresh(
        &self,
        account_id: &str,
        workspace: &str,
        cached: &CachedAccessToken,
        sync_expected_refresh: String,
        expected_native_refresh: (PathBuf, String),
        save_native: impl FnOnce() -> Result<(), CodexOAuthError>,
    ) -> Result<(), CodexOAuthError> {
        self.dsh_pending_sync.write().await.insert(
            account_id.into(),
            DshPendingSync {
                expected_cli_refresh: sync_expected_refresh.clone(),
                retry_native: false,
                expected_native_refresh: Some(expected_native_refresh.clone()),
            },
        );
        // Retain the manager bundle before fallible native writes, and retry
        // every destination even when one write fails.
        let rotated = {
            let mut accounts = self.accounts.write().await;
            let account = accounts
                .get_mut(account_id)
                .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.into()))?;
            let (path, previous) = &expected_native_refresh;
            account.record_dsh_write(path, previous, DshRotation::ExistingFingerprintOnly)
        };
        let manager_save = self.save_to_disk().await;
        let native_save = save_native();
        let cleanup = if rotated && native_save.is_ok() {
            self.clear_pending_native_write(account_id, &expected_native_refresh.0)
                .await
        } else {
            Ok(())
        };
        if let Some(pending) = self.dsh_pending_sync.write().await.get_mut(account_id) {
            pending.retry_native = native_save.is_err();
        }
        let accounts = self.accounts.read().await;
        let account = accounts
            .get(account_id)
            .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.into()))?;
        let last_refresh =
            chrono::DateTime::<chrono::Utc>::from_timestamp_millis(cached.obtained_at_ms)
                .ok_or_else(|| CodexOAuthError::ParseError("Invalid token issue time".into()))?
                .to_rfc3339();
        let auth = crate::codex_config::codex_managed_oauth_auth_value(
            workspace,
            &cached.token,
            account.id_token.as_deref(),
            &account.refresh_token,
            &last_refresh,
        );
        let current_refresh = account.refresh_token.clone();
        drop(accounts);
        let cli_save = crate::codex_config::sync_codex_managed_oauth_live_auth_after_refresh(
            account_id,
            &sync_expected_refresh,
            &auth,
        )
        .map_err(|_| CodexOAuthError::IoError("Cannot synchronize the managed Codex login".into()));
        let cli_synced = match cli_save {
            Ok(true) => Ok(()),
            Ok(false) => {
                // A CAS miss is complete only if the CLI is current or no longer bound.
                let live = self
                    .read_managed_live_auth_refresh_for_account(account_id)
                    .await?;
                if live.is_some_and(|live| live.refresh_token != current_refresh) {
                    Err(CodexOAuthError::TokenFetchFailed(
                        "Codex CLI credential generation changed during DSH synchronization; retry"
                            .into(),
                    ))
                } else {
                    Ok(())
                }
            }
            Err(error) => Err(error),
        };
        if cli_synced.is_ok() {
            // Other writes may still fail. Retry from the generation the CLI reached.
            self.dsh_pending_sync.write().await.insert(
                account_id.into(),
                DshPendingSync {
                    expected_cli_refresh: current_refresh,
                    retry_native: native_save.is_err(),
                    expected_native_refresh: Some(expected_native_refresh),
                },
            );
        }
        manager_save?;
        native_save?;
        cleanup?;
        cli_synced?;
        self.dsh_pending_sync.write().await.remove(account_id);
        Ok(())
    }

    async fn clear_pending_native_write(
        &self,
        account_id: &str,
        path: &std::path::Path,
    ) -> Result<(), CodexOAuthError> {
        let cleared = self
            .accounts
            .write()
            .await
            .get_mut(account_id)
            .and_then(|a| {
                a.pending_dsh_writes
                    .remove(&DshNativeWrite::destination(path))
            })
            .is_some();
        if cleared {
            self.save_to_disk().await?;
        }
        Ok(())
    }

    // Persist before exposing a grant to DSH. Another DSH home can still hold
    // it after a switch, so an unreadable home must not clear this marker.
    async fn record_dsh_participation(&self, account_id: &str) -> Result<(), CodexOAuthError> {
        let _persist = self.storage_lock.lock().await;
        let default = self.resolve_default_account_id().await;
        let mut accounts = self.accounts.write().await;
        let mut store = CodexOAuthStore {
            version: 2,
            accounts: accounts.clone(),
            default_account_id: default,
        };
        let account = store
            .accounts
            .get_mut(account_id)
            .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.to_owned()))?;
        if account.dsh_participant == Some(true) {
            return Ok(());
        }
        account.dsh_participant = Some(true);
        self.write_store(&store)?;
        *accounts = store.accounts;
        Ok(())
    }

    pub(crate) async fn bind_dsh_account(
        &self,
        account_id: &str,
        config: Option<&serde_json::Value>,
        commit: impl FnOnce() -> Result<(), crate::error::AppError>,
    ) -> Result<(), CodexOAuthError> {
        let home = crate::dsh_config::data_dir();
        let _lifecycle = self.lifecycle_lock.read().await;
        let check_home = || {
            if crate::dsh_config::data_dir() != home {
                return Err(CodexOAuthError::DshDestinationChanged);
            }
            Ok(())
        };
        check_home()?;
        let old = crate::dsh_config::codex_binding_at(&home)
            .map_err(|_| CodexOAuthError::ParseError("Cannot read DSH binding".into()))?;
        self.ensure_account_ready_for_use(account_id).await?;
        // Capture the compared generation before releasing the lock that reconciles it.
        // A native refresh after that point must force bind_codex to retry.
        let snapshot = if let Some(old) = old.as_deref() {
            let lock = self.get_refresh_lock(old).await;
            let _guard = lock.lock().await;
            check_home()?;
            self.reconcile_outgoing_dsh_grant(&home, old, old == account_id, old != account_id)
                .await?
        } else {
            crate::dsh_config::CodexGrantGuard::acquire_for_binding(&home, None)
                .map_err(|_| {
                    CodexOAuthError::IoError(
                        "Cannot read the current DSH Codex binding; retry".into(),
                    )
                })?
                .snapshot()
        };
        let lock = self.get_refresh_lock(account_id).await;
        let _guard = lock.lock().await;
        check_home()?;
        // Resolve from the manager/CLI after adoption. This does not mutate DSH,
        // so the snapshot detects only external changes while the bundle is prepared.
        let bundle = self.token_bundle_under_lock(account_id, false).await?;
        let cache = self.access_tokens.read().await;
        let expires = cache
            .get(account_id)
            .ok_or_else(|| CodexOAuthError::TokenFetchFailed("Access token unavailable".into()))?
            .expires_at_ms;
        let payload = serde_json::json!({"type":"oauth","access":bundle.access_token,"refresh":bundle.refresh_token,"expires":expires,"accountId":bundle.chatgpt_account_id});
        drop(cache);
        self.record_dsh_participation(account_id).await?;
        {
            let _home = crate::settings::lock_dsh_home();
            check_home()?;
            crate::dsh_config::bind_codex(
                &home,
                account_id,
                payload,
                old.as_deref(),
                &snapshot,
                config,
                commit,
            )
        }
        .map_err(|error| match error {
            crate::error::AppError::Conflict(message) => CodexOAuthError::IoError(message),
            error @ crate::error::AppError::Localized {
                key: "dsh.providers_shadowed_by_home" | "dsh.provider_diverged",
                ..
            } => CodexOAuthError::IoError(error.to_string()),
            _ => CodexOAuthError::IoError(
                "DSH configuration changed or could not be written; retry".into(),
            ),
        })?;
        // The native files and provider transaction have already committed.
        let destination = crate::dsh_config::codex_credentials_identity(&home);
        if self
            .clear_pending_native_write(account_id, &destination)
            .await
            .is_err()
        {
            log::warn!("Could not persist DSH retry cleanup after binding");
        }
        let mut pending = self.dsh_pending_sync.write().await;
        if let Some(old) = old.as_deref() {
            pending.remove(old);
        }
        pending.remove(account_id);
        Ok(())
    }

    /// 采纳（读回）Codex CLI 轮换后的 refresh_token / id_token。
    ///
    /// 托管账号以「完整 bundle」写入 auth.json 后，Codex CLI 会自行刷新并把新的
    /// refresh_token 回写 auth.json。切换回该 provider 前调用本方法，把盘上的最新
    /// refresh_token 采纳进本地存储，避免用陈腐 token 覆盖 CLI 的有效登录。
    ///
    /// 仅当账号确由本 manager 托管、且值确有变化时才更新并落盘；返回是否更新。
    pub async fn adopt_account_refresh_token(
        &self,
        account_id: &str,
        refresh_token: String,
        id_token: Option<String>,
        last_refresh_ms: Option<i64>,
    ) -> Result<bool, CodexOAuthError> {
        let _lifecycle = self.lifecycle_lock.read().await;
        let refresh_token = refresh_token.trim().to_string();
        if refresh_token.is_empty() {
            return Ok(false);
        }
        // 与该账号的刷新串行化：若一个 refresh 正持旧 refresh_token 在飞，避免它返回后
        // 覆盖我们刚采纳的 CLI 轮换值。
        let refresh_lock = self.get_refresh_lock(account_id).await;
        let _guard = refresh_lock.lock().await;
        self.adopt_account_refresh_token_under_lock(
            account_id,
            refresh_token,
            id_token,
            last_refresh_ms,
            None,
            RefreshTokenAdoptionMode::TimestampChecked,
        )
        .await
        .map(RefreshTokenAdoptionOutcome::state_changed)
    }

    fn ambiguous_live_refresh_error(account_id: &str) -> CodexOAuthError {
        CodexOAuthError::TokenFetchFailed(format!(
            "Codex CLI 账号 {account_id} 的磁盘凭据已变化，但无法安全判断 refresh token 新旧；为避免覆盖或删除有效登录，本次操作已取消。请先在认证中心重新登录该账号；若仍失败，请移除后重新登录"
        ))
    }

    /// Reconcile the same-account Codex CLI refresh generation before a
    /// provider transaction overwrites or removes live auth.json.
    ///
    /// For an existing account, carries the refresh token observed on disk.
    /// Callers compare it immediately before their live write/delete; the external Codex
    /// CLI does not participate in cc-switch's switch lock and may refresh in
    /// the adopt-to-write window.
    pub(crate) async fn prepare_live_auth_for_account_switch_away(
        &self,
        account_id: &str,
    ) -> Result<CodexLiveAuthSwitchGuard, CodexOAuthError> {
        let _lifecycle = self.lifecycle_lock.read().await;
        let refresh_lock = self.get_refresh_lock(account_id).await;
        let _guard = refresh_lock.lock().await;
        if !self.accounts.read().await.contains_key(account_id) {
            self.ensure_account_absent_from_store(account_id).await?;
            return Ok(CodexLiveAuthSwitchGuard::MissingAccount);
        }
        let Some(live) = self
            .read_managed_live_auth_refresh_for_account(account_id)
            .await?
        else {
            return Ok(CodexLiveAuthSwitchGuard::ExistingAccount(None));
        };

        let outcome = self
            .adopt_account_refresh_token_under_lock(
                account_id,
                live.refresh_token.clone(),
                live.id_token,
                live.last_refresh_ms,
                live.access_token.as_deref().and_then(token_issued_at),
                RefreshTokenAdoptionMode::TimestampChecked,
            )
            .await?;

        match outcome {
            RefreshTokenAdoptionOutcome::Synchronized { .. }
            | RefreshTokenAdoptionOutcome::Adopted
            | RefreshTokenAdoptionOutcome::ProvablyOlder => Ok(
                CodexLiveAuthSwitchGuard::ExistingAccount(Some(live.refresh_token)),
            ),
            RefreshTokenAdoptionOutcome::Ambiguous => {
                Err(Self::ambiguous_live_refresh_error(account_id))
            }
            RefreshTokenAdoptionOutcome::NotManaged => {
                Err(CodexOAuthError::AccountNotFound(account_id.to_string()))
            }
        }
    }

    /// Same as `adopt_account_refresh_token`, for callers already holding the
    /// per-account refresh lock.
    async fn adopt_account_refresh_token_under_lock(
        &self,
        account_id: &str,
        refresh_token: String,
        id_token: Option<String>,
        last_refresh_ms: Option<i64>,
        access_token_issued_at: Option<i64>,
        mode: RefreshTokenAdoptionMode,
    ) -> Result<RefreshTokenAdoptionOutcome, CodexOAuthError> {
        let incoming_id_token = id_token.filter(|token| !token.trim().is_empty());
        let mut changed = false;
        let mut material_replaced = false;
        let mut outcome;
        {
            let mut accounts = self.accounts.write().await;
            let Some(account) = accounts.get_mut(account_id) else {
                // 不是本 manager 托管的账号：不接管、不落盘。
                return Ok(RefreshTokenAdoptionOutcome::NotManaged);
            };

            // A manager refresh may already have advanced the token generation
            // while auth.json still contains the older one. Never roll that
            // state back during the preflight/write double-build sequence.
            let refresh_changed = account.refresh_token != refresh_token;
            let id_token_changed = incoming_id_token
                .as_ref()
                .is_some_and(|token| account.id_token.as_deref() != Some(token.as_str()));
            let material_changed = refresh_changed || id_token_changed;
            let manager_was_undated = account.token_updated_at_ms <= 0;
            // Once the manager has a dated generation, any different token
            // material must carry a *strictly newer* live timestamp. Equality is
            // ambiguous at millisecond precision and therefore cannot authorize
            // replacing the manager generation either. Stores upgraded from
            // before generation timestamps existed keep a different live
            // generation ambiguous across retries; only matching material may
            // establish a timestamp. The server-rejected mode is the sole
            // exception because it has disproved the manager generation.
            let observed_order =
                last_refresh_ms.map(|observed| observed.cmp(&account.token_updated_at_ms));
            let should_adopt = material_changed
                && (matches!(mode, RefreshTokenAdoptionMode::RejectedManagerToken)
                    || (!manager_was_undated
                        && matches!(observed_order, Some(std::cmp::Ordering::Greater))));

            if !material_changed {
                outcome = RefreshTokenAdoptionOutcome::Synchronized {
                    state_changed: false,
                };
            } else if should_adopt {
                if refresh_changed {
                    account.pending_dsh_writes.clear();
                    account.refresh_token = refresh_token;
                    account.access_token_issued_at = access_token_issued_at;
                    changed = true;
                    material_replaced = true;
                }
                if let Some(id_token) = incoming_id_token {
                    if account.id_token.as_deref() != Some(id_token.as_str()) {
                        account.id_token = Some(id_token);
                        changed = true;
                        material_replaced = true;
                    }
                }
                outcome = RefreshTokenAdoptionOutcome::Adopted;
            } else if !manager_was_undated
                && matches!(observed_order, Some(std::cmp::Ordering::Less))
            {
                outcome = RefreshTokenAdoptionOutcome::ProvablyOlder;
            } else {
                outcome = RefreshTokenAdoptionOutcome::Ambiguous;
            }

            if matches!(outcome, RefreshTokenAdoptionOutcome::Adopted)
                && matches!(mode, RefreshTokenAdoptionMode::RejectedManagerToken)
            {
                let adopted_at = last_refresh_ms
                    .filter(|observed| *observed > account.token_updated_at_ms)
                    .unwrap_or_else(|| {
                        chrono::Utc::now()
                            .timestamp_millis()
                            .max(account.token_updated_at_ms.saturating_add(1))
                    });
                if account.token_updated_at_ms != adopted_at {
                    account.token_updated_at_ms = adopted_at;
                    changed = true;
                }
            } else if matches!(outcome, RefreshTokenAdoptionOutcome::Adopted) {
                if let Some(observed) = last_refresh_ms {
                    if account.token_updated_at_ms != observed {
                        account.token_updated_at_ms = observed;
                        changed = true;
                    }
                }
            } else if matches!(outcome, RefreshTokenAdoptionOutcome::Synchronized { .. }) {
                if manager_was_undated {
                    // Matching material establishes one generation, so dating
                    // it cannot turn an unresolved R0/R1 conflict into a false
                    // "live is older" decision on the next retry.
                    account.token_updated_at_ms = last_refresh_ms
                        .filter(|observed| *observed > 0)
                        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
                    changed = true;
                } else if let Some(observed) = last_refresh_ms {
                    if observed > account.token_updated_at_ms {
                        account.token_updated_at_ms = observed;
                        changed = true;
                    }
                }
            }
            if !refresh_changed {
                let issued_at = account.access_token_issued_at.max(access_token_issued_at);
                if account.access_token_issued_at != issued_at {
                    account.access_token_issued_at = issued_at;
                    changed = true;
                }
            }
            // 采纳了 CLI 轮换后的 refresh_token：与之配套的旧 access_token 可能已被
            // 服务端提前失效。在同一 accounts 写锁内（accounts -> access_tokens 顺序）
            // 清缓存，避免释放锁后被快路径读到旧 token；下次按新 refresh_token 重取。
            if material_replaced {
                self.access_tokens.write().await.remove(account_id);
            }

            if let RefreshTokenAdoptionOutcome::Synchronized { .. } = outcome {
                outcome = RefreshTokenAdoptionOutcome::Synchronized {
                    state_changed: changed,
                };
            }
        }
        if changed {
            self.save_to_disk().await?;
        }
        Ok(outcome)
    }

    /// 获取默认账号的有效 token
    pub async fn get_valid_token(&self) -> Result<String, CodexOAuthError> {
        match self.resolve_default_account_id().await {
            Some(id) => self.get_valid_token_for_account(&id).await,
            None => Err(CodexOAuthError::AccountNotFound(
                "无可用的 ChatGPT 账号".to_string(),
            )),
        }
    }

    /// 获取默认账号 ID（热路径使用，避免克隆整个账号 HashMap）
    pub async fn default_account_id(&self) -> Option<String> {
        self.resolve_default_account_id().await
    }

    /// 将本地账号 ID 解析为上游 ChatGPT workspace ID。
    pub async fn chatgpt_account_id_for_account(
        &self,
        account_id: &str,
    ) -> Result<String, CodexOAuthError> {
        let accounts = self.accounts.read().await;
        let account = accounts
            .get(account_id)
            .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.to_string()))?;
        account.chatgpt_account_id.clone().ok_or_else(|| {
            CodexOAuthError::ParseError("账号缺少 chatgpt_account_id，请重新认证".to_string())
        })
    }

    // ==================== 多账号管理 ====================

    pub async fn list_accounts(&self) -> Vec<GitHubAccount> {
        let accounts = self.accounts.read().await.clone();
        let default_id = self.resolve_default_account_id().await;
        Self::sorted_accounts(&accounts, default_id.as_deref())
    }

    // Both single removal and logout must decide which native grant to detach
    // before clearing any CLI files. Never hold the settings lock across an await.
    async fn clear_live_accounts(
        &self,
        home: &std::path::Path,
        selected: Option<&str>,
    ) -> Result<(), CodexOAuthError> {
        let accounts = self.accounts.read().await;
        let targets = match selected {
            Some(id) => vec![accounts
                .get_key_value(id)
                .ok_or_else(|| CodexOAuthError::AccountNotFound(id.to_owned()))?],
            None => accounts.iter().collect(),
        };
        let _home = crate::settings::lock_dsh_home();
        if crate::dsh_config::data_dir() != home {
            return Err(CodexOAuthError::DshDestinationChanged);
        }
        let binding = crate::dsh_config::codex_binding_for_accounts(
            home,
            |id| selected.is_none_or(|target| target == id),
            targets
                .iter()
                .all(|(_, account)| account.dsh_participant == Some(false)),
        )
        .map_err(|error| CodexOAuthError::IoError(error.to_string()))?;
        for (id, account) in &targets {
            crate::codex_config::prepare_codex_live_auth_for_managed_account_removal(
                id,
                account.id_token.as_deref(),
            )
            .map_err(|error| CodexOAuthError::TokenFetchFailed(error.to_string()))?;
        }
        let clear_cli = || {
            for (id, _) in &targets {
                crate::codex_config::clear_codex_live_auth_for_managed_account(id)?;
            }
            Ok(())
        };
        if let Some(id) = binding.as_deref() {
            let owner = accounts.get(id).and_then(CodexAccountData::dsh_grant_owner);
            crate::dsh_config::unlink_codex_and_commit(home, id, owner.as_ref(), clear_cli)
        } else {
            clear_cli()
        }
        .map_err(|error| CodexOAuthError::IoError(error.to_string()))
    }

    pub async fn remove_account(&self, account_id: &str) -> Result<(), CodexOAuthError> {
        log::info!("[CodexOAuth] 移除账号: {account_id}");
        let home = crate::dsh_config::data_dir();
        let _lifecycle = self.lifecycle_lock.write().await;
        self.clear_live_accounts(&home, Some(account_id)).await?;

        {
            // 在 accounts 写锁内原子清除该账号的 token 缓存（accounts -> access_tokens
            // 顺序），确保不存在「账号已删但缓存仍在」的窗口。
            let mut accounts = self.accounts.write().await;
            accounts.remove(account_id);
            self.dsh_pending_sync.write().await.remove(account_id);
            self.access_tokens.write().await.remove(account_id);
        }
        {
            let mut locks = self.refresh_locks.write().await;
            locks.remove(account_id);
        }
        self.target_login_generations
            .write()
            .await
            .remove(account_id);
        self.dsh_reconciled_generations
            .write()
            .await
            .retain(|(owner, _), _| owner != account_id);

        {
            let accounts = self.accounts.read().await;
            let mut default = self.default_account_id.write().await;
            if default.as_deref() == Some(account_id) {
                *default = Self::fallback_default_account_id(&accounts);
            }
        }

        self.save_to_disk().await?;
        Ok(())
    }

    pub async fn set_default_account(&self, account_id: &str) -> Result<(), CodexOAuthError> {
        let _lifecycle = self.lifecycle_lock.read().await;
        {
            let accounts = self.accounts.read().await;
            if !accounts.contains_key(account_id) {
                return Err(CodexOAuthError::AccountNotFound(account_id.to_string()));
            }
        }

        {
            let mut default = self.default_account_id.write().await;
            *default = Some(account_id.to_string());
        }

        self.save_to_disk().await?;
        Ok(())
    }

    pub async fn clear_auth(&self) -> Result<(), CodexOAuthError> {
        log::info!("[CodexOAuth] 清除所有认证");

        // Acquire lifecycle before storage. Refresh follows lifecycle(read) ->
        // account mutex -> storage, so this fixed order cannot deadlock and the
        // write guard guarantees no refresh can recreate live/disk state after
        // the clear has committed.
        let home = crate::dsh_config::data_dir();
        let _lifecycle = self.lifecycle_lock.write().await;
        self.clear_live_accounts(&home, None).await?;

        // 与 save_to_disk 共用持久化锁：确保「清内存 + 删文件」相对于并发保存原子，
        // 不会被一个持有旧快照的 save 复活已清除的账号。
        let _persist = self.storage_lock.lock().await;

        {
            // 在 accounts 写锁内原子清除 accounts 与 token 缓存（accounts ->
            // access_tokens 顺序），杜绝「账号已清但缓存仍在」及并发 refresh 回填。
            let mut accounts = self.accounts.write().await;
            accounts.clear();
            self.dsh_pending_sync.write().await.clear();
            self.access_tokens.write().await.clear();
        }
        {
            let mut default = self.default_account_id.write().await;
            *default = None;
        }
        {
            let mut locks = self.refresh_locks.write().await;
            locks.clear();
        }
        self.target_login_generations.write().await.clear();
        self.dsh_reconciled_generations.write().await.clear();
        {
            let mut pending = self.pending_device_codes.write().await;
            self.login_epoch.fetch_add(1, Ordering::AcqRel);
            pending.clear();
        }

        let browsers: Vec<_> = self
            .browser_flows
            .write()
            .await
            .drain()
            .map(|(_, flow)| flow)
            .collect();
        for browser in browsers {
            browser.stop().await;
        }

        if self.storage_path.exists() {
            std::fs::remove_file(&self.storage_path)?;
        }

        Ok(())
    }

    /// 获取认证状态摘要（与 Copilot 的格式保持一致，便于复用前端）
    pub async fn get_status(&self) -> CodexOAuthStatus {
        let accounts_map = self.accounts.read().await.clone();
        let default_id = self.resolve_default_account_id().await;
        let account_list = Self::sorted_accounts(&accounts_map, default_id.as_deref());
        let authenticated = !account_list.is_empty();
        let username = default_id
            .as_ref()
            .and_then(|id| accounts_map.get(id))
            .and_then(|a| a.email.clone())
            .or_else(|| account_list.first().map(|a| a.login.clone()));

        CodexOAuthStatus {
            accounts: account_list,
            default_account_id: default_id,
            authenticated,
            username,
        }
    }

    #[cfg(test)]
    pub(crate) async fn add_test_account_with_access_token(
        &self,
        account_id: &str,
        access_token: &str,
        id_token: Option<&str>,
    ) -> Result<(), CodexOAuthError> {
        self.add_test_account_with_workspace_and_access_token(
            account_id,
            account_id,
            access_token,
            id_token,
        )
        .await
    }

    #[cfg(test)]
    pub(crate) async fn add_test_account_with_user_identity(
        &self,
        account_id: &str,
        access_token: &str,
        subject: &str,
    ) -> Result<(), CodexOAuthError> {
        let id_token = crate::codex_config::test_codex_id_token(subject);
        self.add_test_account_with_access_token(account_id, access_token, Some(&id_token))
            .await
    }

    #[cfg(test)]
    pub(crate) async fn add_test_account_with_workspace_and_access_token(
        &self,
        account_id: &str,
        chatgpt_account_id: &str,
        access_token: &str,
        id_token: Option<&str>,
    ) -> Result<(), CodexOAuthError> {
        let obtained_at_ms = chrono::Utc::now().timestamp_millis();
        let data = CodexAccountData {
            pending_dsh_writes: HashMap::new(),
            account_id: account_id.to_string(),
            chatgpt_account_id: Some(chatgpt_account_id.to_string()),
            email: Some(format!("{account_id}@example.test")),
            refresh_token: "test-refresh-token".to_string(),
            authenticated_at: chrono::Utc::now().timestamp(),
            id_token: id_token.map(|token| token.to_string()),
            token_updated_at_ms: obtained_at_ms,
            access_token_issued_at: token_issued_at(access_token),
            dsh_participant: Some(false),
        };
        {
            let mut accounts = self.accounts.write().await;
            accounts.insert(account_id.to_string(), data);
            self.access_tokens.write().await.insert(
                account_id.to_string(),
                CachedAccessToken {
                    token: access_token.to_string(),
                    expires_at_ms: obtained_at_ms + 3_600_000,
                    obtained_at_ms,
                },
            );
        }
        {
            let mut default = self.default_account_id.write().await;
            if default.is_none() {
                *default = Some(account_id.to_string());
            }
        }
        self.save_to_disk().await?;

        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn test_cache_access_token(&self, account_id: &str, token: &str) {
        assert!(self.accounts.read().await.contains_key(account_id));
        let now = chrono::Utc::now().timestamp_millis();
        self.access_tokens.write().await.insert(
            account_id.to_string(),
            CachedAccessToken {
                token: token.to_string(),
                expires_at_ms: now + 3_600_000,
                obtained_at_ms: now,
            },
        );
    }

    #[cfg(test)]
    pub(crate) async fn test_refresh_token_for_account(&self, account_id: &str) -> Option<String> {
        self.accounts
            .read()
            .await
            .get(account_id)
            .map(|account| account.refresh_token.clone())
    }

    #[cfg(test)]
    pub(crate) async fn test_set_token_updated_at_ms(
        &self,
        account_id: &str,
        token_updated_at_ms: i64,
    ) {
        self.accounts
            .write()
            .await
            .get_mut(account_id)
            .expect("test account present")
            .token_updated_at_ms = token_updated_at_ms;
    }

    // ==================== 内部方法 ====================

    async fn add_account_internal(
        &self,
        chatgpt_account_id: String,
        refresh_token: String,
        email: Option<String>,
        id_token: Option<String>,
        initial_access_token: Option<CachedAccessToken>,
        context: AccountLoginContext<'_>,
    ) -> Result<GitHubAccount, CodexOAuthError> {
        let _lifecycle = self.lifecycle_lock.read().await;
        let target_account_id = context
            .target_account_id
            .map(str::trim)
            .filter(|account_id| !account_id.is_empty())
            .map(str::to_string);
        let replacing_existing = target_account_id.is_some();
        let account_id = target_account_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let refresh_lock = if replacing_existing {
            Some(self.get_refresh_lock(&account_id).await)
        } else {
            None
        };
        let _refresh_guard = match refresh_lock.as_ref() {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        let now = chrono::Utc::now().timestamp();
        let now_ms = chrono::Utc::now().timestamp_millis();

        let dsh_participant = if replacing_existing {
            let accounts = self.accounts.read().await;
            let existing = accounts
                .get(&account_id)
                .ok_or_else(|| CodexOAuthError::AccountNotFound(account_id.clone()))?;
            let expected_workspace = existing
                .chatgpt_account_id
                .as_deref()
                .unwrap_or(existing.account_id.as_str());
            if expected_workspace != chatgpt_account_id {
                return Err(CodexOAuthError::TokenFetchFailed(format!(
                    "重新登录的 ChatGPT workspace 与账号 {account_id} 不一致"
                )));
            }

            let new_id_token = id_token.as_deref().ok_or_else(|| {
                CodexOAuthError::TokenFetchFailed(
                    "重新登录未返回 id_token，原账号保持不变".to_string(),
                )
            })?;
            let existing_subject = existing
                .id_token
                .as_deref()
                .and_then(crate::codex_config::extract_codex_id_token_subject);
            let new_subject = crate::codex_config::extract_codex_id_token_subject(new_id_token);
            let user_identity_matches = match existing_subject.as_deref() {
                Some(existing) if new_subject.as_deref() == Some(existing) => true,
                Some(_) => {
                    return Err(CodexOAuthError::TokenFetchFailed(format!(
                        "重新登录的 ChatGPT 用户与账号 {account_id} 不一致"
                    )));
                }
                None => {
                    let existing_email = existing
                        .email
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty());
                    let new_email = email
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty());
                    matches!(
                        (existing_email, new_email),
                        (Some(existing), Some(new)) if existing.eq_ignore_ascii_case(new)
                    )
                }
            };
            if !user_identity_matches {
                return Err(CodexOAuthError::TokenFetchFailed(format!(
                    "无法确认重新登录的 ChatGPT 用户属于账号 {account_id}，原账号保持不变"
                )));
            }
            existing.dsh_participant
        } else {
            Some(false)
        };

        let data = CodexAccountData {
            pending_dsh_writes: HashMap::new(),
            dsh_participant,
            account_id: account_id.clone(),
            chatgpt_account_id: Some(chatgpt_account_id),
            email,
            refresh_token,
            authenticated_at: now,
            id_token,
            token_updated_at_ms: now_ms,
            access_token_issued_at: initial_access_token
                .as_ref()
                .and_then(|cached| token_issued_at(&cached.token)),
        };

        let account = GitHubAccount::from(&data);

        // Linearize cancel/newer-flow against the actual commit, after waiting
        // for the account lock. Holding both guards through persistence means
        // cancellation cannot report success after this point, while a cancel
        // or newer generation that won the race makes this flow fail closed.
        let _pending_commit_guard = if let Some(device_code) = context.pending_device_code {
            let generations = self.target_login_generations.read().await;
            let mut pending_codes = self.pending_device_codes.write().await;
            let pending = pending_codes
                .get(device_code)
                .ok_or(CodexOAuthError::ExpiredToken)?;
            let generation_matches = match (
                pending.target_account_id.as_deref(),
                pending.target_generation,
            ) {
                (Some(account_id), Some(generation)) => {
                    context.target_account_id == Some(account_id)
                        && context.target_generation == Some(generation)
                        && generations.get(account_id) == Some(&generation)
                }
                (None, None) => {
                    context.target_account_id.is_none() && context.target_generation.is_none()
                }
                _ => false,
            };
            if pending.expires_at_ms <= chrono::Utc::now().timestamp_millis() || !generation_matches
            {
                return Err(CodexOAuthError::ExpiredToken);
            }
            pending_codes.remove(device_code);
            Some((generations, pending_codes))
        } else {
            None
        };

        // Persist a prospective snapshot before publishing new credentials to
        // readers. A failed atomic write therefore leaves the target account
        // and its access-token cache untouched.
        let _persist = self.storage_lock.lock().await;
        let mut persisted_accounts = self.accounts.read().await.clone();
        let new_identity = data
            .id_token
            .as_deref()
            .and_then(crate::codex_config::extract_codex_id_token_user_identity);
        let duplicate_exists = new_identity.as_deref().is_some_and(|new_identity| {
            persisted_accounts
                .iter()
                .filter(|(existing_id, _)| existing_id.as_str() != account_id.as_str())
                .any(|(_, existing)| {
                    existing
                        .chatgpt_account_id
                        .as_deref()
                        .unwrap_or(existing.account_id.as_str())
                        == data
                            .chatgpt_account_id
                            .as_deref()
                            .unwrap_or(data.account_id.as_str())
                        && existing
                            .id_token
                            .as_deref()
                            .and_then(crate::codex_config::extract_codex_id_token_user_identity)
                            .as_deref()
                            == Some(new_identity)
                })
        });
        if duplicate_exists {
            return Err(CodexOAuthError::DuplicateAccount);
        }
        persisted_accounts.insert(account_id.clone(), data.clone());
        let persisted_default = self
            .resolve_default_account_id()
            .await
            .or_else(|| Some(account_id.clone()));
        let store = CodexOAuthStore {
            version: 2,
            accounts: persisted_accounts,
            default_account_id: persisted_default,
        };
        self.write_store(&store)?;

        {
            let mut accounts = self.accounts.write().await;
            accounts.insert(account_id.clone(), data);
            let mut access_tokens = self.access_tokens.write().await;
            if let Some(cached) = initial_access_token {
                access_tokens.insert(account_id.clone(), cached);
            } else {
                access_tokens.remove(&account_id);
            }
        }
        let mut default = self.default_account_id.write().await;
        if default.is_none() {
            *default = Some(account_id);
        }
        Ok(account)
    }

    fn fallback_default_account_id(accounts: &HashMap<String, CodexAccountData>) -> Option<String> {
        accounts
            .iter()
            .max_by(|(id_a, a), (id_b, b)| {
                a.authenticated_at
                    .cmp(&b.authenticated_at)
                    .then_with(|| id_b.cmp(id_a))
            })
            .map(|(id, _)| id.clone())
    }

    fn sorted_accounts(
        accounts: &HashMap<String, CodexAccountData>,
        default_account_id: Option<&str>,
    ) -> Vec<GitHubAccount> {
        let mut list: Vec<GitHubAccount> = accounts.values().map(GitHubAccount::from).collect();
        list.sort_by(|a, b| {
            let a_default = default_account_id == Some(a.id.as_str());
            let b_default = default_account_id == Some(b.id.as_str());
            b_default
                .cmp(&a_default)
                .then_with(|| b.authenticated_at.cmp(&a.authenticated_at))
                .then_with(|| a.login.cmp(&b.login))
        });
        list
    }

    async fn resolve_default_account_id(&self) -> Option<String> {
        let stored = self.default_account_id.read().await.clone();
        let accounts = self.accounts.read().await;

        if let Some(id) = stored {
            if accounts.contains_key(&id) {
                return Some(id);
            }
        }

        Self::fallback_default_account_id(&accounts)
    }

    async fn get_refresh_lock(&self, account_id: &str) -> Arc<Mutex<()>> {
        {
            let locks = self.refresh_locks.read().await;
            if let Some(lock) = locks.get(account_id) {
                return Arc::clone(lock);
            }
        }

        let mut locks = self.refresh_locks.write().await;
        Arc::clone(
            locks
                .entry(account_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// Validate a target binding without refreshing tokens or changing credentials.
    pub(crate) async fn ensure_account_exists(
        &self,
        account_id: &str,
    ) -> Result<(), CodexOAuthError> {
        let _lifecycle = self.lifecycle_lock.read().await;
        if self.accounts.read().await.contains_key(account_id) {
            return Ok(());
        }
        self.ensure_account_absent_from_store(account_id).await?;
        Err(CodexOAuthError::AccountUnavailable(account_id.to_string()))
    }

    // A failed load also leaves the manager empty. Only a valid persisted store
    // can distinguish deletion from unreadable credentials. The caller holds lifecycle_lock.
    async fn ensure_account_absent_from_store(
        &self,
        account_id: &str,
    ) -> Result<(), CodexOAuthError> {
        let _persist = self.storage_lock.lock().await;
        if !self.storage_path.try_exists()? {
            if self.accounts.read().await.is_empty() {
                return Ok(());
            }
            return Err(CodexOAuthError::TokenFetchFailed(
                "Codex 账号存储缺失但内存中仍有账号，请重启应用后重试".to_string(),
            ));
        }
        let raw: serde_json::Value = serde_json::from_str(&fs::read_to_string(&self.storage_path)?)
            .map_err(|error| CodexOAuthError::ParseError(error.to_string()))?;
        if !raw
            .get("accounts")
            .is_some_and(serde_json::Value::is_object)
        {
            return Err(CodexOAuthError::ParseError(
                "Codex 账号存储缺少有效 accounts 字段".to_string(),
            ));
        }
        let store: CodexOAuthStore = serde_json::from_value(raw)
            .map_err(|error| CodexOAuthError::ParseError(error.to_string()))?;
        if !matches!(store.version, 1 | 2)
            || store
                .accounts
                .iter()
                .any(|(key, account)| key.trim().is_empty() || key != &account.account_id)
        {
            return Err(CodexOAuthError::ParseError(
                "Codex 账号存储版本或账号索引无效".to_string(),
            ));
        }
        if store.accounts.contains_key(account_id) {
            return Err(CodexOAuthError::TokenFetchFailed(
                "Codex 账号仍在磁盘存储中，请重启应用后重试".to_string(),
            ));
        }
        Ok(())
    }

    fn write_store_atomic(&self, content: &str) -> Result<(), CodexOAuthError> {
        if let Some(parent) = self.storage_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let parent = self
            .storage_path
            .parent()
            .ok_or_else(|| CodexOAuthError::IoError("无效的存储路径".to_string()))?;
        let file_name = self
            .storage_path
            .file_name()
            .ok_or_else(|| CodexOAuthError::IoError("无效的存储文件名".to_string()))?
            .to_string_lossy()
            .to_string();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp_path = parent.join(format!("{file_name}.tmp.{ts}"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            file.flush()?;

            fs::rename(&tmp_path, &self.storage_path)?;
            fs::set_permissions(&self.storage_path, fs::Permissions::from_mode(0o600))?;
        }

        #[cfg(windows)]
        {
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            file.flush()?;

            if self.storage_path.exists() {
                let _ = fs::remove_file(&self.storage_path);
            }
            fs::rename(&tmp_path, &self.storage_path)?;
        }

        Ok(())
    }

    fn load_from_disk_sync(&self) -> Result<(), CodexOAuthError> {
        if !self.storage_path.exists() {
            return Ok(());
        }

        let content = std::fs::read_to_string(&self.storage_path)?;
        let store: CodexOAuthStore = serde_json::from_str(&content)
            .map_err(|e| CodexOAuthError::ParseError(e.to_string()))?;

        if let Ok(mut accounts) = self.accounts.try_write() {
            *accounts = store.accounts;
            log::info!("[CodexOAuth] 从磁盘加载 {} 个账号", accounts.len());
        }
        if let Ok(mut default) = self.default_account_id.try_write() {
            *default = store.default_account_id;
            if default.is_none() {
                if let Ok(accounts) = self.accounts.try_read() {
                    *default = Self::fallback_default_account_id(&accounts);
                }
            }
        }

        Ok(())
    }

    async fn save_to_disk(&self) -> Result<(), CodexOAuthError> {
        // 串行化「快照 + 写盘」：在持久化锁内取快照，确保并发保存/清除不会用
        // 陈旧快照覆盖，避免已删账号被复活。
        let _persist = self.storage_lock.lock().await;
        let accounts = self.accounts.read().await.clone();
        let default = self.resolve_default_account_id().await;
        self.write_store(&CodexOAuthStore {
            version: 2,
            accounts,
            default_account_id: default,
        })
    }

    fn write_store(&self, store: &CodexOAuthStore) -> Result<(), CodexOAuthError> {
        let content = serde_json::to_string_pretty(store)
            .map_err(|e| CodexOAuthError::ParseError(e.to_string()))?;
        self.write_store_atomic(&content)?;

        log::info!(
            "[CodexOAuth] 保存到磁盘成功（{} 个账号）",
            store.accounts.len()
        );

        Ok(())
    }
}

/// 按磁盘上的账号表给出 `(account_id -> 显示名, 默认账号 id)`（同 [`GitHubAccount::from`]）：托盘同步读状态用。
pub fn labels_on_disk(data_dir: &std::path::Path) -> (HashMap<String, String>, Option<String>) {
    let Ok(content) = fs::read_to_string(data_dir.join("codex_oauth_auth.json")) else {
        return (HashMap::new(), None);
    };
    let Ok(store) = serde_json::from_str::<CodexOAuthStore>(&content) else {
        return (HashMap::new(), None);
    };
    let default_id = store
        .default_account_id
        .filter(|id| store.accounts.contains_key(id))
        .or_else(|| CodexOAuthManager::fallback_default_account_id(&store.accounts));
    let labels = store
        .accounts
        .iter()
        .map(|(id, data)| (id.clone(), GitHubAccount::from(data).login))
        .collect();
    (labels, default_id)
}

/// Codex OAuth 状态摘要
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodexOAuthStatus {
    pub accounts: Vec<GitHubAccount>,
    pub default_account_id: Option<String>,
    pub authenticated: bool,
    pub username: Option<String>,
}

// ==================== 工具函数 ====================

/// 解析 OpenAI Device Code 响应中的 interval 字段
///
/// 服务端可能返回字符串或数字，需要兼容
fn parse_interval(value: Option<&serde_json::Value>) -> u64 {
    let raw = match value {
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(5),
        Some(serde_json::Value::String(s)) => s.parse::<u64>().unwrap_or(5),
        _ => 5,
    };
    raw.max(1) + POLLING_SAFETY_MARGIN_SECS
}

/// 从 expires_in（秒）计算过期时间戳（毫秒）
fn compute_expires_at_ms(expires_in: Option<i64>) -> i64 {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let secs = expires_in.unwrap_or(3600);
    now_ms + secs * 1000
}

/// Whether a failed refresh means the refresh token itself is dead.
///
/// Mirrors Codex CLI: HTTP 401, an explicit OpenAI refresh-token code, or the
/// standard OAuth `invalid_grant` rejection (Codex CLI treats
/// `400 invalid_grant` as permanent too) mean the token is dead. Anything
/// else (a 403 from a CDN/WAF or proxy, 429, 5xx) is transient, so the same
/// refresh token can succeed on a later attempt.
fn refresh_rejection_is_permanent(status: reqwest::StatusCode, error_code: Option<&str>) -> bool {
    status == reqwest::StatusCode::UNAUTHORIZED
        || matches!(
            error_code,
            Some(
                "invalid_grant"
                    | "refresh_token_expired"
                    | "refresh_token_reused"
                    | "refresh_token_invalidated"
            )
        )
}

fn extract_refresh_error_code(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value
        .get("error")
        .and_then(|error| match error {
            serde_json::Value::Object(object) => object.get("code").and_then(|code| code.as_str()),
            serde_json::Value::String(code) => Some(code.as_str()),
            _ => None,
        })
        .or_else(|| value.get("code").and_then(|code| code.as_str()))
        .map(|code| code.to_ascii_lowercase())
}

/// 解析 JWT 中的 claims
fn token_issued_at(token: &str) -> Option<i64> {
    parse_jwt_claims(token)?.iat.filter(|issued| *issued > 0)
}

fn parse_jwt_claims(token: &str) -> Option<IdTokenClaims> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let decoded = URL_SAFE_NO_PAD.decode(parts[1]).ok()?;
    serde_json::from_slice(&decoded).ok()
}

/// 从 token 响应中提取 (chatgpt_account_id, email)
fn extract_account_metadata_from_tokens(
    tokens: &OAuthTokenResponse,
) -> (Option<String>, Option<String>) {
    let mut account_id: Option<String> = None;
    let mut email: Option<String> = None;

    if let Some(id_token) = tokens.id_token.as_deref() {
        if let Some(claims) = parse_jwt_claims(id_token) {
            account_id = claims.chatgpt_account_id.clone().or_else(|| {
                claims
                    .openai_auth
                    .as_ref()
                    .and_then(|a| a.chatgpt_account_id.clone())
            });
            email = claims.email.clone();
        }
    }

    if account_id.is_none() {
        if let Some(claims) = parse_jwt_claims(&tokens.access_token) {
            account_id = claims.chatgpt_account_id.clone().or_else(|| {
                claims
                    .openai_auth
                    .as_ref()
                    .and_then(|a| a.chatgpt_account_id.clone())
            });
            if email.is_none() {
                email = claims.email.clone();
            }
        }
    }

    (account_id, email)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_account_recovery_requires_valid_persisted_state() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        for content in [
            "{broken",
            "{}",
            r#"{"version":2}"#,
            r#"{"version":3,"accounts":{}}"#,
        ] {
            fs::write(&manager.storage_path, content).unwrap();
            assert!(manager
                .prepare_live_auth_for_account_switch_away("missing")
                .await
                .is_err());
            assert!(!matches!(
                manager.ensure_account_exists("missing").await,
                Err(CodexOAuthError::AccountUnavailable(_))
            ));
        }
        fs::write(&manager.storage_path, r#"{"version":2,"accounts":{}}"#).unwrap();
        assert!(matches!(
            manager
                .prepare_live_auth_for_account_switch_away("missing")
                .await,
            Ok(CodexLiveAuthSwitchGuard::MissingAccount)
        ));
        assert!(matches!(
            manager.ensure_account_exists("missing").await,
            Err(CodexOAuthError::AccountUnavailable(_))
        ));

        manager
            .add_test_account_with_access_token("present", "access", None)
            .await
            .unwrap();
        assert!(
            manager.ensure_account_exists("present").await.is_ok(),
            "reauth-required is not removed"
        );
        manager.accounts.write().await.clear();
        assert!(
            manager
                .prepare_live_auth_for_account_switch_away("present")
                .await
                .is_err(),
            "an account still on disk cannot be treated as deleted"
        );
    }

    #[test]
    fn test_parse_interval_number() {
        let v = serde_json::Value::Number(serde_json::Number::from(5));
        assert_eq!(parse_interval(Some(&v)), 5 + POLLING_SAFETY_MARGIN_SECS);
    }

    #[test]
    fn test_parse_interval_string() {
        let v = serde_json::Value::String("10".to_string());
        assert_eq!(parse_interval(Some(&v)), 10 + POLLING_SAFETY_MARGIN_SECS);
    }

    #[test]
    fn test_parse_interval_default() {
        assert_eq!(parse_interval(None), 5 + POLLING_SAFETY_MARGIN_SECS);
    }

    #[test]
    fn test_parse_interval_min() {
        let v = serde_json::Value::Number(serde_json::Number::from(0));
        // 0 应被提升到 1
        assert_eq!(parse_interval(Some(&v)), 1 + POLLING_SAFETY_MARGIN_SECS);
    }

    #[test]
    fn test_compute_expires_at_ms() {
        let result = compute_expires_at_ms(Some(3600));
        let now = chrono::Utc::now().timestamp_millis();
        // 应在未来约 3600 秒处（允许少量误差）
        assert!(result > now + 3500 * 1000);
        assert!(result < now + 3700 * 1000);
    }

    #[test]
    fn test_compute_expires_at_ms_default() {
        let result = compute_expires_at_ms(None);
        let now = chrono::Utc::now().timestamp_millis();
        assert!(result > now);
    }

    #[test]
    fn test_cached_token_expiring_soon() {
        let now = chrono::Utc::now().timestamp_millis();
        // 30 秒后过期 - 在缓冲期内
        let expiring = CachedAccessToken {
            token: "t".to_string(),
            expires_at_ms: now + 30_000,
            obtained_at_ms: now,
        };
        assert!(expiring.is_expiring_soon());

        // 1 小时后过期 - 不在缓冲期内
        let valid = CachedAccessToken {
            token: "t".to_string(),
            expires_at_ms: now + 3_600_000,
            obtained_at_ms: now,
        };
        assert!(!valid.is_expiring_soon());
    }

    #[test]
    fn test_parse_jwt_claims_invalid() {
        assert!(parse_jwt_claims("not-a-jwt").is_none());
        assert!(parse_jwt_claims("only.two").is_none());
    }

    #[test]
    fn test_parse_jwt_claims_valid() {
        // Header: {"alg":"none"}
        // Payload: {"chatgpt_account_id":"acc-123","email":"test@example.com"}
        // Signature: empty
        let header = URL_SAFE_NO_PAD.encode(b"{\"alg\":\"none\"}");
        let payload = URL_SAFE_NO_PAD
            .encode(b"{\"chatgpt_account_id\":\"acc-123\",\"email\":\"test@example.com\"}");
        let jwt = format!("{header}.{payload}.");
        let claims = parse_jwt_claims(&jwt).unwrap();
        assert_eq!(claims.chatgpt_account_id.as_deref(), Some("acc-123"));
        assert_eq!(claims.email.as_deref(), Some("test@example.com"));
    }

    #[test]
    fn test_extract_account_metadata_does_not_use_organization_id() {
        let header = URL_SAFE_NO_PAD.encode(b"{\"alg\":\"none\"}");
        let payload = URL_SAFE_NO_PAD.encode(b"{\"organizations\":[{\"id\":\"org-456\"}]}");
        let jwt = format!("{header}.{payload}.");
        let tokens = OAuthTokenResponse {
            access_token: jwt,
            refresh_token: None,
            id_token: None,
            expires_in: None,
        };

        assert_eq!(extract_account_metadata_from_tokens(&tokens), (None, None));
    }

    #[tokio::test]
    async fn test_manager_save_and_load() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().to_path_buf();

        // Manually inject an account through internal methods
        let account_id = {
            let manager = CodexOAuthManager::new(path.clone());
            let account = manager
                .add_account_internal(
                    "workspace-123".to_string(),
                    "rt-secret".to_string(),
                    Some("user@example.com".to_string()),
                    None,
                    None,
                    AccountLoginContext::default(),
                )
                .await
                .unwrap();
            account.id
        };

        // New manager should load from disk
        let manager2 = CodexOAuthManager::new(path);
        let accounts = manager2.list_accounts().await;
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, account_id);
        assert_eq!(
            manager2
                .chatgpt_account_id_for_account(&account_id)
                .await
                .unwrap(),
            "workspace-123"
        );
    }

    #[tokio::test]
    async fn test_same_workspace_accounts_are_stored_separately() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().to_path_buf();
        let manager = CodexOAuthManager::new(path.clone());

        let first = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "rt-first".to_string(),
                Some("first@example.com".to_string()),
                Some(crate::codex_config::test_codex_id_token("user-a")),
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();
        let second = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "rt-second".to_string(),
                Some("second@example.com".to_string()),
                Some(crate::codex_config::test_codex_id_token("user-b")),
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();

        assert_ne!(first.id, second.id);
        assert_eq!(manager.list_accounts().await.len(), 2);
        assert_eq!(
            manager
                .chatgpt_account_id_for_account(&first.id)
                .await
                .unwrap(),
            "shared-workspace"
        );
        assert_eq!(
            manager
                .chatgpt_account_id_for_account(&second.id)
                .await
                .unwrap(),
            "shared-workspace"
        );

        let accounts = manager.accounts.read().await;
        assert_eq!(accounts.get(&first.id).unwrap().refresh_token, "rt-first");
        assert_eq!(accounts.get(&second.id).unwrap().refresh_token, "rt-second");
        drop(accounts);
        drop(manager);

        let manager = CodexOAuthManager::new(path);
        assert_eq!(manager.list_accounts().await.len(), 2);
        let accounts = manager.accounts.read().await;
        assert_eq!(accounts.get(&first.id).unwrap().refresh_token, "rt-first");
        assert_eq!(accounts.get(&second.id).unwrap().refresh_token, "rt-second");
    }

    #[tokio::test]
    async fn concurrent_duplicate_workspace_and_user_identity_is_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().to_path_buf();
        let manager = CodexOAuthManager::new(path.clone());
        let first_token = crate::codex_config::test_codex_id_token("same-user");
        let second_token = first_token.clone();

        let first = manager.add_account_internal(
            "shared-workspace".to_string(),
            "rt-first".to_string(),
            Some("first@example.com".to_string()),
            Some(first_token),
            None,
            AccountLoginContext::default(),
        );
        let second = manager.add_account_internal(
            "shared-workspace".to_string(),
            "rt-second".to_string(),
            Some("second@example.com".to_string()),
            Some(second_token),
            None,
            AccountLoginContext::default(),
        );
        let (first_result, second_result) = tokio::join!(first, second);

        assert_eq!(
            [first_result.is_ok(), second_result.is_ok()]
                .into_iter()
                .filter(|success| *success)
                .count(),
            1
        );
        assert!(
            matches!(first_result, Err(CodexOAuthError::DuplicateAccount))
                || matches!(second_result, Err(CodexOAuthError::DuplicateAccount))
        );
        assert_eq!(manager.list_accounts().await.len(), 1);
        assert!(manager.refresh_locks.read().await.is_empty());
        drop(manager);

        let reloaded = CodexOAuthManager::new(path);
        assert_eq!(reloaded.list_accounts().await.len(), 1);
    }

    #[tokio::test]
    async fn duplicate_legacy_workspace_and_user_identity_is_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().to_path_buf();
        let manager = CodexOAuthManager::new(path.clone());
        let id_token = crate::codex_config::test_codex_id_token("same-user");
        let legacy = serde_json::json!({
            "version": 1,
            "accounts": {
                "shared-workspace": {
                    "account_id": "shared-workspace",
                    "email": "legacy@example.com",
                    "refresh_token": "rt-legacy",
                    "id_token": id_token,
                    "authenticated_at": 1
                }
            },
            "default_account_id": "shared-workspace"
        });
        manager
            .write_store_atomic(&serde_json::to_string(&legacy).unwrap())
            .unwrap();
        drop(manager);

        let manager = CodexOAuthManager::new(path);
        assert!(matches!(
            manager
                .add_account_internal(
                    "shared-workspace".to_string(),
                    "rt-duplicate".to_string(),
                    Some("current@example.com".to_string()),
                    Some(crate::codex_config::test_codex_id_token("same-user")),
                    None,
                    AccountLoginContext::default(),
                )
                .await,
            Err(CodexOAuthError::DuplicateAccount)
        ));
        assert_eq!(manager.list_accounts().await.len(), 1);
        assert!(manager.refresh_locks.read().await.is_empty());
    }

    #[tokio::test]
    async fn targeted_reauth_rechecks_duplicates_outside_the_target() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        let target = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "rt-legacy".to_string(),
                Some("legacy@example.com".to_string()),
                None,
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();
        let id_token = crate::codex_config::test_codex_id_token("same-user");
        manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "rt-current".to_string(),
                Some("current@example.com".to_string()),
                Some(id_token.clone()),
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();

        assert!(matches!(
            manager
                .add_account_internal(
                    "shared-workspace".to_string(),
                    "rt-targeted".to_string(),
                    Some("legacy@example.com".to_string()),
                    Some(id_token),
                    None,
                    AccountLoginContext {
                        target_account_id: Some(&target.id),
                        ..Default::default()
                    },
                )
                .await,
            Err(CodexOAuthError::DuplicateAccount)
        ));
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get(&target.id)
                .expect("target account remains")
                .refresh_token,
            "rt-legacy"
        );
    }

    #[tokio::test]
    async fn targeted_reauth_updates_account_in_place_and_preserves_binding_id() {
        let temp = tempfile::tempdir().unwrap();
        let mut manager = CodexOAuthManager::new(temp.path().to_path_buf());
        let user_a_id_token = crate::codex_config::test_codex_id_token("user-a");
        let existing = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "rt-old".to_string(),
                Some("user@example.com".to_string()),
                None,
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();

        manager
            .record_dsh_participation(&existing.id)
            .await
            .unwrap();
        let refreshed = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "rt-new".to_string(),
                Some("user@example.com".to_string()),
                Some(user_a_id_token.clone()),
                Some(CachedAccessToken {
                    token: "access-new".to_string(),
                    expires_at_ms: i64::MAX,
                    obtained_at_ms: 42,
                }),
                AccountLoginContext {
                    target_account_id: Some(&existing.id),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        assert_eq!(refreshed.id, existing.id);
        assert_eq!(manager.list_accounts().await.len(), 1);
        let accounts = manager.accounts.read().await;
        let account = accounts.get(&existing.id).unwrap();
        assert_eq!(account.dsh_participant, Some(true));
        assert_eq!(account.refresh_token, "rt-new");
        assert_eq!(account.id_token.as_deref(), Some(user_a_id_token.as_str()));
        drop(accounts);
        assert_eq!(
            manager
                .access_tokens
                .read()
                .await
                .get(&existing.id)
                .map(|token| token.token.as_str()),
            Some("access-new")
        );

        let mismatch = manager
            .add_account_internal(
                "different-workspace".to_string(),
                "rt-wrong".to_string(),
                None,
                Some("id-wrong".to_string()),
                None,
                AccountLoginContext {
                    target_account_id: Some(&existing.id),
                    ..Default::default()
                },
            )
            .await;
        assert!(matches!(
            mismatch,
            Err(CodexOAuthError::TokenFetchFailed(_))
        ));
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get(&existing.id)
                .unwrap()
                .refresh_token,
            "rt-new"
        );

        let other_user = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "rt-other-user".to_string(),
                Some("user@example.com".to_string()),
                Some(crate::codex_config::test_codex_id_token("user-b")),
                None,
                AccountLoginContext {
                    target_account_id: Some(&existing.id),
                    ..Default::default()
                },
            )
            .await;
        assert!(matches!(
            other_user,
            Err(CodexOAuthError::TokenFetchFailed(_))
        ));
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get(&existing.id)
                .unwrap()
                .refresh_token,
            "rt-new"
        );

        // Make the configured store path unwritable as a file. Reauth must not
        // publish the new generation in memory when the atomic write fails.
        manager.storage_path = temp.path().to_path_buf();
        let write_failure = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "rt-uncommitted".to_string(),
                Some("user@example.com".to_string()),
                Some(user_a_id_token),
                Some(CachedAccessToken {
                    token: "access-uncommitted".to_string(),
                    expires_at_ms: i64::MAX,
                    obtained_at_ms: 43,
                }),
                AccountLoginContext {
                    target_account_id: Some(&existing.id),
                    ..Default::default()
                },
            )
            .await;
        assert!(matches!(write_failure, Err(CodexOAuthError::IoError(_))));
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get(&existing.id)
                .unwrap()
                .refresh_token,
            "rt-new"
        );
        assert_eq!(
            manager
                .access_tokens
                .read()
                .await
                .get(&existing.id)
                .map(|token| token.token.as_str()),
            Some("access-new")
        );
    }

    #[tokio::test]
    async fn targeted_reauth_accepts_email_change_for_same_subject() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        let id_token = crate::codex_config::test_codex_id_token("stable-user");
        let existing = manager
            .add_account_internal(
                "workspace".to_string(),
                "refresh-old".to_string(),
                Some("old@example.com".to_string()),
                Some(id_token.clone()),
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();

        manager
            .add_account_internal(
                "workspace".to_string(),
                "refresh-new".to_string(),
                Some("new@example.com".to_string()),
                Some(id_token),
                None,
                AccountLoginContext {
                    target_account_id: Some(&existing.id),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let accounts = manager.accounts.read().await;
        let account = accounts.get(&existing.id).unwrap();
        assert_eq!(account.email.as_deref(), Some("new@example.com"));
        assert_eq!(account.refresh_token, "refresh-new");
    }

    #[tokio::test]
    async fn test_v1_store_stays_quarantined_until_targeted_reauth() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().to_path_buf();
        let manager = CodexOAuthManager::new(path.clone());
        let legacy = serde_json::json!({
            "version": 1,
            "accounts": {
                "legacy-workspace": {
                    "account_id": "legacy-workspace",
                    "email": "legacy@example.com",
                    "refresh_token": "rt-legacy",
                    "id_token": "legacy-id-token",
                    "authenticated_at": 1
                }
            },
            "default_account_id": "legacy-workspace"
        });
        manager
            .write_store_atomic(&serde_json::to_string(&legacy).unwrap())
            .unwrap();
        drop(manager);

        let manager = CodexOAuthManager::new(path.clone());
        let accounts = manager.list_accounts().await;
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, "legacy-workspace");
        assert!(accounts[0].reauth_required);
        assert!(matches!(
            manager
                .chatgpt_account_id_for_account("legacy-workspace")
                .await,
            Err(CodexOAuthError::ParseError(_))
        ));
        assert!(matches!(
            manager
                .get_valid_token_for_account("legacy-workspace")
                .await,
            Err(CodexOAuthError::ParseError(_))
        ));

        let header = URL_SAFE_NO_PAD.encode(b"{\"alg\":\"none\"}");
        let unresolved_payload =
            URL_SAFE_NO_PAD.encode(b"{\"organizations\":[{\"id\":\"org-456\"}]}");
        let unresolved_tokens = OAuthTokenResponse {
            access_token: format!("{header}.{unresolved_payload}."),
            refresh_token: Some("rt-rotated".to_string()),
            id_token: None,
            expires_in: Some(3600),
        };
        {
            let mut stored = manager.accounts.write().await;
            assert!(stored
                .get_mut("legacy-workspace")
                .unwrap()
                .apply_refreshed_tokens(&unresolved_tokens));
        }
        manager.save_to_disk().await.unwrap();
        drop(manager);

        let manager = CodexOAuthManager::new(path.clone());
        assert!(manager
            .chatgpt_account_id_for_account("legacy-workspace")
            .await
            .is_err());
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get("legacy-workspace")
                .unwrap()
                .refresh_token,
            "rt-rotated"
        );

        let payload = URL_SAFE_NO_PAD.encode(
            b"{\"https://api.openai.com/auth\":{\"chatgpt_account_id\":\"actual-workspace\"}}",
        );
        let refreshed_tokens = OAuthTokenResponse {
            access_token: format!("{header}.{payload}."),
            refresh_token: None,
            id_token: None,
            expires_in: Some(3600),
        };
        {
            let mut stored = manager.accounts.write().await;
            assert!(!stored
                .get_mut("legacy-workspace")
                .unwrap()
                .apply_refreshed_tokens(&refreshed_tokens));
        }
        manager.save_to_disk().await.unwrap();
        drop(manager);

        let manager = CodexOAuthManager::new(path);
        assert_eq!(
            manager.default_account_id().await.as_deref(),
            Some("legacy-workspace")
        );
        assert!(manager
            .chatgpt_account_id_for_account("legacy-workspace")
            .await
            .is_err());
        assert!(manager.list_accounts().await[0].reauth_required);
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get("legacy-workspace")
                .unwrap()
                .refresh_token,
            "rt-rotated"
        );

        manager
            .add_account_internal(
                "legacy-workspace".to_string(),
                "rt-reauthenticated".to_string(),
                Some("legacy@example.com".to_string()),
                Some(crate::codex_config::test_codex_id_token("legacy-user")),
                None,
                AccountLoginContext {
                    target_account_id: Some("legacy-workspace"),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            manager
                .chatgpt_account_id_for_account("legacy-workspace")
                .await
                .unwrap(),
            "legacy-workspace"
        );
        assert!(!manager.list_accounts().await[0].reauth_required);
    }

    #[tokio::test]
    async fn test_remove_account() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());

        let first = manager
            .add_account_internal(
                "acc-123".to_string(),
                "rt".to_string(),
                Some("a@example.com".to_string()),
                None,
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();
        let second = manager
            .add_account_internal(
                "acc-456".to_string(),
                "rt2".to_string(),
                Some("b@example.com".to_string()),
                None,
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();

        manager.remove_account(&first.id).await.unwrap();
        let accounts = manager.list_accounts().await;
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, second.id);
    }

    fn synthetic_dsh_access(subject: &str, workspace: &str, issued: i64) -> String {
        format!(
            "{}.{}.fixture",
            URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256"}"#),
            URL_SAFE_NO_PAD.encode(
                serde_json::json!({
                    "sub":subject,"iat":issued,"exp":issued+3600,"chatgpt_account_id":workspace
                })
                .to_string()
            )
        )
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn unreadable_dsh_home_only_blocks_the_shared_account_after_restart() {
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("dsh");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        let dir = home.path().join("manager");
        let manager = CodexOAuthManager::new(dir.clone());
        let now = chrono::Utc::now().timestamp();
        for id in ["bound", "independent", "legacy"] {
            manager
                .add_test_account_with_workspace_and_access_token(
                    id,
                    "shared-workspace",
                    &synthetic_dsh_access(id, "shared-workspace", now - 2),
                    Some(&crate::codex_config::test_codex_id_token(id)),
                )
                .await
                .unwrap();
        }
        manager
            .accounts
            .write()
            .await
            .get_mut("legacy")
            .unwrap()
            .dsh_participant = None;
        manager
            .bind_dsh_account("bound", None, || Ok(()))
            .await
            .unwrap();
        drop(manager);
        // Windows can report a non-directory parent as NotFound. Force both reads to fail.
        for name in [".cc-switch-codex-account", ".credentials.yaml"] {
            std::fs::write(dsh.join(name), [0xff]).unwrap();
        }
        assert!(crate::dsh_config::codex_binding().is_err());
        let manager = CodexOAuthManager::new(dir);
        let access = synthetic_dsh_access("independent", "shared-workspace", now);
        *manager.test_refresh_reply.lock().await = Some((
            "test-refresh-token".into(),
            Ok(OAuthTokenResponse {
                access_token: access.clone(),
                refresh_token: Some("rotated".into()),
                id_token: None,
                expires_in: Some(3600),
            }),
        ));
        for id in ["bound", "legacy"] {
            assert!(matches!(
                manager.get_valid_token_for_account(id).await,
                Err(CodexOAuthError::IoError(_))
            ));
        }
        assert!(manager.test_refresh_reply.lock().await.is_some());
        assert_eq!(
            manager
                .get_valid_token_for_account("independent")
                .await
                .unwrap(),
            access
        );
        let bundle = manager
            .get_valid_token_bundle_for_account("independent")
            .await
            .unwrap();
        assert_eq!(bundle.refresh_token, "rotated");
        for id in ["bound", "legacy"] {
            assert!(matches!(
                manager.remove_account(id).await,
                Err(CodexOAuthError::IoError(_))
            ));
        }
        assert!(matches!(
            manager.clear_auth().await,
            Err(CodexOAuthError::IoError(_))
        ));
        assert_eq!(manager.list_accounts().await.len(), 3);
        manager.remove_account("independent").await.unwrap();
        assert_eq!(manager.list_accounts().await.len(), 2);
        assert_eq!(
            std::fs::read(dsh.join(".credentials.yaml")).unwrap(),
            [0xff]
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn dsh_logout_of_independent_accounts_survives_unreadable_home() {
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("dsh");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        let manager = CodexOAuthManager::new(home.path().join("manager"));
        manager
            .add_test_account_with_access_token("independent", "synthetic", None)
            .await
            .unwrap();
        std::fs::create_dir_all(&dsh).unwrap();
        for name in [".cc-switch-codex-account", ".credentials.yaml"] {
            std::fs::write(dsh.join(name), [0xff]).unwrap();
        }
        // A readable native owner takes precedence over the local participation flag.
        let document = serde_json::json!({"version": 1, "records": {
            "cc-switch/dsh-codex": {"payload": {"accountId": "independent"}}
        }});
        std::fs::write(dsh.join(".credentials.yaml"), document.to_string()).unwrap();
        assert!(matches!(
            manager.clear_auth().await,
            Err(CodexOAuthError::IoError(_))
        ));
        assert_eq!(manager.list_accounts().await.len(), 1);
        std::fs::write(dsh.join(".credentials.yaml"), [0xff]).unwrap();
        manager.clear_auth().await.unwrap();
        assert!(manager.list_accounts().await.is_empty());
        assert_eq!(
            std::fs::read(dsh.join(".credentials.yaml")).unwrap(),
            [0xff]
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn dsh_logout_detaches_orphan_without_deleting_native_login() {
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("dsh");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        let manager = CodexOAuthManager::new(home.path().join("manager"));
        manager
            .add_test_account_with_access_token("local", "synthetic", None)
            .await
            .unwrap();
        std::fs::create_dir_all(&dsh).unwrap();
        std::fs::write(dsh.join(".cc-switch-codex-account"), "gone").unwrap();
        let path = dsh.join(".credentials.yaml");
        let document = serde_json::json!({"version":1,"records":{
            "cc-switch/dsh-codex":{"payload":{"accountId":"gone"}},
            "llm-pi-ai/openai-codex":{"payload":{"refresh":"native-only"}}
        }});
        std::fs::write(&path, document.to_string()).unwrap();
        manager.remove_account("local").await.unwrap();
        assert_eq!(
            crate::dsh_config::codex_binding().unwrap().as_deref(),
            Some("gone")
        );
        manager.clear_auth().await.unwrap();
        assert!(crate::dsh_config::codex_binding().unwrap().is_none());
        let saved: serde_json::Value =
            serde_yaml::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(saved["records"]["cc-switch/dsh-codex"].is_null());
        assert_eq!(
            saved["records"]["llm-pi-ai/openai-codex"],
            document["records"]["llm-pi-ai/openai-codex"]
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn dsh_removal_keeps_original_home_while_waiting_for_refresh() {
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("first");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        let manager = CodexOAuthManager::new(home.path().join("manager"));
        manager
            .add_test_account_with_access_token("local", "synthetic", None)
            .await
            .unwrap();
        let other = home.path().join("second");
        for dir in [&dsh, &other] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(".cc-switch-codex-account"), "local").unwrap();
        }
        for all in [false, true] {
            let guard = manager.lifecycle_lock.read().await;
            let remove = async {
                if all {
                    manager.clear_auth().await
                } else {
                    manager.remove_account("local").await
                }
            };
            tokio::pin!(remove);
            assert!(futures::poll!(&mut remove).is_pending());
            let _changed = crate::test_support::EnvVars::new().set("DSH_HOME", &other);
            drop(guard);
            assert!(matches!(
                remove.await,
                Err(CodexOAuthError::DshDestinationChanged)
            ));
            assert_eq!(manager.list_accounts().await.len(), 1);
            for dir in [&dsh, &other] {
                assert_eq!(
                    crate::dsh_config::codex_binding_at(dir).unwrap().as_deref(),
                    Some("local")
                );
            }
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn dsh_bind_requires_durable_participation_before_sharing() {
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("dsh");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        let manager = CodexOAuthManager::new(home.path().join("manager"));
        manager
            .add_test_account_with_workspace_and_access_token(
                "account",
                "workspace",
                &synthetic_dsh_access("account", "workspace", chrono::Utc::now().timestamp()),
                Some(&crate::codex_config::test_codex_id_token("account")),
            )
            .await
            .unwrap();
        std::fs::remove_file(&manager.storage_path).unwrap();
        std::fs::create_dir(&manager.storage_path).unwrap();
        assert!(matches!(
            manager
                .bind_dsh_account("account", None, || panic!("unexpected commit"))
                .await,
            Err(CodexOAuthError::IoError(_))
        ));
        assert_eq!(
            manager.accounts.read().await["account"].dsh_participant,
            Some(false)
        );
        assert!(!dsh.join(".credentials.yaml").exists());
        assert_eq!(crate::dsh_config::codex_binding().unwrap(), None);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn refreshed_managed_identity_is_verified_before_persistence() {
        let home = crate::test_support::TestHome::new();
        let now = chrono::Utc::now().timestamp();
        for (index, subject, workspace) in [
            (0, "other-user", "fixture-workspace"),
            (1, "fixture-user", "other-workspace"),
            (2, "fixture-user", "fixture-workspace"),
        ] {
            let manager = CodexOAuthManager::new(home.path().join(format!("manager-{index}")));
            manager
                .add_test_account_with_workspace_and_access_token(
                    "fixture-account",
                    "fixture-workspace",
                    &synthetic_dsh_access("fixture-user", "fixture-workspace", now - 2),
                    Some(&crate::codex_config::test_codex_id_token("fixture-user")),
                )
                .await
                .unwrap();
            manager
                .access_tokens
                .write()
                .await
                .remove("fixture-account");
            let before = std::fs::read(&manager.storage_path).unwrap();
            let issued = synthetic_dsh_access(subject, workspace, now);
            *manager.test_refresh_reply.lock().await = Some((
                "test-refresh-token".into(),
                Ok(OAuthTokenResponse {
                    access_token: issued.clone(),
                    refresh_token: Some("fixture-rotated".into()),
                    id_token: None,
                    expires_in: Some(3600),
                }),
            ));
            let result = manager
                .resolve_managed_token_under_lock("fixture-account")
                .await;
            if index < 2 {
                assert!(matches!(result, Err(CodexOAuthError::ParseError(_))));
                assert_eq!(std::fs::read(&manager.storage_path).unwrap(), before);
                assert_eq!(
                    manager.accounts.read().await["fixture-account"].refresh_token,
                    "test-refresh-token"
                );
                assert!(!manager
                    .access_tokens
                    .read()
                    .await
                    .contains_key("fixture-account"));
            } else {
                assert_eq!(result.unwrap().token, issued);
                assert_eq!(
                    manager.accounts.read().await["fixture-account"].refresh_token,
                    "fixture-rotated"
                );
            }
            assert!(manager.test_refresh_reply.lock().await.is_none());
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn dsh_tied_issue_time_retries_only_the_recorded_native_predecessor() {
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("dsh");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        std::fs::create_dir_all(&dsh).unwrap();
        let mut manager = CodexOAuthManager::new(home.path().join("manager"));
        let now = chrono::Utc::now().timestamp();
        let account = "fixture-account";
        let workspace = "fixture-workspace";
        let access = synthetic_dsh_access("fixture-user", workspace, now);
        manager
            .add_test_account_with_workspace_and_access_token(
                account,
                workspace,
                &access,
                Some(&crate::codex_config::test_codex_id_token("fixture-user")),
            )
            .await
            .unwrap();
        *manager.test_refresh_reply.lock().await =
            Some(("unused".into(), Err(CodexOAuthError::RefreshTokenInvalid)));
        std::fs::write(dsh.join(".cc-switch-codex-account"), account).unwrap();
        let path = dsh.join(".credentials.yaml");
        let document = |refresh: &str| {
            serde_json::json!({"version":1,"records":{
            "cc-switch/dsh-codex":{"kind":"grant","payload":{"accountId":account}},
            "llm-pi-ai/openai-codex":{"kind":"grant","payload":{"type":"oauth",
                "access":access,"refresh":refresh,"accountId":workspace,"expires":(now+3600)*1000}}
        }}).to_string()
        };
        let previous = document("native-before");
        let unrelated = document("other-login");
        let cached = manager.access_tokens.read().await[account].clone();
        use crate::dsh_config::codex_refresh_fingerprint;
        for (rotation, rebind) in [
            (DshRotation::ExistingFingerprintOnly, false),
            (DshRotation::Managed, false),
            (DshRotation::Independent, false),
            (DshRotation::ExistingFingerprintOnly, true),
        ] {
            let mut original: serde_json::Value = serde_json::from_str(&previous).unwrap();
            if rotation == DshRotation::Independent {
                original["records"]["cc-switch/dsh-codex"]["payload"]["refreshFingerprint"] =
                    serde_json::json!(codex_refresh_fingerprint("native-before"));
            }
            let previous = original.to_string();
            std::fs::write(&path, &previous).unwrap();
            assert!(matches!(
                manager.get_valid_dsh_token_for_account(account).await,
                Err(CodexOAuthError::DshGenerationAmbiguous)
            ));
            manager
                .accounts
                .write()
                .await
                .get_mut(account)
                .unwrap()
                .record_dsh_write(&path.canonicalize().unwrap(), "native-before", rotation);
            let failed = manager
                .persist_dsh_refresh(
                    account,
                    workspace,
                    &cached,
                    "native-before".into(),
                    (path.canonicalize().unwrap(), "native-before".into()),
                    || Err(CodexOAuthError::IoError("simulated write failure".into())),
                )
                .await;
            assert!(matches!(failed, Err(CodexOAuthError::IoError(_))));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), previous);

            std::fs::write(&path, &unrelated).unwrap();
            assert!(matches!(
                manager.get_valid_dsh_token_for_account(account).await,
                Err(CodexOAuthError::DshDestinationChanged)
            ));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), unrelated);
            std::fs::write(&path, &previous).unwrap();
            if rebind {
                manager = CodexOAuthManager::new(home.path().join("manager"));
                assert!(!std::fs::read_to_string(&manager.storage_path)
                    .unwrap()
                    .contains("native-before"));
                {
                    let other = home.path().join("alternate");
                    std::fs::create_dir_all(&other).unwrap();
                    let _changed = crate::test_support::EnvVars::new().set("DSH_HOME", &other);
                    std::fs::write(other.join(".cc-switch-codex-account"), account).unwrap();
                    std::fs::write(other.join(".credentials.yaml"), &previous).unwrap();
                    assert!(matches!(
                        manager.get_valid_dsh_token_for_account(account).await,
                        Err(CodexOAuthError::DshGenerationAmbiguous)
                    ));
                    assert_eq!(
                        std::fs::read_to_string(other.join(".credentials.yaml")).unwrap(),
                        previous
                    );
                }
                std::fs::write(&path, &unrelated).unwrap();
                assert!(matches!(
                    manager.get_valid_dsh_token_for_account(account).await,
                    Err(CodexOAuthError::DshGenerationAmbiguous)
                ));
                assert_eq!(std::fs::read_to_string(&path).unwrap(), unrelated);
                std::fs::write(&path, &previous).unwrap();
                manager
                    .accounts
                    .write()
                    .await
                    .get_mut(account)
                    .unwrap()
                    .access_token_issued_at = None;
                manager
                    .reconcile_outgoing_dsh_grant(&dsh, account, false, false)
                    .await
                    .unwrap();
                std::fs::write(&path, &unrelated).unwrap();
                assert!(matches!(
                    manager
                        .reconcile_outgoing_dsh_grant(&dsh, account, false, false)
                        .await,
                    Err(CodexOAuthError::DshGenerationAmbiguous)
                ));
                std::fs::write(&path, &previous).unwrap();
                manager = CodexOAuthManager::new(home.path().join("manager"));
                let reply = |expected: &str, next: Option<&str>| {
                    (
                        expected.to_owned(),
                        Ok(OAuthTokenResponse {
                            access_token: access.clone(),
                            refresh_token: next.map(str::to_owned),
                            id_token: None,
                            expires_in: Some(3600),
                        }),
                    )
                };
                // Restart again after managed rotation, before the native retry.
                *manager.test_refresh_reply.lock().await =
                    Some(reply("test-refresh-token", Some("manager-retry")));
                manager
                    .resolve_managed_token_under_lock(account)
                    .await
                    .unwrap();
                manager = CodexOAuthManager::new(home.path().join("manager"));
                *manager.test_refresh_reply.lock().await = Some(reply("manager-retry", None));
                manager
                    .bind_dsh_account(account, None, || Ok(()))
                    .await
                    .unwrap();
            } else {
                manager
                    .get_valid_dsh_token_for_account(account)
                    .await
                    .unwrap();
            }
            let saved: serde_json::Value =
                serde_yaml::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(
                saved["records"]["llm-pi-ai/openai-codex"]["payload"]["refresh"],
                if rebind {
                    "manager-retry"
                } else {
                    "test-refresh-token"
                }
            );
            assert_eq!(
                saved["records"]["cc-switch/dsh-codex"]["payload"]["refreshFingerprint"],
                match rotation {
                    DshRotation::Managed =>
                        serde_json::json!(codex_refresh_fingerprint("test-refresh-token")),
                    DshRotation::Independent =>
                        serde_json::json!(codex_refresh_fingerprint("native-before")),
                    _ if rebind => serde_json::json!(codex_refresh_fingerprint("manager-retry")),
                    _ => serde_json::Value::Null,
                }
            );
            assert!(!manager.dsh_pending_sync.read().await.contains_key(account));
            assert!(!std::fs::read_to_string(&manager.storage_path)
                .unwrap()
                .contains("pending_dsh_writes"));
            assert_eq!(manager.test_refresh_reply.lock().await.is_none(), rebind);
            *manager.test_refresh_reply.lock().await =
                Some(("unused".into(), Err(CodexOAuthError::RefreshTokenInvalid)));
        }

        // A legacy binding has no fingerprint. Checking the older independent
        // grant must leave the snapshot unchanged until an explicit rebind.
        let mut legacy: serde_json::Value = serde_json::from_str(&unrelated).unwrap();
        legacy["records"]["llm-pi-ai/openai-codex"]["payload"]["access"] =
            serde_json::json!(synthetic_dsh_access("fixture-user", workspace, now - 2));
        std::fs::write(&path, legacy.to_string()).unwrap();
        assert!(matches!(
            manager.get_valid_dsh_token_for_account(account).await,
            Err(CodexOAuthError::DshGenerationAmbiguous)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy.to_string());
        manager
            .bind_dsh_account(account, None, || Ok(()))
            .await
            .unwrap();
        assert!(manager.test_refresh_reply.lock().await.is_some());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn dsh_bind_rejects_a_home_change_while_waiting_for_refresh() {
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("second-home");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        std::fs::create_dir_all(&dsh).unwrap();
        let manager = CodexOAuthManager::new(home.path().join("manager"));
        let now = chrono::Utc::now().timestamp();
        manager
            .add_test_account_with_workspace_and_access_token(
                "fixture-account",
                "fixture-workspace",
                &synthetic_dsh_access("fixture-user", "fixture-workspace", now - 1),
                Some(&crate::codex_config::test_codex_id_token("fixture-user")),
            )
            .await
            .unwrap();
        {
            let guard = manager.lifecycle_lock.write().await;
            let bind = manager.bind_dsh_account("fixture-account", None, || Ok(()));
            tokio::pin!(bind);
            assert!(futures::poll!(&mut bind).is_pending());
            let _changed =
                crate::test_support::EnvVars::new().set("DSH_HOME", home.path().join("other-home"));
            drop(guard);
            assert!(matches!(
                bind.await,
                Err(CodexOAuthError::DshDestinationChanged)
            ));
        }
        let lock = manager.get_refresh_lock("fixture-account").await;
        for rebind in [false, true] {
            if rebind {
                std::fs::write(dsh.join(".cc-switch-codex-account"), "fixture-account").unwrap();
                // Reading the old grant would fail before the destination check.
                std::fs::write(dsh.join(".credentials.yaml"), "[").unwrap();
            }
            let guard = lock.lock().await;
            let bind = manager.bind_dsh_account("fixture-account", None, || Ok(()));
            tokio::pin!(bind);
            assert!(futures::poll!(&mut bind).is_pending());
            let other = home.path().join("other-home");
            let _changed = crate::test_support::EnvVars::new().set("DSH_HOME", &other);
            drop(guard);
            assert!(matches!(
                bind.await,
                Err(CodexOAuthError::DshDestinationChanged)
            ));
            assert!(!other.exists());
            assert_eq!(
                std::fs::read_to_string(dsh.join(".credentials.yaml"))
                    .ok()
                    .as_deref(),
                rebind.then_some("[")
            );
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn same_generation_native_retry_stays_bound_to_its_original_path() {
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("second-home");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        std::fs::create_dir_all(&dsh).unwrap();
        let manager = CodexOAuthManager::new(home.path().join("manager"));
        let now = chrono::Utc::now().timestamp();
        manager
            .add_test_account_with_workspace_and_access_token(
                "fixture-account",
                "fixture-workspace",
                &synthetic_dsh_access("fixture-user", "fixture-workspace", now - 1),
                Some(&crate::codex_config::test_codex_id_token("fixture-user")),
            )
            .await
            .unwrap();
        std::fs::write(dsh.join(".cc-switch-codex-account"), "fixture-account").unwrap();
        let path = dsh.join(".credentials.yaml");
        let text = serde_json::json!({"version":1,"records":{
            "cc-switch/dsh-codex":{"kind":"grant","payload":{"accountId":"fixture-account"}},
            "llm-pi-ai/openai-codex":{"kind":"grant","payload":{"type":"oauth",
                "access":synthetic_dsh_access("fixture-user","fixture-workspace",now-2),
                "refresh":"test-refresh-token","accountId":"fixture-workspace","expires":(now+3600)*1000}}
        }}).to_string();
        std::fs::write(&path, &text).unwrap();
        let original = home.path().join("first-home/.credentials.yaml");
        std::fs::create_dir_all(original.parent().unwrap()).unwrap();
        std::fs::write(&original, &text).unwrap();
        let expected_path = original.canonicalize().unwrap();
        manager.dsh_pending_sync.write().await.insert(
            "fixture-account".into(),
            DshPendingSync {
                expected_cli_refresh: "test-refresh-token".into(),
                retry_native: true,
                expected_native_refresh: Some((expected_path.clone(), "test-refresh-token".into())),
            },
        );
        *manager.test_refresh_reply.lock().await =
            Some(("unused".into(), Err(CodexOAuthError::RefreshTokenInvalid)));
        assert!(matches!(
            manager
                .get_valid_dsh_token_for_account("fixture-account")
                .await,
            Err(CodexOAuthError::DshDestinationChanged)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(std::fs::read_to_string(&original).unwrap(), text);
        assert_eq!(
            manager.dsh_pending_sync.read().await["fixture-account"]
                .expected_native_refresh
                .as_ref()
                .unwrap()
                .0,
            expected_path
        );
        assert!(manager.test_refresh_reply.lock().await.is_some());
        let cached = manager
            .access_tokens
            .write()
            .await
            .remove("fixture-account")
            .unwrap();
        assert!(matches!(
            manager
                .get_valid_dsh_token_for_account("fixture-account")
                .await,
            Err(CodexOAuthError::DshDestinationChanged)
        ));
        manager
            .access_tokens
            .write()
            .await
            .insert("fixture-account".into(), cached);
        {
            let mut accounts = manager.accounts.write().await;
            let account = accounts.get_mut("fixture-account").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                let raw = std::path::Path::new(std::ffi::OsStr::from_bytes(b"dsh-\xff"));
                account.record_dsh_write(raw, "previous", DshRotation::Independent);
                let stored = serde_json::to_string(account).unwrap();
                let restored: CodexAccountData = serde_json::from_str(&stored).unwrap();
                assert!(restored
                    .pending_dsh_writes
                    .contains_key(&DshNativeWrite::destination(raw)));
                account.pending_dsh_writes.clear();
            }
            account.record_dsh_write(&expected_path, "previous", DshRotation::Independent);
            account.record_dsh_write(
                &path.canonicalize().unwrap(),
                "other",
                DshRotation::Independent,
            );
        }
        manager
            .bind_dsh_account("fixture-account", None, || {
                // Fail only the cleanup save after the provider commit.
                std::fs::remove_file(&manager.storage_path).unwrap();
                std::fs::create_dir(&manager.storage_path).unwrap();
                Ok(())
            })
            .await
            .unwrap();
        {
            let accounts = manager.accounts.read().await;
            let writes = &accounts["fixture-account"].pending_dsh_writes;
            assert_eq!(writes.len(), 1);
            assert!(writes.contains_key(&DshNativeWrite::destination(&expected_path)));
        }
        assert!(!manager
            .dsh_pending_sync
            .read()
            .await
            .contains_key("fixture-account"));
        assert_eq!(std::fs::read_to_string(&original).unwrap(), text);
        assert!(manager.test_refresh_reply.lock().await.is_some());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn dsh_synthetic_accounts_keep_binding_isolated_across_switch_and_removal() {
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("dsh");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        for profile in ["web", "desktop"] {
            let dir = dsh.join("profiles").join(profile);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("cordis.patch.yml"), "[]\n").unwrap();
        }
        let credentials = dsh.join(".credentials.yaml");
        let unrelated = serde_json::json!({"kind":"key","payload":{"key":"synthetic-other-key"}});
        std::fs::write(
            &credentials,
            serde_json::json!({
                "version": 1, "records": {"unrelated-provider": unrelated}
            })
            .to_string(),
        )
        .unwrap();
        let manager = CodexOAuthManager::new(home.path().join("manager"));
        let now = chrono::Utc::now().timestamp();
        let token = |subject: &str| {
            format!(
                "{}.{}.fixture",
                URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
                URL_SAFE_NO_PAD.encode(
                    serde_json::json!({
                        "sub": subject, "iat": now, "exp": now + 3600,
                        "chatgpt_account_id": "synthetic-shared-workspace"
                    })
                    .to_string()
                )
            )
        };
        for (account, subject) in [
            ("synthetic-a", "synthetic-user-a"),
            ("synthetic-b", "synthetic-user-b"),
        ] {
            manager
                .add_test_account_with_workspace_and_access_token(
                    account,
                    "synthetic-shared-workspace",
                    &token(subject),
                    Some(&crate::codex_config::test_codex_id_token(subject)),
                )
                .await
                .unwrap();
        }
        // Stable, cached fixture grants must never need a real OAuth endpoint.
        *manager.test_refresh_reply.lock().await = Some((
            "test-refresh-token".into(),
            Err(CodexOAuthError::TokenFetchFailed(
                "Unexpected refresh in offline fixture".into(),
            )),
        ));
        let config = serde_json::json!({"name":"Synthetic Codex","models":{}});
        manager
            .bind_dsh_account("synthetic-a", Some(&config), || {
                assert!(matches!(
                    crate::settings::DSH_HOME_LOCK.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                ));
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(
            crate::dsh_config::codex_binding().unwrap().as_deref(),
            Some("synthetic-a")
        );
        assert_eq!(
            manager
                .get_valid_dsh_token_for_account("synthetic-a")
                .await
                .unwrap(),
            token("synthetic-user-a")
        );
        manager.set_default_account("synthetic-b").await.unwrap();
        assert_eq!(
            crate::dsh_config::codex_binding().unwrap().as_deref(),
            Some("synthetic-a")
        );

        manager
            .bind_dsh_account("synthetic-b", Some(&config), || Ok(()))
            .await
            .unwrap();
        assert_eq!(
            crate::dsh_config::codex_binding().unwrap().as_deref(),
            Some("synthetic-b")
        );
        assert_eq!(
            manager
                .get_valid_dsh_token_for_account("synthetic-b")
                .await
                .unwrap(),
            token("synthetic-user-b")
        );
        let bound_b = std::fs::read(&credentials).unwrap();
        manager.remove_account("synthetic-a").await.unwrap();
        assert_eq!(std::fs::read(&credentials).unwrap(), bound_b);
        assert_eq!(
            crate::dsh_config::codex_binding().unwrap().as_deref(),
            Some("synthetic-b")
        );
        manager.remove_account("synthetic-b").await.unwrap();
        assert!(crate::dsh_config::codex_binding().unwrap().is_none());
        assert!(manager.list_accounts().await.is_empty());
        let document: serde_json::Value =
            serde_yaml::from_slice(&std::fs::read(&credentials).unwrap()).unwrap();
        assert_eq!(document["records"]["unrelated-provider"], unrelated);
        assert!(document["records"].get("llm-pi-ai/openai-codex").is_none());
        assert!(
            manager.test_refresh_reply.lock().await.is_some(),
            "offline fixture unexpectedly used the refresh endpoint"
        );
    }

    #[tokio::test]
    async fn adopt_account_refresh_token_syncs_rotated_value() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .add_test_account_with_access_token("acc-1", "access-cached", Some("id-1"))
            .await
            .unwrap();

        // 采纳带有更新 last_refresh 的 Codex CLI 轮换 refresh_token / id_token。
        let manager_updated_at = manager
            .accounts
            .read()
            .await
            .get("acc-1")
            .expect("account present")
            .token_updated_at_ms;
        let changed = manager
            .adopt_account_refresh_token(
                "acc-1",
                "rotated-rt".to_string(),
                Some("id-2".to_string()),
                Some(manager_updated_at.saturating_add(1)),
            )
            .await
            .unwrap();
        assert!(changed, "rotated refresh_token should be adopted");

        // 存储里的 refresh_token / id_token 已更新为盘上（CLI 轮换后）的值。
        {
            let accounts = manager.accounts.read().await;
            let account = accounts.get("acc-1").expect("account present");
            assert_eq!(account.refresh_token, "rotated-rt");
            assert_eq!(account.id_token.as_deref(), Some("id-2"));
        }
        // 采纳后清掉了该账号的缓存 access_token，以便下次按新 refresh_token 重取
        // （因此这里不再用 get_valid_token_bundle_for_account 断言——它会触发联网刷新）。
        assert!(
            !manager.access_tokens.read().await.contains_key("acc-1"),
            "adopt should invalidate the cached access token"
        );

        // 未知账号不接管。
        assert!(!manager
            .adopt_account_refresh_token("acc-unknown", "x".to_string(), None, None)
            .await
            .unwrap());

        // 相同值不算变化。
        assert!(!manager
            .adopt_account_refresh_token("acc-1", "rotated-rt".to_string(), None, None)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn adopt_account_refresh_token_rejects_older_live_generation() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .add_test_account_with_access_token("acc-1", "access-cached", Some("id-1"))
            .await
            .unwrap();

        let manager_updated_at = manager
            .accounts
            .read()
            .await
            .get("acc-1")
            .expect("account present")
            .token_updated_at_ms;
        let changed = manager
            .adopt_account_refresh_token(
                "acc-1",
                "stale-live-refresh".to_string(),
                None,
                Some(manager_updated_at.saturating_sub(1)),
            )
            .await
            .unwrap();

        assert!(!changed, "older live state must not roll the manager back");
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get("acc-1")
                .expect("account present")
                .refresh_token,
            "test-refresh-token"
        );
    }

    #[tokio::test]
    async fn adopt_account_refresh_token_rejects_undated_live_generation() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .add_test_account_with_access_token("acc-1", "access-cached", Some("id-1"))
            .await
            .unwrap();

        let changed = manager
            .adopt_account_refresh_token("acc-1", "ambiguous-live-refresh".to_string(), None, None)
            .await
            .unwrap();

        assert!(
            !changed,
            "an undated live token must not roll back a timestamped manager generation"
        );
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get("acc-1")
                .expect("account present")
                .refresh_token,
            "test-refresh-token"
        );
    }

    #[tokio::test]
    async fn adopt_account_refresh_token_rejects_stale_id_token_with_same_refresh() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .add_test_account_with_access_token("acc-1", "access-cached", Some("id-new"))
            .await
            .unwrap();
        let manager_updated_at = manager
            .accounts
            .read()
            .await
            .get("acc-1")
            .expect("account present")
            .token_updated_at_ms;

        let changed = manager
            .adopt_account_refresh_token(
                "acc-1",
                "test-refresh-token".to_string(),
                Some("id-stale".to_string()),
                Some(manager_updated_at.saturating_sub(1)),
            )
            .await
            .unwrap();

        assert!(!changed);
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get("acc-1")
                .expect("account present")
                .id_token
                .as_deref(),
            Some("id-new")
        );
    }

    #[tokio::test]
    async fn adopt_account_refresh_token_rejects_equal_timestamp_generation() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .add_test_account_with_access_token("acc-1", "access-cached", Some("id-1"))
            .await
            .unwrap();
        let manager_updated_at = manager
            .accounts
            .read()
            .await
            .get("acc-1")
            .expect("account present")
            .token_updated_at_ms;

        let changed = manager
            .adopt_account_refresh_token(
                "acc-1",
                "same-millisecond-refresh".to_string(),
                None,
                Some(manager_updated_at),
            )
            .await
            .unwrap();

        assert!(!changed);
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get("acc-1")
                .expect("account present")
                .refresh_token,
            "test-refresh-token"
        );
    }

    #[tokio::test]
    async fn adopt_account_refresh_token_keeps_legacy_conflict_ambiguous_across_retries() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .add_test_account_with_access_token("acc-1", "access-cached", Some("id-manager"))
            .await
            .unwrap();
        manager
            .accounts
            .write()
            .await
            .get_mut("acc-1")
            .expect("account present")
            .token_updated_at_ms = 0;

        for attempt in 1..=2 {
            let changed = manager
                .adopt_account_refresh_token(
                    "acc-1",
                    "ambiguous-live-refresh".to_string(),
                    Some("id-live".to_string()),
                    Some(1_700_000_000_000),
                )
                .await
                .unwrap();
            assert!(
                !changed,
                "legacy conflict must remain unresolved on attempt {attempt}"
            );
        }

        let accounts = manager.accounts.read().await;
        let account = accounts.get("acc-1").expect("account present");
        assert_eq!(account.refresh_token, "test-refresh-token");
        assert_eq!(account.id_token.as_deref(), Some("id-manager"));
        assert_eq!(
            account.token_updated_at_ms, 0,
            "dating old manager material would make the next retry falsely classify the live token as older"
        );
        drop(accounts);
        assert!(
            manager.access_tokens.read().await.contains_key("acc-1"),
            "an unresolved conflict must not invalidate a valid access token"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn dsh_generation_is_ordered_by_access_token_issuance() {
        use sha2::Digest;
        let home = crate::test_support::TestHome::new();
        let dsh = home.path().join("dsh");
        let _env = crate::test_support::EnvVars::new().set("DSH_HOME", &dsh);
        std::fs::create_dir_all(&dsh).unwrap();
        let manager = CodexOAuthManager::new(home.path().join("manager"));

        let now = chrono::Utc::now().timestamp();
        let token = |issued_at| {
            format!(
                "{}.{}.signature",
                URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256"}"#),
                URL_SAFE_NO_PAD.encode(
                    serde_json::json!({
                        "sub": "fixture-user", "iat": issued_at,
                        "chatgpt_account_id": "fixture-workspace",
                    })
                    .to_string()
                )
            )
        };
        manager
            .add_test_account_with_workspace_and_access_token(
                "fixture-account",
                "fixture-workspace",
                &token(now - 2),
                Some(&crate::codex_config::test_codex_id_token("fixture-user")),
            )
            .await
            .unwrap();
        // The manager received its older token after DSH's newer token was issued.
        manager
            .test_set_token_updated_at_ms("fixture-account", now * 1000)
            .await;
        std::fs::write(dsh.join(".cc-switch-codex-account"), "fixture-account").unwrap();
        let credentials = dsh.join(".credentials.yaml");
        std::fs::write(
            &credentials,
            serde_json::json!({"version":1,"records":{
                "cc-switch/dsh-codex": {"kind":"grant","payload":{"accountId":"fixture-account"}},
                "llm-pi-ai/openai-codex": {"kind":"grant","payload":{
                    "type":"oauth", "access":token(now - 1), "refresh":"native-generation",
                    "accountId":"fixture-workspace","expires":(now + 3600) * 1000
                }}
            }})
            .to_string(),
        )
        .unwrap();

        let native_before = std::fs::read(&credentials).unwrap();
        let manager_before = std::fs::read(&manager.storage_path).ok();
        *manager.test_refresh_reply.lock().await = Some((
            "native-generation".into(),
            Err(CodexOAuthError::RefreshTokenInvalid),
        ));
        assert!(matches!(
            manager
                .get_valid_dsh_token_for_account("fixture-account")
                .await,
            Err(CodexOAuthError::RefreshTokenInvalid)
        ));
        assert_eq!(
            manager.accounts.read().await["fixture-account"].refresh_token,
            "test-refresh-token"
        );

        assert_eq!(std::fs::read(&credentials).unwrap(), native_before);
        assert_eq!(std::fs::read(&manager.storage_path).ok(), manager_before);
        // A permanent rejection of a distinct native grant does not block the
        // still-valid managed login, including after its access cache is cold.
        let managed = manager
            .access_tokens
            .write()
            .await
            .remove("fixture-account")
            .unwrap();
        *manager.test_refresh_reply.lock().await = Some((
            "native-generation".into(),
            Err(CodexOAuthError::RefreshTokenInvalid),
        ));
        {
            let _lock = manager.get_refresh_lock("fixture-account").await;
            // Exercise the native reconciliation branch without using a real
            // OAuth endpoint for the subsequent independent managed refresh.
            assert!(manager
                .resolve_dsh_token_under_lock("fixture-account", true, true)
                .await
                .unwrap()
                .is_none());
        }
        assert_eq!(std::fs::read(&credentials).unwrap(), native_before);
        manager
            .access_tokens
            .write()
            .await
            .insert("fixture-account".into(), managed);

        *manager.test_refresh_reply.lock().await = Some((
            "native-generation".into(),
            Ok(OAuthTokenResponse {
                access_token: token(now - 1),
                refresh_token: Some("native-generation".into()),
                id_token: Some("  ".into()),
                expires_in: Some(3600),
            }),
        ));
        manager
            .get_valid_dsh_token_for_account("fixture-account")
            .await
            .unwrap();
        assert_eq!(
            manager.accounts.read().await["fixture-account"].id_token,
            Some(crate::codex_config::test_codex_id_token("fixture-user"))
        );
        let (owner, _) = manager
            .prepare_dsh_grant_removal(&crate::dsh_config::data_dir(), "fixture-account")
            .await
            .unwrap();
        assert_eq!(owner.unwrap().workspace, "fixture-workspace");
        assert_eq!(
            manager.accounts.read().await["fixture-account"].refresh_token,
            "native-generation"
        );
        assert_eq!(
            manager.accounts.read().await["fixture-account"].access_token_issued_at,
            Some(now - 1)
        );

        let cached = manager
            .get_valid_dsh_token_for_account("fixture-account")
            .await
            .unwrap();
        assert_eq!(cached, token(now - 1));
        let mut document: serde_json::Value =
            serde_yaml::from_slice(&std::fs::read(&credentials).unwrap()).unwrap();
        // Simulate a refresh saved by the manager but not written back to either client.
        let auth = crate::codex_config::codex_managed_oauth_auth_value(
            "fixture-workspace",
            &token(now - 2),
            Some(&crate::codex_config::test_codex_id_token("fixture-user")),
            "test-refresh-token",
            &chrono::DateTime::<chrono::Utc>::from_timestamp(now - 2, 0)
                .unwrap()
                .to_rfc3339(),
        );
        let cli = crate::codex_config::get_codex_auth_path();
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, auth.to_string()).unwrap();
        crate::codex_config::record_codex_managed_oauth_live_auth(&auth, "fixture-account")
            .unwrap();
        let payload = &mut document["records"]["llm-pi-ai/openai-codex"]["payload"];
        payload["access"] = serde_json::json!(token(now - 2));
        payload["refresh"] = serde_json::json!("test-refresh-token");
        std::fs::write(&credentials, document.to_string()).unwrap();
        assert!(matches!(
            manager
                .get_valid_dsh_token_for_account("fixture-account")
                .await,
            Err(CodexOAuthError::DshGenerationAmbiguous)
        ));
        assert_eq!(
            std::fs::read_to_string(&credentials).unwrap(),
            document.to_string()
        );
        // An interrupted write may retry only the exact predecessor observed
        // before refresh, even when native rotation changed the ownership receipt.
        manager.dsh_pending_sync.write().await.insert(
            "fixture-account".into(),
            DshPendingSync {
                expected_cli_refresh: "native-generation".into(),
                retry_native: true,
                expected_native_refresh: Some((
                    credentials.canonicalize().unwrap(),
                    "test-refresh-token".into(),
                )),
            },
        );
        // A pending destination alone cannot identify the current successor.
        assert!(matches!(
            manager
                .get_valid_dsh_token_for_account("fixture-account")
                .await,
            Err(CodexOAuthError::DshGenerationAmbiguous)
        ));
        manager
            .accounts
            .write()
            .await
            .get_mut("fixture-account")
            .unwrap()
            .record_dsh_write(
                &credentials.canonicalize().unwrap(),
                "test-refresh-token",
                DshRotation::ExistingFingerprintOnly,
            );
        manager
            .get_valid_dsh_token_for_account("fixture-account")
            .await
            .unwrap();
        let retried: serde_json::Value =
            serde_yaml::from_slice(&std::fs::read(&credentials).unwrap()).unwrap();
        assert_eq!(
            retried["records"]["llm-pi-ai/openai-codex"]["payload"]["refresh"],
            "native-generation"
        );
        std::fs::write(&credentials, document.to_string()).unwrap();

        // A matching receipt proves this is the old managed generation whose
        // native write was interrupted, rather than an independent login.
        document["records"]["cc-switch/dsh-codex"]["payload"]["refreshFingerprint"] =
            serde_json::json!(format!("{:x}", sha2::Sha256::digest(b"test-refresh-token")));
        std::fs::write(&credentials, document.to_string()).unwrap();
        manager
            .get_valid_dsh_token_for_account("fixture-account")
            .await
            .unwrap();
        let repaired: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&cli).unwrap()).unwrap();
        assert_eq!(repaired["tokens"]["refresh_token"], "native-generation");
        assert!(!manager
            .dsh_pending_sync
            .read()
            .await
            .contains_key("fixture-account"));

        // Also cover an access-token-only rotation whose refresh token stayed the same.
        let mut native: serde_json::Value =
            serde_yaml::from_slice(&std::fs::read(&credentials).unwrap()).unwrap();
        native["records"]["llm-pi-ai/openai-codex"]["payload"]["access"] =
            serde_json::json!(token(now - 2));
        std::fs::write(&credentials, native.to_string()).unwrap();
        manager.dsh_pending_sync.write().await.insert(
            "fixture-account".into(),
            DshPendingSync {
                expected_cli_refresh: "native-generation".into(),
                retry_native: true,
                expected_native_refresh: Some((
                    credentials.canonicalize().unwrap(),
                    "native-generation".into(),
                )),
            },
        );
        manager
            .get_valid_dsh_token_for_account("fixture-account")
            .await
            .unwrap();
        let repaired_native: serde_json::Value =
            serde_yaml::from_slice(&std::fs::read(&credentials).unwrap()).unwrap();
        assert_eq!(
            repaired_native["records"]["llm-pi-ai/openai-codex"]["payload"]["access"],
            cached
        );
        assert!(!manager
            .dsh_pending_sync
            .read()
            .await
            .contains_key("fixture-account"));

        native["records"]["llm-pi-ai/openai-codex"]["payload"]["access"] =
            serde_json::json!(token(now));
        std::fs::write(&credentials, native.to_string()).unwrap();
        manager.dsh_pending_sync.write().await.insert(
            "fixture-account".into(),
            DshPendingSync {
                expected_cli_refresh: "native-generation".into(),
                retry_native: true,
                expected_native_refresh: Some((
                    credentials.canonicalize().unwrap(),
                    "native-generation".into(),
                )),
            },
        );
        assert_eq!(
            manager
                .get_valid_dsh_token_for_account("fixture-account")
                .await
                .unwrap(),
            token(now)
        );
        assert_eq!(
            std::fs::read_to_string(&credentials).unwrap(),
            native.to_string()
        );
        std::fs::write(&credentials, repaired_native.to_string()).unwrap();

        // A broken, independently managed CLI file must not enter DSH recovery.
        let marker = crate::codex_config::get_codex_managed_oauth_live_auth_marker_path();
        let marker_bytes = std::fs::read(&marker).unwrap();
        std::fs::remove_file(&marker).unwrap();
        std::fs::write(&cli, "invalid JSON").unwrap();
        assert!(manager
            .read_managed_live_auth_refresh_for_account("fixture-account")
            .await
            .unwrap()
            .is_none());
        std::fs::write(&marker, marker_bytes).unwrap();
        std::fs::write(&cli, "invalid JSON").unwrap();
        assert_eq!(
            manager
                .get_valid_dsh_token_for_account("fixture-account")
                .await
                .unwrap(),
            cached
        );
        assert!(manager
            .prepare_dsh_grant_removal(&crate::dsh_config::data_dir(), "fixture-account")
            .await
            .is_ok());
        std::fs::write(&cli, repaired.to_string()).unwrap();

        document["records"]["llm-pi-ai/openai-codex"]["payload"]["accountId"] =
            serde_json::json!("different-workspace");
        std::fs::write(&credentials, document.to_string()).unwrap();
        assert!(matches!(
            manager
                .get_valid_dsh_token_for_account("fixture-account")
                .await,
            Err(CodexOAuthError::ParseError(_))
        ));
        assert_eq!(
            manager
                .get_valid_token_for_account("fixture-account")
                .await
                .unwrap(),
            cached
        );
    }

    #[tokio::test]
    async fn rejected_manager_token_adopts_different_disk_token_without_timestamp() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .add_test_account_with_access_token("acc-1", "access-cached", Some("id-manager"))
            .await
            .unwrap();

        let path = temp.path().join(".credentials.yaml");
        {
            let mut accounts = manager.accounts.write().await;
            let account = accounts.get_mut("acc-1").unwrap();
            account.record_dsh_write(&path, "previous", DshRotation::Managed);
            assert_eq!(
                account.pending_dsh_rotation(&path, "previous"),
                Some(DshRotation::Managed)
            );
        }
        let outcome = manager
            .adopt_account_refresh_token_under_lock(
                "acc-1",
                "recovered-live-refresh".to_string(),
                Some("id-live".to_string()),
                None,
                None,
                RefreshTokenAdoptionMode::RejectedManagerToken,
            )
            .await
            .unwrap();

        assert_eq!(outcome, RefreshTokenAdoptionOutcome::Adopted);
        let accounts = manager.accounts.read().await;
        let account = accounts.get("acc-1").expect("account present");
        assert_eq!(account.pending_dsh_rotation(&path, "previous"), None);
        assert!(account.pending_dsh_writes.is_empty());
        assert_eq!(account.refresh_token, "recovered-live-refresh");
        assert_eq!(account.id_token.as_deref(), Some("id-live"));
        assert!(account.token_updated_at_ms > 0);
        drop(accounts);
        assert!(
            !manager.access_tokens.read().await.contains_key("acc-1"),
            "forced recovery must invalidate the cached access token"
        );
    }

    #[tokio::test]
    async fn device_commit_rejects_flow_cleared_during_network_poll() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager.pending_device_codes.write().await.insert(
            "device-auth-id".to_string(),
            PendingDeviceCode {
                user_code: "ABCD-EFGH".to_string(),
                expires_at_ms: chrono::Utc::now().timestamp_millis() + 60_000,
                target_account_id: None,
                target_generation: None,
            },
        );

        manager.clear_auth().await.unwrap();
        let result = manager
            .add_account_internal(
                "acc-after-clear".to_string(),
                "refresh-after-clear".to_string(),
                None,
                None,
                None,
                AccountLoginContext {
                    pending_device_code: Some("device-auth-id"),
                    ..Default::default()
                },
            )
            .await;

        assert!(matches!(result, Err(CodexOAuthError::ExpiredToken)));
        assert!(manager.list_accounts().await.is_empty());
        assert!(!manager.storage_path.exists());
    }

    #[tokio::test]
    async fn device_start_rejects_flow_cleared_during_network_request() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        let login_epoch = manager.login_epoch.load(Ordering::Acquire);

        manager.clear_auth().await.unwrap();
        let result = manager
            .register_pending_device_code(
                "stale-device-auth-id".to_string(),
                "ABCD-EFGH".to_string(),
                chrono::Utc::now().timestamp_millis() + 60_000,
                login_epoch,
                None,
                None,
            )
            .await;

        assert!(matches!(result, Err(CodexOAuthError::ExpiredToken)));
        assert!(manager.pending_device_codes.read().await.is_empty());
    }

    #[tokio::test]
    async fn cancel_device_flow_invalidates_a_pending_commit() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager
            .register_pending_device_code(
                "cancelled-device-auth-id".to_string(),
                "ABCD-EFGH".to_string(),
                chrono::Utc::now().timestamp_millis() + 60_000,
                manager.login_epoch.load(Ordering::Acquire),
                Some("target-account".to_string()),
                None,
            )
            .await
            .unwrap();

        assert!(manager.cancel_device_flow("cancelled-device-auth-id").await);

        assert!(manager.pending_device_codes.read().await.is_empty());
    }

    #[tokio::test]
    async fn cancel_device_flow_invalidates_commit_waiting_for_account_lock() {
        let temp = tempfile::tempdir().unwrap();
        let manager = Arc::new(CodexOAuthManager::new(temp.path().to_path_buf()));
        let existing = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "refresh-original".to_string(),
                Some("user@example.com".to_string()),
                Some(crate::codex_config::test_codex_id_token("user-a")),
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();
        manager
            .target_login_generations
            .write()
            .await
            .insert(existing.id.clone(), 1);
        manager
            .register_pending_device_code(
                "cancelled-waiting-flow".to_string(),
                "ABCD-EFGH".to_string(),
                chrono::Utc::now().timestamp_millis() + 60_000,
                manager.login_epoch.load(Ordering::Acquire),
                Some(existing.id.clone()),
                Some(1),
            )
            .await
            .unwrap();

        let refresh_lock = manager.get_refresh_lock(&existing.id).await;
        let refresh_guard = refresh_lock.lock().await;
        let commit_manager = Arc::clone(&manager);
        let account_id = existing.id.clone();
        let commit = tokio::spawn(async move {
            commit_manager
                .add_account_internal(
                    "shared-workspace".to_string(),
                    "refresh-cancelled".to_string(),
                    Some("user@example.com".to_string()),
                    Some(crate::codex_config::test_codex_id_token("user-a")),
                    None,
                    AccountLoginContext {
                        target_account_id: Some(&account_id),
                        pending_device_code: Some("cancelled-waiting-flow"),
                        target_generation: Some(1),
                    },
                )
                .await
        });

        for _ in 0..100 {
            if Arc::strong_count(&refresh_lock) >= 3 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            Arc::strong_count(&refresh_lock) >= 3,
            "commit did not reach the account lock"
        );

        assert!(manager.cancel_device_flow("cancelled-waiting-flow").await);
        drop(refresh_guard);

        let result = tokio::time::timeout(std::time::Duration::from_secs(1), commit)
            .await
            .expect("commit should finish")
            .expect("commit task should not panic");
        assert!(matches!(result, Err(CodexOAuthError::ExpiredToken)));
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get(&existing.id)
                .unwrap()
                .refresh_token,
            "refresh-original"
        );
    }

    #[tokio::test]
    async fn only_latest_targeted_device_flow_can_commit() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        let existing = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "refresh-original".to_string(),
                Some("user@example.com".to_string()),
                Some(crate::codex_config::test_codex_id_token("user-a")),
                None,
                AccountLoginContext::default(),
            )
            .await
            .unwrap();

        manager
            .target_login_generations
            .write()
            .await
            .insert(existing.id.clone(), 2);
        for (device_code, generation) in [("stale-flow", 1), ("latest-flow", 2)] {
            manager.pending_device_codes.write().await.insert(
                device_code.to_string(),
                PendingDeviceCode {
                    user_code: "ABCD-EFGH".to_string(),
                    expires_at_ms: chrono::Utc::now().timestamp_millis() + 60_000,
                    target_account_id: Some(existing.id.clone()),
                    target_generation: Some(generation),
                },
            );
        }

        let stale = manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "refresh-stale".to_string(),
                Some("user@example.com".to_string()),
                Some(crate::codex_config::test_codex_id_token("user-a")),
                None,
                AccountLoginContext {
                    target_account_id: Some(&existing.id),
                    pending_device_code: Some("stale-flow"),
                    target_generation: Some(1),
                },
            )
            .await;
        assert!(matches!(stale, Err(CodexOAuthError::ExpiredToken)));

        manager
            .add_account_internal(
                "shared-workspace".to_string(),
                "refresh-latest".to_string(),
                Some("user@example.com".to_string()),
                Some(crate::codex_config::test_codex_id_token("user-a")),
                None,
                AccountLoginContext {
                    target_account_id: Some(&existing.id),
                    pending_device_code: Some("latest-flow"),
                    target_generation: Some(2),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            manager
                .accounts
                .read()
                .await
                .get(&existing.id)
                .unwrap()
                .refresh_token,
            "refresh-latest"
        );
    }

    #[tokio::test]
    async fn device_flow_cannot_commit_after_expiry() {
        let temp = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(temp.path().to_path_buf());
        manager.pending_device_codes.write().await.insert(
            "expired-flow".to_string(),
            PendingDeviceCode {
                user_code: "ABCD-EFGH".to_string(),
                expires_at_ms: chrono::Utc::now().timestamp_millis() - 1,
                target_account_id: None,
                target_generation: None,
            },
        );

        let result = manager
            .add_account_internal(
                "workspace".to_string(),
                "refresh".to_string(),
                None,
                Some(crate::codex_config::test_codex_id_token("user")),
                None,
                AccountLoginContext {
                    pending_device_code: Some("expired-flow"),
                    ..Default::default()
                },
            )
            .await;

        assert!(matches!(result, Err(CodexOAuthError::ExpiredToken)));
        assert!(manager.list_accounts().await.is_empty());
    }

    #[test]
    fn refresh_error_code_accepts_openai_error_shapes() {
        assert_eq!(
            extract_refresh_error_code(r#"{"error":{"code":"refresh_token_reused"}}"#).as_deref(),
            Some("refresh_token_reused")
        );
        assert_eq!(
            extract_refresh_error_code(r#"{"error":"refresh_token_expired"}"#).as_deref(),
            Some("refresh_token_expired")
        );
        assert_eq!(
            extract_refresh_error_code(r#"{"code":"REFRESH_TOKEN_INVALIDATED"}"#).as_deref(),
            Some("refresh_token_invalidated")
        );
        assert_eq!(extract_refresh_error_code("not json"), None);
    }

    #[test]
    fn refresh_rejection_is_permanent_only_for_401_or_explicit_codes() {
        use reqwest::StatusCode;
        assert!(refresh_rejection_is_permanent(
            StatusCode::UNAUTHORIZED,
            None
        ));
        assert!(refresh_rejection_is_permanent(
            StatusCode::BAD_REQUEST,
            Some("refresh_token_reused")
        ));
        assert!(refresh_rejection_is_permanent(
            StatusCode::FORBIDDEN,
            Some("refresh_token_invalidated")
        ));
        // A bare 403 (CDN/WAF challenge, proxy) must stay retryable.
        assert!(!refresh_rejection_is_permanent(StatusCode::FORBIDDEN, None));
        assert!(!refresh_rejection_is_permanent(
            StatusCode::TOO_MANY_REQUESTS,
            None
        ));
        assert!(!refresh_rejection_is_permanent(
            StatusCode::INTERNAL_SERVER_ERROR,
            Some("server_error")
        ));
        // 400 invalid_grant is the standard OAuth "refresh token is dead"
        // signal (also classified permanent by Codex CLI); a transient
        // classifier here keeps a genuinely expired login retrying forever.
        assert!(refresh_rejection_is_permanent(
            StatusCode::BAD_REQUEST,
            Some("invalid_grant")
        ));
        // An error code without invalid_grant on 400 stays retryable.
        assert!(!refresh_rejection_is_permanent(
            StatusCode::BAD_REQUEST,
            Some("temporarily_unavailable")
        ));
        assert!(!refresh_rejection_is_permanent(
            StatusCode::BAD_REQUEST,
            None
        ));
    }
}
