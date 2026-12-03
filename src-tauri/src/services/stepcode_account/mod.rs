//! Step Code official Step Plan accounts: cloud-polled OAuth, local store, live switching & quota.

pub mod quota;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::Mutex;

use crate::error::AppError;
use crate::services::subscription::SubscriptionQuota;
use crate::services::sync_protocol::sha256_hex;

pub const PROFILE_CN: &str = "step_plan";
pub const PROFILE_OVERSEA: &str = "step_plan_oversea";

const AUTH_BASE_CN: &str = "https://platform.stepfun.com";
const AUTH_BASE_OVERSEA: &str = "https://platform.stepfun.ai";
const CLI_LOGIN_PREFIX: &str = "/api/stdhttp/v1/cli-login";
const CLI_LOGIN_AUTHORIZE_PATH: &str = "/cli-login-remote";
const STEP_STATIC_REFRESH_TOKEN: &str = "step-static-credential";
const STEP_STATIC_EXPIRES: i64 = 9_007_199_254_740_991;
const DEFAULT_ACCESS_TTL_SECS: i64 = 30 * 60;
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
}

#[derive(Debug, Default, Serialize, Deserialize)]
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
    flow_id: String,
    poll_token: String,
    profile: &'static str,
    auth_base_url: &'static str,
    expires_at: i64,
}

enum LiveAuth {
    Missing,
    Invalid,
    Valid {
        id: String,
        profile: String,
        uid: Option<String>,
        login: String,
        auth_entry: Value,
    },
}

pub struct StepCodeAccountManager {
    data_dir: PathBuf,
    store: Mutex<StoreFile>,
    pending: Mutex<HashMap<String, PendingFlow>>,
    quota_cache: Mutex<HashMap<String, (Instant, SubscriptionQuota)>>,
}

impl StepCodeAccountManager {
    pub fn new(data_dir: PathBuf) -> Self {
        let path = data_dir.join(STORE_FILENAME);
        let store = crate::config::load_json_or_set_aside(&path, "StepCodeAccount");
        Self {
            data_dir,
            store: Mutex::new(store),
            pending: Mutex::new(HashMap::new()),
            quota_cache: Mutex::new(HashMap::new()),
        }
    }

    // ---------- Cloud-polled OAuth ----------

