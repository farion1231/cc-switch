//! Step Code official Step Plan accounts: cloud-polled OAuth, local store, live switching & quota.

mod models;
pub mod quota;

use std::{
    collections::{BTreeMap, HashMap},
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use reqwest::Method;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::Mutex;

use crate::{
    config::{atomic_write_private, load_json_or_set_aside, resolve_symlink_target},
    error::AppError,
    mcode_config::write_and_commit,
    services::{
        subscription::{CredentialStatus, SubscriptionQuota},
        sync_protocol::sha256_hex,
    },
    stepcode_config::{
        acquire_config_lock, ensure_private_parent, get_stepcode_auth_path,
        get_stepcode_login_state_path, set_stepcode_official_default,
    },
};

pub const PROFILE_CN: &str = "step_plan";
pub const PROFILE_OVERSEA: &str = "step_plan_oversea";

const AUTH_BASE_CN: &str = "https://platform.stepfun.com";
const AUTH_BASE_OVERSEA: &str = "https://platform.stepfun.ai";
const CLI_LOGIN_PREFIX: &str = "/api/stdhttp/v1/cli-login";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_LOGIN_BODY: usize = 64 * 1024;
const STORE_FILENAME: &str = "stepcode_accounts.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepCodeAccount {
    pub id: String,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    pub login: String,
    pub auth_entry: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_state: Option<Value>,
    pub authenticated_at: i64,
    #[serde(default)]
    pub requires_reauth: bool,
    #[serde(skip)]
    quota: Option<(Instant, SubscriptionQuota)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    accounts: BTreeMap<String, StepCodeAccount>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepCodeLoginStart {
    pub flow_id: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepCodeLiveStatus {
    Missing,
    Collected,
    Uncollected,
    Platform,
    Invalid,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepCodeLiveSummary {
    pub status: StepCodeLiveStatus,
    pub account_id: Option<String>,
    pub login: Option<String>,
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepCodeAccountStatus {
    pub accounts: Vec<StepCodeAccount>,
    pub current_account_id: Option<String>,
}

#[derive(Clone)]
struct PendingFlow {
    poll_token: String,
    profile: &'static str,
    auth_base_url: &'static str,
    expires_at: i64,
}

enum LiveAuth {
    Missing,
    Platform,
    Invalid,
    Valid(Box<StepCodeAccount>),
}

pub struct StepCodeAccountManager {
    data_dir: PathBuf,
    store: Mutex<StoreFile>,
    pending: Mutex<HashMap<String, PendingFlow>>,
}

impl StepCodeAccountManager {
    pub fn new(data_dir: PathBuf) -> Self {
        let store = load_json_or_set_aside(&data_dir.join(STORE_FILENAME), "StepCodeAccount");
        Self {
            data_dir,
            store: Mutex::new(store),
            pending: Mutex::new(HashMap::new()),
        }
    }

    pub async fn start_login(&self, profile: Option<&str>) -> Result<StepCodeLoginStart, AppError> {
        let profile = resolve_login_profile(profile)?;
        let base = if profile == PROFILE_OVERSEA {
            AUTH_BASE_OVERSEA
        } else {
            AUTH_BASE_CN
        };
        let mut token_bytes = [0u8; 32];
        SystemRandom::new()
            .fill(&mut token_bytes)
            .map_err(|_| err("Failed to generate random poll token"))?;
        let poll_token: String = token_bytes.iter().map(|b| format!("{b:02x}")).collect();

        let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        let body = json!({
            "profile": profile, "origin": base,
            "client": { "name": "stepcode", "version": "0.1.9", "platform": platform }
        });
        let url = format!("{base}{CLI_LOGIN_PREFIX}/init");
        let payload = send_login_request(&url, Method::POST, &poll_token, Some(&body)).await?;
        let bad = |f| err(format!("Step CLI login init did not return a valid {f}"));

        let flow_id = trimmed(payload.get("flow_id"))
            .filter(|id| valid_id(id, 128, b"._-"))
            .ok_or_else(|| bad("flow_id"))?;
        let interval = payload
            .get("poll_interval_sec")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 1.0)
            .map(|v| (v.round() as u64).clamp(1, 60))
            .ok_or_else(|| bad("poll_interval_sec"))?;
        let expires_at =
            pos_i64_floor(payload.get("expires_at")).ok_or_else(|| bad("expires_at"))?;

        let now = now_secs();
        let mut pending = self.pending.lock().await;
        pending.retain(|_, f| f.expires_at > now);
        let flow = PendingFlow {
            poll_token,
            profile,
            auth_base_url: base,
            expires_at,
        };
        pending.insert(flow_id.clone(), flow);
        Ok(StepCodeLoginStart {
            verification_uri: format!("{base}/cli-login-remote?flow_id={flow_id}"),
            flow_id,
            interval,
            expires_in: expires_at.saturating_sub(now).max(1) as u64,
        })
    }

    pub async fn poll_login(&self, flow_id: &str) -> Result<Option<StepCodeAccount>, AppError> {
        let flow = {
            let mut pending = self.pending.lock().await;
            let Some(flow) = pending.get(flow_id).cloned() else {
                return Err(login_expired());
            };
            if now_secs() >= flow.expires_at {
                pending.remove(flow_id);
                return Err(AppError::localized(
                    "stepcode.account.login_timeout",
                    "等待登录超时，请重新添加账号",
                    "Timed out waiting for sign-in. Start again.",
                ));
            }
            flow
        };

        let url = format!("{}{CLI_LOGIN_PREFIX}/poll/{flow_id}", flow.auth_base_url);
        let payload = send_login_request(&url, Method::GET, &flow.poll_token, None).await?;
        match trimmed(payload.get("state")).as_deref() {
            Some("pending") => Ok(None),
            Some("failed") => {
                self.pending.lock().await.remove(flow_id);
                let (k, zh, en) = if trimmed(payload.get("reason")).as_deref() == Some("denied") {
                    (
                        "stepcode.account.login_denied",
                        "登录请求已被拒绝",
                        "Sign-in was denied.",
                    )
                } else {
                    (
                        "stepcode.account.login_failed",
                        "Step Plan 登录失败，请重试",
                        "Step Plan sign-in failed. Please try again.",
                    )
                };
                Err(AppError::localized(k, zh, en))
            }
            Some("ready") => self.finish_login(flow_id, &flow, &payload).await.map(Some),
            other => Err(err(format!(
                "Step CLI login poll returned unknown state: {}",
                other.unwrap_or_default()
            ))),
        }
    }

    async fn finish_login(
        &self,
        flow_id: &str,
        flow: &PendingFlow,
        payload: &Value,
    ) -> Result<StepCodeAccount, AppError> {
        let account = build_ready_account(payload, flow.profile)?;
        let mut store = self.store.lock().await;
        {
            let mut pending = self.pending.lock().await;
            let still_pending = pending.get(flow_id).is_some_and(|current| {
                current.poll_token == flow.poll_token && now_secs() < current.expires_at
            });
            if !still_pending {
                return Err(login_expired());
            }
            pending.remove(flow_id);
        }
        let mut updated = store.clone();
        updated.accounts.insert(account.id.clone(), account.clone());
        let is_current_account =
            |live| matches!(live, LiveAuth::Valid(active) if active.id == account.id);
        if is_current_account(read_live_auth()) {
            // Even on first collection, sync_live would otherwise restore the old credentials.
            // Recheck the account under the native lock without changing the default provider.
            write_native_step_auth(
                &account,
                |live| Ok(is_current_account(live)),
                || self.persist(&mut updated),
            )?;
        } else {
            self.persist(&mut updated)?;
        }
        *store = updated;
        Ok(account)
    }

    pub async fn cancel_login(&self, flow_id: &str) -> bool {
        self.pending.lock().await.remove(flow_id).is_some()
    }

    pub async fn status(&self) -> Result<StepCodeAccountStatus, AppError> {
        let mut store = self.store.lock().await;
        let current_account_id = self.sync_live(&mut store, &read_live_auth())?;
        Ok(StepCodeAccountStatus {
            accounts: sorted_accounts(&store),
            current_account_id,
        })
    }

    pub async fn list_accounts(&self) -> Vec<StepCodeAccount> {
        let store = self.store.lock().await;
        sorted_accounts(&store)
    }

    pub async fn active_account_id(&self) -> Option<String> {
        let store = self.store.lock().await;
        match read_live_auth() {
            LiveAuth::Valid(a) if store.accounts.contains_key(&a.id) => Some(a.id),
            _ => None,
        }
    }

    pub async fn live_summary(&self) -> Result<StepCodeLiveSummary, AppError> {
        let mut store = self.store.lock().await;
        let live = read_live_auth();
        self.sync_live(&mut store, &live)?;
        let (status, acct) = match live {
            LiveAuth::Missing => (StepCodeLiveStatus::Missing, None),
            LiveAuth::Platform => (StepCodeLiveStatus::Platform, None),
            LiveAuth::Invalid => (StepCodeLiveStatus::Invalid, None),
            LiveAuth::Valid(a) => {
                let s = if store.accounts.contains_key(&a.id) {
                    StepCodeLiveStatus::Collected
                } else {
                    StepCodeLiveStatus::Uncollected
                };
                (s, Some(*a))
            }
        };
        Ok(StepCodeLiveSummary {
            status,
            account_id: acct.as_ref().map(|a| a.id.clone()),
            login: acct.as_ref().map(|a| a.login.clone()),
            profile: acct.map(|a| a.profile),
        })
    }

    pub async fn import_current(&self) -> Result<StepCodeAccount, AppError> {
        let mut store = self.store.lock().await;
        let mut account = match read_live_auth() {
            LiveAuth::Valid(a) => *a,
            LiveAuth::Missing | LiveAuth::Platform => {
                return Err(AppError::localized(
                    "stepcode.account.not_logged_in",
                    "Step Code 当前没有登录 Step Plan 账号",
                    "Step Code is not signed in to a Step Plan account.",
                ));
            }
            LiveAuth::Invalid => {
                return Err(AppError::localized(
                    "stepcode.account.invalid_auth",
                    "Step Code 当前凭据格式无效或不是 Step Plan OAuth 登录",
                    "Step Code credential is invalid or not a Step Plan OAuth sign-in.",
                ));
            }
        };
        account.login_state = read_live_login_state(&account.profile);
        if let Some(saved) = store.accounts.get(&account.id) {
            account.authenticated_at = saved.authenticated_at;
            account.requires_reauth = saved.requires_reauth
                && saved.auth_entry.get("access") == account.auth_entry.get("access");
        } else {
            account.authenticated_at = now_secs();
        }
        let mut updated = store.clone();
        updated.accounts.insert(account.id.clone(), account.clone());
        self.persist(&mut updated)?;
        *store = updated;
        Ok(account)
    }

    /// Models the account offers; empty when they cannot be listed.
    async fn available_models(&self, account_id: &str) -> Vec<String> {
        let target = {
            let store = self.store.lock().await;
            store.accounts.get(account_id).and_then(|account| {
                let key = trimmed(account.auth_entry.get("access"))?;
                Some((account.profile.clone(), key))
            })
        };
        match target {
            Some((profile, key)) => models::fetch_model_ids(&profile, &key).await,
            None => Vec::new(),
        }
    }

    pub async fn switch_to(&self, account_id: &str) -> Result<(), AppError> {
        // Ask before locking the store: a slow network must not block other account reads.
        let models = self.available_models(account_id).await;
        self.switch_with_models(account_id, &models).await
    }

    async fn switch_with_models(
        &self,
        account_id: &str,
        models: &[String],
    ) -> Result<(), AppError> {
        let mut store = self.store.lock().await;
        if !store.accounts.contains_key(account_id) {
            return Err(account_not_found(account_id));
        }
        self.sync_live(&mut store, &read_live_auth())?;
        let target = &store.accounts[account_id];
        if target.requires_reauth {
            return Err(AppError::localized(
                "stepcode.official.expired",
                "Step Plan 登录已过期，请先在授权中心重新登录",
                "Sign in to Step Plan again in Authorization Center before switching.",
            ));
        }
        activate_native_step_auth(target, &store, models)?;
        log::info!("[StepCodeAccount] Switched Step Code login to {account_id}");
        Ok(())
    }

    pub async fn remove_account(&self, account_id: &str) -> Result<(), AppError> {
        let mut store = self.store.lock().await;
        let mut updated = store.clone();
        if updated.accounts.remove(account_id).is_none() {
            return Err(account_not_found(account_id));
        }
        self.persist(&mut updated)?;
        *store = updated;
        Ok(())
    }

    pub async fn quota(
        &self,
        account_id: &str,
        force: bool,
    ) -> Result<SubscriptionQuota, AppError> {
        let (profile, api_key) = {
            let mut store = self.store.lock().await;
            self.sync_live(&mut store, &read_live_auth())?;
            let acct = store
                .accounts
                .get(account_id)
                .ok_or_else(|| account_not_found(account_id))?;
            if !force {
                if let Some((at, quota)) = &acct.quota {
                    if at.elapsed() < quota::QUOTA_CACHE_TTL {
                        return Ok(quota.clone());
                    }
                }
            }
            let key = trimmed(acct.auth_entry.get("access")).ok_or_else(|| {
                AppError::localized(
                    "stepcode.account.missing_token",
                    "账号缺少有效的访问凭据",
                    "Account is missing a valid access credential.",
                )
            })?;
            (acct.profile.clone(), key)
        };
        let result = quota::fetch_step_plan_quota(&profile, &api_key).await?;
        self.record_quota(account_id, &api_key, &result).await?;
        Ok(result)
    }

    async fn record_quota(
        &self,
        id: &str,
        key: &str,
        result: &SubscriptionQuota,
    ) -> Result<(), AppError> {
        let expired = matches!(result.credential_status, CredentialStatus::Expired);
        if !expired && !result.success {
            return Ok(());
        }
        let mut store = self.store.lock().await;
        // A response for an old key must not invalidate a newer sign-in.
        let Some(account) = store.accounts.get_mut(id) else {
            return Ok(());
        };
        if trimmed(account.auth_entry.get("access")).as_deref() != Some(key) {
            return Ok(());
        }
        account.quota = result.success.then(|| (Instant::now(), result.clone()));
        if account.requires_reauth != expired {
            let mut changed = account.clone();
            changed.requires_reauth = expired;
            let mut updated = store.clone();
            updated.accounts.insert(id.to_string(), changed);
            self.persist(&mut updated)?;
            *store = updated;
        }
        Ok(())
    }

    fn sync_live(
        &self,
        store: &mut StoreFile,
        live: &LiveAuth,
    ) -> Result<Option<String>, AppError> {
        let LiveAuth::Valid(active) = live else {
            return Ok(None);
        };
        let Some(saved) = store.accounts.get(&active.id) else {
            return Ok(None);
        };
        let login_state = read_live_login_state(&active.profile)
            .filter(|value| saved.login_state.as_ref() != Some(value));
        if saved.auth_entry != active.auth_entry || login_state.is_some() {
            // Publish the refreshed account only once the on-disk copy has been replaced.
            let mut account = saved.clone();
            if account.auth_entry.get("access") != active.auth_entry.get("access") {
                account.requires_reauth = false;
                account.quota = None;
            }
            account.auth_entry = active.auth_entry.clone();
            if login_state.is_some() {
                account.login_state = login_state;
            }
            let mut updated = store.clone();
            updated.accounts.insert(account.id.clone(), account);
            self.persist(&mut updated)?;
            *store = updated;
        }
        Ok(Some(active.id.clone()))
    }

    fn persist(&self, store: &mut StoreFile) -> Result<(), AppError> {
        store.version = 1;
        let bytes = serde_json::to_vec_pretty(&*store)
            .map_err(|source| AppError::JsonSerialize { source })?;
        atomic_write_private(&self.data_dir.join(STORE_FILENAME), &bytes)
    }
}

/// Saved IDs for the tray, without reading or updating the client's live login.
pub(crate) fn account_ids_on_disk(data_dir: &Path) -> std::collections::HashSet<String> {
    let store: StoreFile =
        crate::config::read_json_file(&data_dir.join(STORE_FILENAME)).unwrap_or_default();
    store.accounts.into_keys().collect()
}

fn err(msg: impl Into<String>) -> AppError {
    AppError::Message(msg.into())
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn sorted_accounts(store: &StoreFile) -> Vec<StepCodeAccount> {
    let mut list: Vec<_> = store.accounts.values().cloned().collect();
    list.sort_by(|a, b| (a.authenticated_at, &a.id).cmp(&(b.authenticated_at, &b.id)));
    list
}

fn account_not_found(id: &str) -> AppError {
    AppError::localized(
        "stepcode.account.not_found",
        format!("未找到 Step Plan 账号: {id}"),
        format!("Step Plan account not found: {id}"),
    )
}

fn login_expired() -> AppError {
    AppError::localized(
        "stepcode.account.login_expired",
        "这次登录已结束，请重新添加账号",
        "This sign-in flow has ended. Start again.",
    )
}

fn resolve_login_profile(raw: Option<&str>) -> Result<&'static str, AppError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(PROFILE_CN);
    };
    let l = s.to_ascii_lowercase();
    if matches!(l.as_str(), "step_plan" | "step" | "cn") || l.contains("stepfun.com") {
        Ok(PROFILE_CN)
    } else if matches!(l.as_str(), "step_plan_oversea" | "oversea" | "global")
        || l.contains("stepfun.ai")
    {
        Ok(PROFILE_OVERSEA)
    } else {
        Err(AppError::InvalidInput(format!(
            "Unsupported Step Plan profile: {s}"
        )))
    }
}

fn account_identity(uid: Option<&str>, profile: &str, access: &str) -> (String, String) {
    if let Some(u) = uid.map(str::trim).filter(|s| !s.is_empty()) {
        return (format!("{u}@{profile}"), u.to_string());
    }
    let id = format!("{profile}:{}", &sha256_hex(access.as_bytes())[..16]);
    let label = if profile == PROFILE_OVERSEA {
        "Step Plan Oversea"
    } else {
        "Step Plan (CN)"
    };
    (id, label.to_string())
}

fn valid_id(s: &str, max: usize, extra: &[u8]) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}

pub(super) fn trimmed(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn pos_i64_floor(v: Option<&Value>) -> Option<i64> {
    let n = v?.as_f64()?;
    (n.is_finite() && n > 0.0).then_some(n.floor() as i64)
}

fn build_login_state(raw: &Value, profile: &str, now_sec: i64) -> Option<Value> {
    let m = raw.as_object()?;
    let g = |k| trimmed(m.get(k));
    let (access, refresh, dev, app) = (
        g("access_token")?,
        g("refresh_token")?,
        g("device_id")?,
        g("app_id")?,
    );
    let ttl = pos_i64_floor(m.get("expires_in")).unwrap_or(30 * 60);
    let mut state = json!({
        "version": 1, "profile": profile, "appId": app, "deviceId": dev,
        "accessToken": access, "refreshToken": refresh, "accessExpiresAt": now_sec + ttl,
    });
    let jwt_exp = refresh
        .split('.')
        .nth(1)
        .and_then(|b| URL_SAFE_NO_PAD.decode(b).ok())
        .and_then(|d| serde_json::from_slice::<Value>(&d).ok())
        .and_then(|v| pos_i64_floor(v.get("exp")));
    if let Some(exp) = jwt_exp {
        state["refreshExpiresAt"] = Value::from(exp);
    }
    Some(state)
}

fn build_ready_account(payload: &Value, profile: &str) -> Result<StepCodeAccount, AppError> {
    let cred = payload
        .get("credential")
        .and_then(Value::as_object)
        .ok_or_else(|| err("Step CLI login ready response missing credential"))?;
    let api_key = trimmed(cred.get("api_key"))
        .ok_or_else(|| err("Step CLI login ready response missing api_key"))?;
    let uid = trimmed(payload.get("uid")).filter(|u| valid_id(u, 64, b"_.@:-"));
    let now = now_secs();
    let obtained = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut auth_entry = json!({
        "type": "oauth", "access": api_key, "refresh": "step-static-credential",
        "expires": 9_007_199_254_740_991_i64, "profile": profile, "obtainedAt": obtained,
    });
    if let Some(ref u) = uid {
        auth_entry["uid"] = Value::String(u.clone());
    }
    let (id, login) = account_identity(uid.as_deref(), profile, &api_key);
    let login_state = cred
        .get("login")
        .and_then(|r| build_login_state(r, profile, now));
    Ok(StepCodeAccount {
        id,
        profile: profile.to_string(),
        uid,
        login,
        auth_entry,
        login_state,
        authenticated_at: now,
        requires_reauth: false,
        quota: None,
    })
}

async fn send_login_request(
    url: &str,
    method: Method,
    poll_token: &str,
    body: Option<&Value>,
) -> Result<Value, AppError> {
    let mut req = crate::proxy::http_client::no_redirect_for_url(url)
        .map_err(AppError::Message)?
        .request(method, url)
        .header("Authorization", format!("Bearer {poll_token}"))
        .header("Accept", "application/json")
        .timeout(REQUEST_TIMEOUT);
    if let Some(b) = body {
        req = req.json(b);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| err(format!("Step CLI login request failed: {e}")))?;
    let status = resp.status();
    let raw = resp
        .bytes()
        .await
        .map_err(|e| err(format!("Failed to read Step CLI login response: {e}")))?;
    if raw.len() > MAX_LOGIN_BODY {
        return Err(err("Step CLI login response exceeded maximum size"));
    }
    let parsed: Option<Value> = serde_json::from_slice(&raw).ok();
    let detail = parsed
        .as_ref()
        .and_then(|v| trimmed(v.get("desc")))
        .map_or_else(String::new, |d| {
            let clean: String = d.chars().filter(|c| !c.is_control()).take(240).collect();
            format!(": {clean}")
        });
    if !status.is_success() {
        return Err(err(format!(
            "Step CLI login request failed (HTTP {status}){detail}"
        )));
    }
    let payload = parsed.ok_or_else(|| err("Step CLI login response was not valid JSON"))?;
    if !payload.is_object() {
        return Err(err("Step CLI login response was not a JSON object"));
    }
    if payload.get("status").is_some_and(|c| c.as_i64() != Some(0)) {
        return Err(err(format!("Step CLI login was rejected{detail}")));
    }
    Ok(payload)
}

fn parse_live_entry(entry: &Value) -> Option<StepCodeAccount> {
    let obj = entry.as_object()?;
    (obj.get("type").and_then(Value::as_str) == Some("oauth")).then_some(())?;
    let access = trimmed(obj.get("access"))?;
    let profile = match obj.get("profile") {
        None => PROFILE_CN,
        Some(value) => match value.as_str()?.trim() {
            "" | "step" | PROFILE_CN => PROFILE_CN,
            PROFILE_OVERSEA => PROFILE_OVERSEA,
            _ => return None,
        },
    };
    let uid = trimmed(obj.get("uid")).filter(|u| valid_id(u, 64, b"_.@:-"));
    let (id, login) = account_identity(uid.as_deref(), profile, &access);
    Some(StepCodeAccount {
        id,
        profile: profile.to_string(),
        uid,
        login,
        auth_entry: entry.clone(),
        login_state: None,
        authenticated_at: 0,
        requires_reauth: false,
        quota: None,
    })
}

fn read_live_auth() -> LiveAuth {
    match get_stepcode_auth_path().and_then(|path| read_auth_file(&path)) {
        Ok(root) => classify_live_auth(root.get("step")),
        Err(_) => LiveAuth::Invalid,
    }
}

fn classify_live_auth(entry: Option<&Value>) -> LiveAuth {
    let Some(entry) = entry.filter(|v| !v.is_null()) else {
        return LiveAuth::Missing;
    };
    let is_platform = match entry.get("type").and_then(Value::as_str) {
        Some("api_key") => trimmed(entry.get("key")).is_some(),
        Some("oauth") => {
            matches!(
                entry.get("profile").and_then(Value::as_str).map(str::trim),
                Some("platform_cn" | "platform_oversea")
            ) && trimmed(entry.get("access")).is_some()
        }
        _ => false,
    };
    if is_platform {
        return LiveAuth::Platform;
    }
    parse_live_entry(entry).map_or(LiveAuth::Invalid, |a| LiveAuth::Valid(Box::new(a)))
}

fn read_live_login_state(expected_profile: &str) -> Option<Value> {
    let raw = std::fs::read_to_string(get_stepcode_login_state_path().ok()?).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let mismatch = value
        .as_object()?
        .get("profile")
        .and_then(Value::as_str)
        .is_some_and(|p| p != expected_profile);
    (!mismatch).then_some(value)
}

fn write_private_json_line(path: &Path, value: &impl Serialize) -> Result<(), AppError> {
    let mut bytes =
        serde_json::to_vec_pretty(value).map_err(|source| AppError::JsonSerialize { source })?;
    bytes.push(b'\n');
    ensure_private_parent(path)?;
    atomic_write_private(path, &bytes)
}

fn read_auth_file(path: &Path) -> Result<Map<String, Value>, AppError> {
    match std::fs::read_to_string(path) {
        Ok(raw) if !raw.trim().is_empty() => match serde_json::from_str(&raw) {
            Ok(Value::Object(root)) => Ok(root),
            _ => Err(AppError::localized(
                "stepcode.account.auth_corrupt",
                "Step Code 的 auth.json 格式损坏，无法安全写入",
                "Step Code auth.json is corrupt and cannot be updated safely.",
            )),
        },
        Ok(_) => Ok(Map::new()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(AppError::io(path, e)),
    }
}

fn activate_native_step_auth(
    account: &StepCodeAccount,
    store: &StoreFile,
    models: &[String],
) -> Result<(), AppError> {
    let should_write = |live| {
        match live {
        LiveAuth::Missing => Ok(true),
        LiveAuth::Valid(active) if store.accounts.contains_key(&active.id) => Ok(true),
        LiveAuth::Valid(_) => Err(AppError::localized(
            "stepcode.account.collect_first",
            "Step Code 当前登录的账号尚未收录。请先在授权中心收录当前登录，或在 Step Code 中退出登录，再切换账号。",
            "Step Code is signed in to an unsaved account. Add the current sign-in in Authorization Center, or sign out in Step Code, before switching accounts.",
        )),
        LiveAuth::Platform | LiveAuth::Invalid => Err(AppError::localized(
            "stepcode.account.native_auth_protected",
            "切换账号会覆盖 Step Code 当前的原生凭据。请先在 Step Code 中退出登录，或检查 auth.json 后重试。",
            "Switching would overwrite Step Code's native credential. Sign out in Step Code, or check auth.json before trying again.",
        )),
    }
    };
    write_native_step_auth(account, should_write, || {
        set_stepcode_official_default(models)
    })
}

fn write_native_step_auth(
    account: &StepCodeAccount,
    should_write: impl FnOnce(LiveAuth) -> Result<bool, AppError>,
    commit: impl FnOnce() -> Result<(), AppError>,
) -> Result<(), AppError> {
    let auth_path = get_stepcode_auth_path()?;
    ensure_private_parent(&auth_path)?;
    let _auth_lock = acquire_config_lock(&auth_path)?;
    let mut root = read_auth_file(&auth_path)?;
    if !should_write(classify_live_auth(root.get("step")))? {
        return commit();
    }
    let login_state_path = get_stepcode_login_state_path()?;
    ensure_private_parent(&login_state_path)?;
    let _login_state_lock = acquire_config_lock(&login_state_path)?;
    root.insert("step".to_string(), account.auth_entry.clone());
    write_and_commit(
        &auth_path,
        || write_private_json_line(&auth_path, &Value::Object(root)),
        || {
            write_and_commit(
                &login_state_path,
                || {
                    if let Some(state) = &account.login_state {
                        return write_private_json_line(&login_state_path, state);
                    }
                    let target = resolve_symlink_target(&login_state_path);
                    match std::fs::remove_file(&target) {
                        Ok(()) => Ok(()),
                        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                        Err(e) => Err(AppError::io(&target, e)),
                    }
                },
                commit,
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stepcode_config::{get_stepcode_config_path, test_support::TestAgentDir};
    use crate::test_support::EnvVars;
    use serial_test::serial;
    use std::fs;

    async fn finish_test_login(
        manager: &StepCodeAccountManager,
        uid: &str,
        key: &str,
    ) -> Result<StepCodeAccount, AppError> {
        let flow = PendingFlow {
            poll_token: "test-token".into(),
            profile: PROFILE_CN,
            auth_base_url: AUTH_BASE_CN,
            expires_at: now_secs() + 60,
        };
        manager
            .pending
            .lock()
            .await
            .insert(uid.into(), flow.clone());
        let payload = json!({"uid": uid, "credential": {"api_key": key}});
        manager.finish_login(uid, &flow, &payload).await
    }

    #[tokio::test]
    #[serial]
    async fn rejected_key_blocks_switch_until_credentials_change() {
        let _agent = TestAgentDir::new();
        let _env = EnvVars::new()
            .remove("STEPCODE_AUTH_PATH")
            .remove("STEPCODE_LOGIN_STATE_PATH");
        let dir = tempfile::tempdir().unwrap();
        let manager = StepCodeAccountManager::new(dir.path().to_path_buf());
        let id = finish_test_login(&manager, "user", "old").await.unwrap().id;
        let rejected =
            SubscriptionQuota::error("stepcode", CredentialStatus::Expired, "401".into());
        manager.record_quota(&id, "old", &rejected).await.unwrap();

        let manager = StepCodeAccountManager::new(dir.path().to_path_buf());
        assert!(manager.status().await.unwrap().accounts[0].requires_reauth);
        assert!(manager.switch_with_models(&id, &[]).await.is_err());
        assert!(!get_stepcode_auth_path().unwrap().exists());
        finish_test_login(&manager, "user", "new").await.unwrap();
        manager.record_quota(&id, "old", &rejected).await.unwrap();
        assert!(!manager.status().await.unwrap().accounts[0].requires_reauth);
        manager.switch_with_models(&id, &[]).await.unwrap();
        manager.record_quota(&id, "new", &rejected).await.unwrap();
        assert!(manager.import_current().await.unwrap().requires_reauth);
        let mut native = manager.list_accounts().await[0].auth_entry.clone();
        native["access"] = json!("rotated");
        write_private_json_line(&get_stepcode_auth_path().unwrap(), &json!({"step": native}))
            .unwrap();
        assert!(!manager.status().await.unwrap().accounts[0].requires_reauth);
    }

    #[tokio::test]
    #[serial]
    async fn native_platform_and_unknown_credentials_are_protected() {
        let _agent = TestAgentDir::new();
        let _env = EnvVars::new()
            .remove("STEPCODE_AUTH_PATH")
            .remove("STEPCODE_LOGIN_STATE_PATH");
        let dir = tempfile::tempdir().unwrap();
        let manager = StepCodeAccountManager::new(dir.path().to_path_buf());
        let auth = get_stepcode_auth_path().unwrap();
        let login = get_stepcode_login_state_path().unwrap();
        let config = get_stepcode_config_path().unwrap();
        let native_login = br#"{"accessToken":"native"}"#;
        let native_config = b"defaultProvider = \"custom\"\ndefaultModel = \"custom-model\"\n";
        fs::write(&login, native_login).unwrap();
        fs::write(&config, native_config).unwrap();

        for (n, (entry, status)) in [
            (
                json!({"type":"oauth", "profile":"platform_cn", "access":"native"}),
                StepCodeLiveStatus::Platform,
            ),
            (
                json!({"type":"oauth", "profile":"platform_oversea", "access":"native"}),
                StepCodeLiveStatus::Platform,
            ),
            (
                json!({"type":"api_key", "key":"native"}),
                StepCodeLiveStatus::Platform,
            ),
            (
                json!({"type":"future", "key":"native"}),
                StepCodeLiveStatus::Invalid,
            ),
            (
                json!({"type":"oauth", "profile":42, "access":"native"}),
                StepCodeLiveStatus::Invalid,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let native_auth = serde_json::to_vec(&json!({"step": entry})).unwrap();
            fs::write(&auth, &native_auth).unwrap();
            assert_eq!(manager.live_summary().await.unwrap().status, status);
            assert!(manager.import_current().await.is_err());

            let added = finish_test_login(&manager, &format!("new-{n}"), "fresh")
                .await
                .unwrap();
            assert!(manager.switch_with_models(&added.id, &[]).await.is_err());
            assert_eq!(fs::read(&auth).unwrap(), native_auth);
            assert_eq!(fs::read(&login).unwrap(), native_login);
            assert_eq!(fs::read(&config).unwrap(), native_config);
        }
        assert_eq!(manager.list_accounts().await.len(), 5);

        for raw in ["null", "{"] {
            fs::write(&auth, raw).unwrap();
            assert_eq!(
                manager.live_summary().await.unwrap().status,
                StepCodeLiveStatus::Invalid
            );
            assert!(manager
                .switch_with_models("new-0@step_plan", &[])
                .await
                .is_err());
            assert_eq!(fs::read_to_string(&auth).unwrap(), raw);
        }
    }

    #[tokio::test]
    #[serial]
    async fn login_only_refreshes_the_matching_current_account_and_keeps_model_defaults() {
        let _agent = TestAgentDir::new();
        let _env = EnvVars::new()
            .remove("STEPCODE_AUTH_PATH")
            .remove("STEPCODE_LOGIN_STATE_PATH");
        let dir = tempfile::tempdir().unwrap();
        let manager = StepCodeAccountManager::new(dir.path().to_path_buf());
        let auth = get_stepcode_auth_path().unwrap();
        let login = get_stepcode_login_state_path().unwrap();
        let config = get_stepcode_config_path().unwrap();
        let first = finish_test_login(&manager, "first", "old-first")
            .await
            .unwrap();
        assert!(!auth.exists());
        assert!(!config.exists());
        manager.switch_with_models(&first.id, &[]).await.unwrap();
        let native_auth = fs::read(&auth).unwrap();
        let native_config = b"defaultProvider = \"custom\"\ndefaultModel = \"custom-model\"\n";
        fs::write(&config, native_config).unwrap();

        let second = finish_test_login(&manager, "second", "old-second")
            .await
            .unwrap();
        let updated = finish_test_login(&manager, "second", "new-second")
            .await
            .unwrap();
        assert_eq!(updated.id, second.id);
        assert_eq!(fs::read(&auth).unwrap(), native_auth);
        assert_eq!(fs::read(&config).unwrap(), native_config);

        let stored_path = dir.path().join(STORE_FILENAME);
        let stored_before = fs::read(&stored_path).unwrap();
        let lock = acquire_config_lock(&login).unwrap();
        assert!(finish_test_login(&manager, "first", "new-first")
            .await
            .is_err());
        assert_eq!(fs::read(&stored_path).unwrap(), stored_before);
        assert_eq!(fs::read(&auth).unwrap(), native_auth);
        drop(lock);

        fs::remove_file(&stored_path).unwrap();
        fs::create_dir(&stored_path).unwrap();
        assert!(finish_test_login(&manager, "first", "new-first")
            .await
            .is_err());
        assert_eq!(fs::read(&auth).unwrap(), native_auth);
        assert_eq!(
            manager.store.lock().await.accounts[&first.id].auth_entry["access"],
            "old-first"
        );
        fs::remove_dir(&stored_path).unwrap();

        let updated = finish_test_login(&manager, "first", "new-first")
            .await
            .unwrap();
        assert_eq!(updated.id, first.id);
        assert_eq!(
            read_auth_file(&auth).unwrap()["step"]["access"],
            "new-first"
        );
        assert_eq!(fs::read(&config).unwrap(), native_config);
        let stored: StoreFile = serde_json::from_slice(&fs::read(stored_path).unwrap()).unwrap();
        assert_eq!(stored.accounts[&first.id].auth_entry["access"], "new-first");
        assert_eq!(
            stored.accounts[&second.id].auth_entry["access"],
            "new-second"
        );
    }

    #[tokio::test]
    #[serial]
    async fn failed_account_writes_leave_memory_unchanged_and_can_be_retried() {
        let _agent = TestAgentDir::new();
        let _env = EnvVars::new()
            .remove("STEPCODE_AUTH_PATH")
            .remove("STEPCODE_LOGIN_STATE_PATH");
        let dir = tempfile::tempdir().unwrap();
        let manager = StepCodeAccountManager::new(dir.path().to_path_buf());
        let stored = dir.path().join(STORE_FILENAME);
        let auth = get_stepcode_auth_path().unwrap();
        let write_live =
            |value: &str| {
                write_private_json_line(&auth, &json!({
                "step": {"type":"oauth", "profile": PROFILE_CN, "uid":"first", "access": value}
            })).unwrap();
            };
        write_live("initial");
        fs::create_dir(&stored).unwrap();
        assert!(manager.import_current().await.is_err());
        assert!(manager.list_accounts().await.is_empty());
        fs::remove_dir(&stored).unwrap();
        let account = manager.import_current().await.unwrap();

        fs::remove_file(&stored).unwrap();
        fs::create_dir(&stored).unwrap();
        write_live("refreshed");
        assert!(manager.status().await.is_err());
        assert!(manager.remove_account(&account.id).await.is_err());
        assert_eq!(
            manager.list_accounts().await[0].auth_entry["access"],
            "initial"
        );
        fs::remove_dir(&stored).unwrap();
        manager.status().await.unwrap();
        let reloaded = StepCodeAccountManager::new(dir.path().to_path_buf());
        assert_eq!(
            reloaded.list_accounts().await[0].auth_entry["access"],
            "refreshed"
        );
        manager.remove_account(&account.id).await.unwrap();
        assert!(manager.list_accounts().await.is_empty());
    }

    #[test]
    #[serial]
    fn failed_activation_restores_native_credentials() {
        let _agent = TestAgentDir::new();
        let _env = EnvVars::new()
            .remove("STEPCODE_AUTH_PATH")
            .remove("STEPCODE_LOGIN_STATE_PATH");
        let auth = get_stepcode_auth_path().unwrap();
        let login = get_stepcode_login_state_path().unwrap();
        let config = get_stepcode_config_path().unwrap();
        let old_auth = br#"{"step":{"type":"oauth","access":"old"}}"#;
        let old_login = br#"{"accessToken":"old"}"#;
        fs::write(&auth, old_auth).unwrap();
        fs::write(&login, old_login).unwrap();
        fs::write(&config, "defaultProvider = \"custom\"\n").unwrap();
        let lock = config.with_extension("toml.lock");
        fs::create_dir(&lock).unwrap();

        let mut account =
            build_ready_account(&json!({"credential": {"api_key": "new"}}), PROFILE_CN).unwrap();
        let new_login = json!({"accessToken": "new"});
        let mut store = StoreFile::default();
        assert!(activate_native_step_auth(&account, &store, &[]).is_err());
        assert_eq!(fs::read(&auth).unwrap(), old_auth);
        assert_eq!(fs::read(&login).unwrap(), old_login);
        let old = parse_live_entry(&json!({"type": "oauth", "access": "old"})).unwrap();
        store.accounts.insert(old.id.clone(), old);
        store.accounts.insert(account.id.clone(), account.clone());
        for state in [Some(&new_login), None] {
            account.login_state = state.cloned();
            assert!(activate_native_step_auth(&account, &store, &[]).is_err());
            assert_eq!(fs::read(&auth).unwrap(), old_auth);
            assert_eq!(fs::read(&login).unwrap(), old_login);
        }
        assert_eq!(
            fs::read_to_string(&config).unwrap(),
            "defaultProvider = \"custom\"\n"
        );

        fs::remove_dir(&lock).unwrap();
        account.login_state = Some(new_login);
        let native_lock = acquire_config_lock(&login).unwrap();
        assert!(activate_native_step_auth(&account, &store, &[]).is_err());
        assert_eq!(fs::read(&auth).unwrap(), old_auth);
        assert_eq!(fs::read(&login).unwrap(), old_login);
        drop(native_lock);
        activate_native_step_auth(&account, &store, &[]).unwrap();
        assert!(fs::read_to_string(&auth).unwrap().contains("\"new\""));
        assert!(fs::read_to_string(&login).unwrap().contains("\"new\""));
        assert_eq!(
            fs::read_to_string(&config).unwrap(),
            "defaultProvider = \"step\"\ndefaultModel = \"step-3.7-flash\"\n"
        );
    }

    #[tokio::test]
    async fn late_ready_response_cannot_finish_cancelled_or_expired_login() {
        let dir = tempfile::tempdir().unwrap();
        let manager = StepCodeAccountManager::new(dir.path().to_path_buf());
        let flow = PendingFlow {
            poll_token: "test-token".into(),
            profile: PROFILE_CN,
            auth_base_url: AUTH_BASE_CN,
            expires_at: now_secs() + 60,
        };
        let payload = json!({"credential": {"api_key": "test-key"}});

        manager
            .pending
            .lock()
            .await
            .insert("cancelled".into(), flow.clone());
        assert!(manager.cancel_login("cancelled").await);
        assert!(manager
            .finish_login("cancelled", &flow, &payload)
            .await
            .is_err());

        let expired = PendingFlow {
            expires_at: now_secs(),
            ..flow
        };
        manager
            .pending
            .lock()
            .await
            .insert("expired".into(), expired.clone());
        assert!(manager
            .finish_login("expired", &expired, &payload)
            .await
            .is_err());
        assert!(manager.list_accounts().await.is_empty());
        assert!(!dir.path().join(STORE_FILENAME).exists());
    }

    #[tokio::test]
    #[serial]
    async fn first_signin_refreshes_only_the_matching_native_account_and_survives_sync() {
        let _agent = TestAgentDir::new();
        let _env = EnvVars::new()
            .remove("STEPCODE_AUTH_PATH")
            .remove("STEPCODE_LOGIN_STATE_PATH");
        let data = tempfile::tempdir().unwrap();
        let manager = StepCodeAccountManager::new(data.path().to_owned());
        let auth = get_stepcode_auth_path().unwrap();
        let login = get_stepcode_login_state_path().unwrap();
        let config = get_stepcode_config_path().unwrap();
        let defaults = b"defaultProvider = \"custom\"\ndefaultModel = \"model-a\"\n";
        fs::write(&config, defaults).unwrap();
        let native = |profile| {
            json!({
                "step": {"type":"oauth", "uid":"same", "profile":profile, "access":"old"},
                "custom": {"type":"api_key", "key":"fixture"}
            })
        };
        write_private_json_line(&auth, &native(PROFILE_CN)).unwrap();
        fs::write(&login, br#"{"accessToken":"old"}"#).unwrap();
        assert_eq!(
            manager.live_summary().await.unwrap().status,
            StepCodeLiveStatus::Uncollected
        );
        let fresh = finish_test_login(&manager, "same", "fresh").await.unwrap();
        let updated = read_auth_file(&auth).unwrap();
        assert_eq!(updated["step"], fresh.auth_entry);
        assert_eq!(updated["custom"], native(PROFILE_CN)["custom"]);
        assert!(!login.exists());
        assert_eq!(fs::read(&config).unwrap(), defaults);
        let status = manager.status().await.unwrap();
        assert_eq!(status.current_account_id, Some(fresh.id));
        assert_eq!(status.accounts[0].auth_entry["access"], "fresh");
        let reloaded = StepCodeAccountManager::new(data.path().to_owned());
        assert_eq!(
            reloaded.list_accounts().await[0].auth_entry,
            fresh.auth_entry
        );

        write_private_json_line(&auth, &native(PROFILE_OVERSEA)).unwrap();
        finish_test_login(&reloaded, "same", "next").await.unwrap();
        assert_eq!(
            read_auth_file(&auth).unwrap()["step"],
            native(PROFILE_OVERSEA)["step"]
        );
    }
}