    pub async fn start_login(&self, profile: Option<&str>) -> Result<StepCodeLoginStart, AppError> {
        let profile = resolve_login_profile(profile)?;
        let auth_base_url = auth_base_url_for(profile);
        let poll_token = generate_poll_token()?;

        let url = format!("{auth_base_url}{CLI_LOGIN_PREFIX}/init");
        let body = serde_json::json!({
            "profile": profile,
            "origin": auth_base_url,
            "client": {
                "name": "stepcode",
                "version": "0.1.9",
                "platform": format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
            }
        });

        let payload =
            send_login_request(&url, reqwest::Method::POST, &poll_token, Some(&body)).await?;

        let flow_id = read_trimmed_str(&payload, "flow_id")
            .filter(|id| is_valid_flow_id(id))
            .ok_or_else(|| {
                AppError::Message("Step CLI login init did not return a valid flow_id".into())
            })?;
        let poll_interval = payload
            .get("poll_interval_sec")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 1.0)
            .map(|v| (v.round() as u64).clamp(1, 60))
            .ok_or_else(|| {
                AppError::Message(
                    "Step CLI login init did not return a valid poll_interval_sec".into(),
                )
            })?;
        let expires_at = payload
            .get("expires_at")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.floor() as i64)
            .ok_or_else(|| {
                AppError::Message("Step CLI login init did not return a valid expires_at".into())
            })?;

        let now = now_secs();
        let expires_in = expires_at.saturating_sub(now).max(1) as u64;

        let mut pending = self.pending.lock().await;
        pending.retain(|_, flow| flow.expires_at > now);
        pending.insert(
            flow_id.clone(),
            PendingFlow {
                flow_id: flow_id.clone(),
                poll_token,
                profile,
                auth_base_url,
                expires_at,
            },
        );

        Ok(StepCodeLoginStart {
            verification_uri: format!(
                "{auth_base_url}{CLI_LOGIN_AUTHORIZE_PATH}?flow_id={flow_id}"
            ),
            flow_id,
            interval: poll_interval,
            expires_in,
        })
    }

    pub async fn poll_login(&self, flow_id: &str) -> Result<Option<StepCodeAccount>, AppError> {
        let flow = {
            let mut pending = self.pending.lock().await;
            let Some(flow) = pending.get(flow_id).cloned() else {
                return Err(AppError::localized(
                    "stepcode.account.login_expired",
                    "这次登录已结束，请重新添加账号",
                    "This sign-in flow has ended. Start again.",
                ));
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

        if !is_valid_flow_id(&flow.flow_id) {
            return Err(AppError::Message("Invalid Step CLI login flow_id".into()));
        }

        let url = format!(
            "{}{CLI_LOGIN_PREFIX}/poll/{}",
            flow.auth_base_url, flow.flow_id
        );
        let payload =
            send_login_request(&url, reqwest::Method::GET, &flow.poll_token, None).await?;

        let state = read_trimmed_str(&payload, "state").unwrap_or_default();
        match state.as_str() {
            "pending" => Ok(None),
            "failed" => {
                self.pending.lock().await.remove(flow_id);
                let reason = read_trimmed_str(&payload, "reason");
                if reason.as_deref() == Some("denied") {
                    Err(AppError::localized(
                        "stepcode.account.login_denied",
                        "登录请求已被拒绝",
                        "Sign-in was denied.",
                    ))
                } else {
                    Err(AppError::localized(
                        "stepcode.account.login_failed",
                        "Step Plan 登录失败，请重试",
                        "Step Plan sign-in failed. Please try again.",
                    ))
                }
            }
            "ready" => {
                self.pending.lock().await.remove(flow_id);
                let credential = payload
                    .get("credential")
                    .and_then(Value::as_object)
                    .ok_or_else(|| {
                        AppError::Message("Step CLI login ready response missing credential".into())
                    })?;
                let api_key =
                    read_trimmed_str_from_map(credential, "api_key").ok_or_else(|| {
                        AppError::Message("Step CLI login ready response missing api_key".into())
                    })?;
                let uid = read_trimmed_str(&payload, "uid").filter(|u| is_valid_uid(u));

                let now = now_secs();
                let mut auth_entry = serde_json::json!({
                    "type": "oauth",
                    "access": api_key,
                    "refresh": STEP_STATIC_REFRESH_TOKEN,
                    "expires": STEP_STATIC_EXPIRES,
                    "profile": flow.profile,
                    "obtainedAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                });
                if let Some(ref uid_val) = uid {
                    auth_entry["uid"] = Value::String(uid_val.clone());
                }

                let login_state = credential
                    .get("login")
                    .and_then(|raw| build_login_state(raw, flow.profile, now));

                let id = build_account_id(uid.as_deref(), flow.profile, &api_key);
                let login = display_label(uid.as_deref(), flow.profile);
                let account = StepCodeAccount {
                    id: id.clone(),
                    profile: flow.profile.to_string(),
                    uid,
                    login,
                    auth_entry: auth_entry.clone(),
                    login_state: login_state.clone(),
                    authenticated_at: now,
                };

                {
                    let mut store = self.store.lock().await;
                    absorb_live_if_collected(&mut store);
                    store.accounts.insert(id.clone(), account.clone());
                    self.persist(&store)?;
                    write_native_step_auth(&auth_entry, login_state.as_ref())?;
                    crate::stepcode_config::set_stepcode_default_model("step", None)?;
                }
                self.quota_cache.lock().await.remove(&id);
                Ok(Some(account))
            }
            other => Err(AppError::Message(format!(
                "Step CLI login poll returned unknown state: {other}"
            ))),
        }
    }

    pub async fn cancel_login(&self, flow_id: &str) -> bool {
        self.pending.lock().await.remove(flow_id).is_some()
    }

    // ---------- Account store & live sync ----------

    pub async fn status(&self) -> Result<StepCodeAccountStatus, AppError> {
        let mut store = self.store.lock().await;
        let (current_account_id, changed) = absorb_live_if_collected(&mut store);
        if changed {
            self.persist(&store)?;
        }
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
            LiveAuth::Valid { id, .. } if store.accounts.contains_key(&id) => Some(id),
            _ => None,
        }
    }

    pub async fn live_summary(&self) -> Result<StepCodeLiveSummary, AppError> {
        let mut store = self.store.lock().await;
        let live = read_live_auth();
        let (_, changed) = absorb_live(&mut store, &live);
        if changed {
            self.persist(&store)?;
        }
        Ok(match live {
            LiveAuth::Missing => StepCodeLiveSummary {
                status: StepCodeLiveStatus::Missing,
                account_id: None,
                login: None,
                profile: None,
            },
            LiveAuth::Invalid => StepCodeLiveSummary {
                status: StepCodeLiveStatus::Invalid,
                account_id: None,
                login: None,
                profile: None,
            },
            LiveAuth::Valid {
                id, profile, login, ..
            } => {
                let status = if store.accounts.contains_key(&id) {
                    StepCodeLiveStatus::Collected
                } else {
                    StepCodeLiveStatus::Uncollected
                };
                StepCodeLiveSummary {
                    status,
                    account_id: Some(id),
                    login: Some(login),
                    profile: Some(profile),
                }
            }
        })
    }

    pub async fn import_current(&self) -> Result<StepCodeAccount, AppError> {
        let mut store = self.store.lock().await;
        let (id, profile, uid, login, auth_entry) = match read_live_auth() {
            LiveAuth::Valid {
                id,
                profile,
                uid,
                login,
                auth_entry,
            } => (id, profile, uid, login, auth_entry),
            LiveAuth::Missing => {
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

        let login_state = read_live_login_state(&profile);
        let authenticated_at = store
            .accounts
            .get(&id)
            .map(|a| a.authenticated_at)
            .unwrap_or_else(now_secs);
        let account = StepCodeAccount {
            id: id.clone(),
            profile,
            uid,
            login,
            auth_entry,
            login_state,
            authenticated_at,
        };
        store.accounts.insert(id.clone(), account.clone());
        self.persist(&store)?;
        drop(store);
        self.quota_cache.lock().await.remove(&id);
        Ok(account)
    }

    pub async fn switch_to(&self, account_id: &str) -> Result<(), AppError> {
        let mut store = self.store.lock().await;
        if !store.accounts.contains_key(account_id) {
            return Err(account_not_found(account_id));
        }
        let (_, changed) = absorb_live_if_collected(&mut store);
        if changed {
            self.persist(&store)?;
        }
        let target = store
            .accounts
            .get(account_id)
            .cloned()
            .ok_or_else(|| account_not_found(account_id))?;

        write_native_step_auth(&target.auth_entry, target.login_state.as_ref())?;
        crate::stepcode_config::set_stepcode_default_model("step", None)?;
        log::info!("[StepCodeAccount] Switched Step Code login to {account_id}");
        Ok(())
    }

    pub async fn remove_account(&self, account_id: &str) -> Result<(), AppError> {
        let mut store = self.store.lock().await;
        if store.accounts.remove(account_id).is_none() {
            return Err(account_not_found(account_id));
        }
        self.persist(&store)?;
        drop(store);
        self.quota_cache.lock().await.remove(account_id);
        Ok(())
    }

    pub async fn quota(
        &self,
        account_id: &str,
        force: bool,
    ) -> Result<SubscriptionQuota, AppError> {
        if !force {
            if let Some((at, cached)) = self.quota_cache.lock().await.get(account_id) {
                if at.elapsed() < quota::QUOTA_CACHE_TTL {
                    return Ok(cached.clone());
                }
            }
        }

        let (profile, api_key) = {
            let mut store = self.store.lock().await;
            let (_, changed) = absorb_live_if_collected(&mut store);
            if changed {
                self.persist(&store)?;
            }
            let account = store
                .accounts
                .get(account_id)
                .ok_or_else(|| account_not_found(account_id))?;
            let api_key = account
                .auth_entry
                .get("access")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    AppError::localized(
                        "stepcode.account.missing_token",
                        "账号缺少有效的访问凭据",
                        "Account is missing a valid access credential.",
                    )
                })?;
            (account.profile.clone(), api_key)
        };

        let result = quota::fetch_step_plan_quota(&profile, &api_key).await?;
        if result.success {
            self.quota_cache
                .lock()
                .await
                .insert(account_id.to_string(), (Instant::now(), result.clone()));
        }
        Ok(result)
    }

    fn persist(&self, store: &StoreFile) -> Result<(), AppError> {
        let snapshot = StoreFile {
            version: 1,
            accounts: store.accounts.clone(),
        };
        let content = serde_json::to_vec_pretty(&snapshot)
            .map_err(|source| AppError::JsonSerialize { source })?;
        crate::config::atomic_write_private(&self.data_dir.join(STORE_FILENAME), &content)
    }
}

// ---------- Helpers ----------

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn sorted_accounts(store: &StoreFile) -> Vec<StepCodeAccount> {
    let mut list: Vec<StepCodeAccount> = store.accounts.values().cloned().collect();
    list.sort_by(|a, b| {
        a.authenticated_at
            .cmp(&b.authenticated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    list
}

fn account_not_found(account_id: &str) -> AppError {
    AppError::localized(
        "stepcode.account.not_found",
        format!("未找到 Step Plan 账号: {account_id}"),
        format!("Step Plan account not found: {account_id}"),
    )
}

fn resolve_login_profile(raw: Option<&str>) -> Result<&'static str, AppError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(PROFILE_CN);
    };
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "step_plan" | "step" | "cn" | "platform.stepfun.com" | "api.stepfun.com"
    ) || lower.contains("stepfun.com")
    {
        Ok(PROFILE_CN)
    } else if matches!(
        lower.as_str(),
        "step_plan_oversea" | "oversea" | "global" | "platform.stepfun.ai" | "api.stepfun.ai"
    ) || lower.contains("stepfun.ai")
    {
        Ok(PROFILE_OVERSEA)
    } else {
        Err(AppError::InvalidInput(format!(
            "Unsupported Step Plan profile: {trimmed}"
        )))
    }
}

fn auth_base_url_for(profile: &str) -> &'static str {
    if profile == PROFILE_OVERSEA {
        AUTH_BASE_OVERSEA
    } else {
        AUTH_BASE_CN
    }
}

fn display_label(uid: Option<&str>, profile: &str) -> String {
    if let Some(uid) = uid.map(str::trim).filter(|s| !s.is_empty()) {
        return uid.to_string();
    }
    if profile == PROFILE_OVERSEA {
        "Step Plan Oversea".to_string()
    } else {
        "Step Plan (CN)".to_string()
    }
}

fn build_account_id(uid: Option<&str>, profile: &str, access: &str) -> String {
    if let Some(uid) = uid.map(str::trim).filter(|s| !s.is_empty()) {
        format!("{uid}@{profile}")
    } else {
        let digest = sha256_hex(access.as_bytes());
        format!("{profile}:{}", &digest[..16])
    }
}

fn generate_poll_token() -> Result<String, AppError> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| AppError::Message("Failed to generate random poll token".into()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn is_valid_flow_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_valid_uid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'@' | b':' | b'-'))
}

fn read_trimmed_str(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn read_trimmed_str_from_map(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn read_jwt_exp(token: &str) -> Option<i64> {
    let payload_b64 = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()?;
    let payload: Value = serde_json::from_slice(&decoded).ok()?;
    payload
        .get("exp")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| v.floor() as i64)
}

fn build_login_state(raw: &Value, profile: &str, now_sec: i64) -> Option<Value> {
    let map = raw.as_object()?;
    let access_token = read_trimmed_str_from_map(map, "access_token")?;
    let refresh_token = read_trimmed_str_from_map(map, "refresh_token")?;
    let device_id = read_trimmed_str_from_map(map, "device_id")?;
    let app_id = read_trimmed_str_from_map(map, "app_id")?;
    let ttl = map
        .get("expires_in")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| v.floor() as i64)
        .unwrap_or(DEFAULT_ACCESS_TTL_SECS);
    let mut state = serde_json::json!({
        "version": 1,
        "profile": profile,
        "appId": app_id,
        "deviceId": device_id,
        "accessToken": access_token,
        "refreshToken": refresh_token,
        "accessExpiresAt": now_sec + ttl,
    });
    if let Some(refresh_exp) = read_jwt_exp(&refresh_token) {
        state["refreshExpiresAt"] = Value::from(refresh_exp);
    }
    Some(state)
}

async fn send_login_request(
    url: &str,
    method: reqwest::Method,
    poll_token: &str,
    body: Option<&Value>,
) -> Result<Value, AppError> {
    let client = crate::proxy::http_client::no_redirect_for_url(url).map_err(AppError::Message)?;
    let mut req = client
        .request(method, url)
        .header("Authorization", format!("Bearer {poll_token}"))
        .header("Accept", "application/json")
        .timeout(REQUEST_TIMEOUT);
    if let Some(body) = body {
        req = req.json(body);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| AppError::Message(format!("Step CLI login request failed: {e}")))?;

    let status = resp.status();
    let raw = resp
        .bytes()
        .await
        .map_err(|e| AppError::Message(format!("Failed to read Step CLI login response: {e}")))?;
    if raw.len() > MAX_LOGIN_BODY {
        return Err(AppError::Message(
            "Step CLI login response exceeded maximum size".into(),
        ));
    }
    let parsed: Option<Value> = if raw.iter().all(u8::is_ascii_whitespace) {
        None
    } else {
        serde_json::from_slice(&raw).ok()
    };

    let detail = parsed
        .as_ref()
        .and_then(|v| read_trimmed_str(v, "desc"))
        .map(|desc| {
            let clean: String = desc.chars().filter(|c| !c.is_control()).take(240).collect();
            format!(": {clean}")
        })
        .unwrap_or_default();

    if !status.is_success() {
        return Err(AppError::Message(format!(
            "Step CLI login request failed (HTTP {status}){detail}"
        )));
    }
    let payload = parsed
        .ok_or_else(|| AppError::Message("Step CLI login response was not valid JSON".into()))?;
    if !payload.is_object() {
        return Err(AppError::Message(
            "Step CLI login response was not a JSON object".into(),
        ));
    }
    if let Some(code) = payload.get("status") {
        if code.as_i64() != Some(0) {
            return Err(AppError::Message(format!(
                "Step CLI login was rejected{detail}"
            )));
        }
    }
    Ok(payload)
}

fn read_live_auth() -> LiveAuth {
    let Ok(path) = crate::stepcode_config::get_stepcode_auth_path() else {
        return LiveAuth::Missing;
    };
    let raw = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return LiveAuth::Missing,
        Err(_) => return LiveAuth::Invalid,
    };
    if raw.trim().is_empty() {
        return LiveAuth::Missing;
    }
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(&raw) else {
        return LiveAuth::Invalid;
    };
    let Some(entry) = root.get("step") else {
        return LiveAuth::Missing;
    };
    if entry.is_null() {
        return LiveAuth::Missing;
    }
    let Some(obj) = entry.as_object() else {
        return LiveAuth::Invalid;
    };
    if obj.get("type").and_then(Value::as_str) != Some("oauth") {
        return LiveAuth::Invalid;
    }
    let Some(access) = read_trimmed_str_from_map(obj, "access") else {
        return LiveAuth::Invalid;
    };
    let profile = match obj.get("profile").and_then(Value::as_str).map(str::trim) {
        None | Some("") | Some("step") | Some(PROFILE_CN) => PROFILE_CN.to_string(),
        Some(PROFILE_OVERSEA) => PROFILE_OVERSEA.to_string(),
        Some(_) => return LiveAuth::Invalid,
    };
    let uid = read_trimmed_str_from_map(obj, "uid").filter(|u| is_valid_uid(u));
    let id = build_account_id(uid.as_deref(), &profile, &access);
    let login = display_label(uid.as_deref(), &profile);
    LiveAuth::Valid {
        id,
        profile,
        uid,
        login,
        auth_entry: entry.clone(),
    }
}

fn read_live_login_state(expected_profile: &str) -> Option<Value> {
    let path = crate::stepcode_config::get_stepcode_login_state_path().ok()?;
    let raw = std::fs::read_to_string(&path).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let obj = value.as_object()?;
    if let Some(p) = obj.get("profile").and_then(Value::as_str) {
        if p != expected_profile {
            return None;
        }
    }
    Some(value)
}

fn absorb_live_if_collected(store: &mut StoreFile) -> (Option<String>, bool) {
    let live = read_live_auth();
    absorb_live(store, &live)
}

fn absorb_live(store: &mut StoreFile, live: &LiveAuth) -> (Option<String>, bool) {
    let LiveAuth::Valid {
        id,
        profile,
        auth_entry,
        ..
    } = live
    else {
        return (None, false);
    };
    let Some(existing) = store.accounts.get_mut(id) else {
        return (None, false);
    };
    let mut changed = false;
    if existing.auth_entry != *auth_entry {
        existing.auth_entry = auth_entry.clone();
        changed = true;
    }
    if let Some(ls) = read_live_login_state(profile) {
        if existing.login_state.as_ref() != Some(&ls) {
            existing.login_state = Some(ls);
            changed = true;
        }
    }
    (Some(id.clone()), changed)
}

fn ensure_private_parent(path: &Path) -> Result<(), AppError> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let created = !parent.exists();
    std::fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    #[cfg(not(unix))]
    let _ = created;
    #[cfg(unix)]
    if created {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| AppError::io(parent, e))?;
    }
    Ok(())
}

fn write_native_step_auth(auth_entry: &Value, login_state: Option<&Value>) -> Result<(), AppError> {
    let auth_path = crate::stepcode_config::get_stepcode_auth_path()?;
    let mut root: Map<String, Value> = match std::fs::read_to_string(&auth_path) {
        Ok(raw) if !raw.trim().is_empty() => match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Object(map)) => map,
            _ => {
                return Err(AppError::localized(
                    "stepcode.account.auth_corrupt",
                    "Step Code 的 auth.json 格式损坏，无法安全写入",
                    "Step Code auth.json is corrupt and cannot be updated safely.",
                ));
            }
        },
        Ok(_) => Map::new(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(err) => return Err(AppError::io(&auth_path, err)),
    };
    root.insert("step".to_string(), auth_entry.clone());

    let mut auth_bytes = serde_json::to_vec_pretty(&Value::Object(root))
        .map_err(|source| AppError::JsonSerialize { source })?;
    auth_bytes.push(b'\n');
    ensure_private_parent(&auth_path)?;
    crate::config::atomic_write_private(&auth_path, &auth_bytes)?;

    let login_state_path = crate::stepcode_config::get_stepcode_login_state_path()?;
    if let Some(state) = login_state {
        let mut bytes = serde_json::to_vec_pretty(state)
            .map_err(|source| AppError::JsonSerialize { source })?;
        bytes.push(b'\n');
        ensure_private_parent(&login_state_path)?;
        crate::config::atomic_write_private(&login_state_path, &bytes)?;
    } else {
        match std::fs::remove_file(&login_state_path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(AppError::io(&login_state_path, err)),
        }
    }
    Ok(())
}
