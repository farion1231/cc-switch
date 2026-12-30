//! OpenCode Console / Go official Device OAuth login, multi-account management,
//! token refresh, and Go quota querying.
//!
//! Aligns with upstream `anomalyco/opencode`:
//! - Device flow: `POST {server}/auth/device/code` & `POST {server}/auth/device/token`
//! - Profile / workspaces: `GET {server}/api/user` & `GET {server}/api/orgs`
//! - Go usage: `GET {origin}/zen/go/v1/usage` (with `x-opencode-org-id`)
//! - Credential store: OpenCode 2.x SQLite `opencode.db` (`session_v2` + `credential`
//!   tables, `integration_id = "opencode"`, `type = "oauth"`). OpenCode 1.x (including
//!   1.17.4+ / 1.19.6 that ship an unused `credential` table) cannot consume OAuth entries,
//!   so this service never reads or writes `auth.json`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OpenFlags, Transaction};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::config::{get_app_config_dir, write_json_file_private};
use crate::database::Database;
use crate::error::AppError;
use crate::opencode_config::{
    delete_credential, is_api_key_credential_value, open_v2_credential_store, opencode_config_lock,
    OPENCODE_INTEGRATION_ID,
};
use crate::proxy::http_client::upstream_for_url;
use crate::services::coding_plan::{parse_opencode_go_usage, send_opencode_go_usage};
use crate::services::subscription::{CredentialStatus, SubscriptionQuota};
use crate::sync_utils::lock_file_operation;

const CLIENT_ID: &str = "opencode-cli";
const METHOD_ID: &str = "device";
const DEFAULT_CONSOLE_SERVER: &str = "https://opencode.ai/console";
const USER_AGENT: &str = concat!("cc-switch/", env!("CARGO_PKG_VERSION"));
const REFRESH_MARGIN_MS: i64 = 5 * 60 * 1000;
const STORE_FILENAME: &str = "opencode_oauth_accounts.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpencodeOAuthStatus {
    pub accounts: Vec<OpencodeOAuthAccount>,
    pub current_account_id: Option<String>,
    pub active_is_api_key: bool,
    #[serde(default)]
    pub v2_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpencodeOAuthAccount {
    pub id: String,
    pub email: Option<String>,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
    pub label: String,
    pub server: String,
    pub authenticated: bool,
    pub expires_at: Option<i64>,
    pub authenticated_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpencodeLoginStart {
    pub flow_id: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpencodeLoginPoll {
    pub authenticated: bool,
    pub interval: u64,
    pub ended: Option<&'static str>,
    pub account_id: Option<String>,
}

impl OpencodeLoginPoll {
    fn pending(interval: u64) -> Self {
        Self {
            authenticated: false,
            interval,
            ended: None,
            account_id: None,
        }
    }

    fn ended(reason: &'static str) -> Self {
        Self {
            authenticated: false,
            interval: 0,
            ended: Some(reason),
            account_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct StoredOAuthAccount {
    id: String,
    label: String,
    access: String,
    refresh: String,
    expires: i64,
    #[serde(default)]
    server: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    org_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    org_name: Option<String>,
    #[serde(default)]
    rejected: bool,
    #[serde(default)]
    time_created: i64,
}

impl StoredOAuthAccount {
    fn normalized_server(&self) -> String {
        normalize_console_server(&self.server)
    }

    fn is_authenticated(&self) -> bool {
        !self.rejected && (!self.access.is_empty() || !self.refresh.is_empty())
    }

    fn to_credential_value(&self) -> Value {
        let mut metadata = json!({"server": self.normalized_server()});
        for (key, field) in [
            ("accountID", &self.account_id),
            ("email", &self.email),
            ("orgID", &self.org_id),
            ("orgName", &self.org_name),
        ] {
            if let Some(value) = field {
                metadata[key] = json!(value);
            }
        }
        if self.rejected {
            metadata["rejected"] = json!(true);
        }
        json!({
            "type": "oauth",
            "methodID": METHOD_ID,
            "access": self.access,
            "refresh": self.refresh,
            "expires": self.expires.max(0),
            "metadata": metadata,
        })
    }

    fn from_credential_row(
        id: String,
        label: String,
        value: &Value,
        time_created: i64,
    ) -> Option<Self> {
        if value.get("type").and_then(Value::as_str) != Some("oauth") {
            return None;
        }
        let meta = &value["metadata"];
        let opt_str = |key: &str| non_empty_str(&meta[key]).map(str::to_owned);
        let access = value["access"].as_str().unwrap_or_default().to_owned();
        let refresh = value["refresh"].as_str().unwrap_or_default().to_owned();
        let expires = value["expires"]
            .as_i64()
            .or_else(|| value["expires"].as_f64().map(|f| f as i64))
            .unwrap_or_default();
        let rejected = meta["rejected"].as_bool().unwrap_or(false);
        let server = normalize_console_server(meta["server"].as_str().unwrap_or_default());
        let account_id = opt_str("accountID").or_else(|| opt_str("accountId"));
        let email = opt_str("email");
        let org_id = opt_str("orgID").or_else(|| opt_str("orgId"));
        let org_name = opt_str("orgName");
        let resolved_label = if !label.trim().is_empty() && label.trim() != "OAuth" {
            label.trim().to_string()
        } else {
            org_name
                .clone()
                .or_else(|| email.clone())
                .unwrap_or_else(|| "OpenCode".to_string())
        };
        Some(Self {
            id,
            label: resolved_label,
            access,
            refresh,
            expires,
            server,
            account_id,
            email,
            org_id,
            org_name,
            rejected,
            time_created,
        })
    }

    fn to_public(&self) -> OpencodeOAuthAccount {
        let authenticated = self.is_authenticated();
        OpencodeOAuthAccount {
            id: self.id.clone(),
            email: self.email.clone(),
            org_id: self.org_id.clone(),
            org_name: self.org_name.clone(),
            label: self.label.clone(),
            server: self.normalized_server(),
            authenticated,
            expires_at: (self.expires > 0).then_some(self.expires),
            authenticated_at: (self.time_created > 0).then_some(self.time_created),
            error: (!authenticated).then(|| "Session expired, please sign in again".to_string()),
        }
    }

    fn matches_identity(&self, other: &Self) -> bool {
        self.org_id == other.org_id
            && ((self.account_id.is_some() && self.account_id == other.account_id)
                || self
                    .email
                    .as_ref()
                    .zip(other.email.as_ref())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b)))
    }

    fn can_rebind_to(&self, incoming: &Self) -> bool {
        self.matches_identity(incoming)
            || (self.account_id.is_none() && self.email.is_none() && self.org_id.is_none())
    }

    fn enrich_from(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (field, cached) in [
            (&mut self.account_id, &other.account_id),
            (&mut self.email, &other.email),
            (&mut self.org_id, &other.org_id),
            (&mut self.org_name, &other.org_name),
        ] {
            if field.is_none() && cached.is_some() {
                field.clone_from(cached);
                changed = true;
            }
        }
        if (self.label.is_empty() || self.label == "OpenCode" || self.label == "OAuth")
            && !other.label.is_empty()
            && other.label != "OpenCode"
            && other.label != "OAuth"
        {
            self.label = other.label.clone();
            changed = true;
        }
        changed
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct MirrorStore {
    #[serde(default)]
    accounts: Vec<StoredOAuthAccount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current_account_id: Option<String>,
    /// True once SQLite `credential` table has been observed and migrated.
    /// Prevents deleted or externally removed SQLite rows from being resurrected.
    #[serde(default)]
    sqlite_synced: bool,
}

#[derive(Clone)]
struct TokenExchange {
    access_token: String,
    refresh_token: String,
    expires: i64,
    org_id: Option<String>,
}

impl TokenExchange {
    fn parse(payload: &Value) -> Result<Self, String> {
        let required = |key: &str| {
            payload[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("OpenCode token response missing {key}"))
        };
        let expires = payload["expires_in"]
            .as_i64()
            .filter(|seconds| *seconds > 0)
            .map(|seconds| now_millis().saturating_add(seconds.saturating_mul(1000)))
            .unwrap_or_default();
        Ok(Self {
            access_token: required("access_token")?,
            refresh_token: required("refresh_token")?,
            expires,
            org_id: non_empty_str(&payload["org_id"]).map(str::to_owned),
        })
    }
}

#[derive(Clone)]
struct PendingLogin {
    polling: bool,
    server: String,
    device_code: String,
    target_account_id: Option<String>,
    expires: Instant,
    next_poll: Instant,
    interval: u64,
    /// Cache exchanged token so transient `/api/user` or `/api/orgs` failures
    /// can retry without consuming the single-use `device_code` again.
    token: Option<TokenExchange>,
}

static PENDING_LOGINS: LazyLock<Mutex<HashMap<String, PendingLogin>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static REFRESH_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn non_empty_str(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn normalize_console_server(server: &str) -> String {
    let trimmed = server.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://console.opencode.ai") {
        if rest.is_empty() || rest.starts_with('/') {
            return format!("{DEFAULT_CONSOLE_SERVER}{rest}");
        }
    }
    if trimmed.is_empty() {
        DEFAULT_CONSOLE_SERVER.to_string()
    } else {
        trimmed.to_string()
    }
}

fn origin_of(server: &str) -> Result<String, String> {
    let parsed =
        url::Url::parse(server).map_err(|e| format!("Invalid OpenCode server URL: {e}"))?;
    Ok(parsed.origin().ascii_serialization())
}

fn resolve_verification_uri(server: &str, raw_uri: &str) -> Result<String, String> {
    let base = url::Url::parse(&format!("{}/", server.trim_end_matches('/')))
        .map_err(|e| format!("Invalid OpenCode server URL: {e}"))?;
    let resolved = base
        .join(raw_uri.trim())
        .map_err(|e| format!("Invalid OpenCode verification URL: {e}"))?;
    if !matches!(resolved.scheme(), "http" | "https") {
        return Err("OpenCode verification URL must use http or https".to_string());
    }
    Ok(resolved.to_string())
}

fn new_credential_id() -> String {
    let ms = now_millis().max(0) as u64;
    let uuid_hex = uuid::Uuid::new_v4().simple().to_string();
    format!("cred_{ms:012x}{}", &uuid_hex[..14])
}

fn mirror_store_path() -> PathBuf {
    get_app_config_dir().join(STORE_FILENAME)
}

fn read_mirror_store() -> MirrorStore {
    let path = mirror_store_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return MirrorStore::default();
    };
    serde_json::from_str::<MirrorStore>(&text).unwrap_or_default()
}

fn write_mirror_store(store: &MirrorStore) -> Result<(), AppError> {
    write_json_file_private(&mirror_store_path(), store)
}

fn write_oauth_row(
    tx: &Transaction<'_>,
    account: &StoredOAuthAccount,
    activate: bool,
    exists: bool,
) -> Result<(), AppError> {
    if activate {
        tx.execute(
            "UPDATE credential SET active = 0 WHERE integration_id = ?1",
            [OPENCODE_INTEGRATION_ID],
        )?;
    }
    let encoded = account.to_credential_value().to_string();
    let now = now_millis();
    // Some OpenCode schemas omit one or both optional columns.
    let method = Database::has_column(tx, "credential", "method_id")?;
    let updated = Database::has_column(tx, "credential", "time_updated")?;
    if exists {
        let method_sql = if method { ", method_id = 'device'" } else { "" };
        let updated_sql = if updated { ", time_updated = ?6" } else { "" };
        let sql = format!(
            "UPDATE credential SET label = ?1, value = ?2, active = CASE WHEN ?3 THEN 1 ELSE active END
             {method_sql}{updated_sql} WHERE id = ?4 AND integration_id = ?5"
        );
        let mut args: Vec<&dyn rusqlite::ToSql> = vec![
            &account.label,
            &encoded,
            &activate,
            &account.id,
            &OPENCODE_INTEGRATION_ID,
        ];
        if updated {
            args.push(&now);
        }
        tx.execute(&sql, args.as_slice())?;
    } else {
        let created = if account.time_created > 0 {
            account.time_created
        } else {
            now
        };
        let (method_col, method_val) = if method {
            (", method_id", ", 'device'")
        } else {
            ("", "")
        };
        let (updated_col, updated_val) = if updated {
            (", time_updated", ", ?7")
        } else {
            ("", "")
        };
        let sql = format!(
            "INSERT INTO credential (id, integration_id, label, value, active, time_created{method_col}{updated_col})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6{method_val}{updated_val})"
        );
        let mut args: Vec<&dyn rusqlite::ToSql> = vec![
            &account.id,
            &OPENCODE_INTEGRATION_ID,
            &account.label,
            &encoded,
            &activate,
            &created,
        ];
        if updated {
            args.push(&now);
        }
        tx.execute(&sql, args.as_slice())?;
    }
    Ok(())
}

type ActiveCredentialRow = (String, Value);

fn read_sqlite_accounts(
    conn: &Connection,
) -> Result<(Vec<StoredOAuthAccount>, Option<ActiveCredentialRow>), AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, label, value, COALESCE(time_created, 0)
         FROM credential WHERE integration_id = ?1
         ORDER BY COALESCE(active, 0) DESC, COALESCE(time_created, 0) DESC, id DESC",
    )?;
    let mut rows = stmt.query([OPENCODE_INTEGRATION_ID])?;
    let mut accounts = Vec::new();
    let mut active = None;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let raw: String = row.get(2)?;
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Some(account) =
            StoredOAuthAccount::from_credential_row(id.clone(), row.get(1)?, &value, row.get(3)?)
        {
            accounts.push(account);
        }
        if active.is_none() {
            active = Some((id, value));
        }
    }
    Ok((accounts, active))
}

const V2_REQUIRED_ERROR: &str = "OpenCode official account sign-in requires OpenCode 2.x.";

fn oauth_db() -> Result<Connection, AppError> {
    open_v2_credential_store(OpenFlags::SQLITE_OPEN_READ_WRITE)?
        .ok_or_else(|| AppError::InvalidInput(V2_REQUIRED_ERROR.to_string()))
}

fn synced_accounts_locked() -> Result<(MirrorStore, bool), AppError> {
    let Some(mut conn) = open_v2_credential_store(OpenFlags::SQLITE_OPEN_READ_WRITE)? else {
        return Ok((MirrorStore::default(), false));
    };
    let mirror = read_mirror_store();
    let tx = conn.transaction()?;
    let (mut accounts, mut active) = read_sqlite_accounts(&tx)?;
    // Only the first migration may insert missing accounts. Later deletions are authoritative.
    let mut inserted = false;
    for cached in &mirror.accounts {
        if let Some(existing) = accounts
            .iter_mut()
            .find(|a| a.id == cached.id || a.matches_identity(cached))
        {
            if existing.enrich_from(cached) {
                write_oauth_row(&tx, existing, false, true)?;
            }
        } else if !mirror.sqlite_synced && cached.is_authenticated() {
            let activate =
                active.is_none() && mirror.current_account_id.as_ref() == Some(&cached.id);
            write_oauth_row(&tx, cached, activate, false)?;
            inserted = true;
        }
    }
    if inserted {
        (accounts, active) = read_sqlite_accounts(&tx)?;
    }
    tx.commit()?;
    let (current_account_id, active_is_api_key) = match active {
        Some((id, value)) if value["type"] == "oauth" => (Some(id), false),
        Some((_, value)) => (None, is_api_key_credential_value(&value)),
        None => (None, false),
    };
    let synced = MirrorStore {
        accounts,
        current_account_id,
        sqlite_synced: true,
    };
    if synced != mirror {
        if let Err(error) = write_mirror_store(&synced) {
            log::warn!("Failed to update OpenCode account mirror: {error}");
        }
    }
    Ok((synced, active_is_api_key))
}

fn status_from_store_locked() -> Result<OpencodeOAuthStatus, AppError> {
    let (store, active_is_api_key) = synced_accounts_locked()?;
    Ok(OpencodeOAuthStatus {
        accounts: store
            .accounts
            .iter()
            .map(StoredOAuthAccount::to_public)
            .collect(),
        current_account_id: store.current_account_id,
        active_is_api_key,
        v2_required: !store.sqlite_synced,
    })
}

fn save_login_locked(
    mut account: StoredOAuthAccount,
    reauth_target_id: Option<&str>,
) -> Result<StoredOAuthAccount, AppError> {
    let mut conn = oauth_db()?;
    let tx = conn.transaction()?;
    let (accounts, _) = read_sqlite_accounts(&tx)?;
    let matched = accounts
        .iter()
        .find(|a| a.matches_identity(&account))
        .or_else(|| {
            reauth_target_id.and_then(|target| {
                accounts
                    .iter()
                    .find(|a| a.id == target && a.can_rebind_to(&account))
            })
        });
    if let Some(prev) = matched {
        account.id.clone_from(&prev.id);
        if prev.time_created > 0 {
            account.time_created = prev.time_created;
        }
    }
    write_oauth_row(&tx, &account, true, matched.is_some())?;
    tx.commit()?;
    save_mirror_account(&account, true)?;
    Ok(account)
}

fn save_mirror_account(account: &StoredOAuthAccount, activate: bool) -> Result<(), AppError> {
    let mut mirror = read_mirror_store();
    if let Some(previous) = mirror.accounts.iter_mut().find(|a| a.id == account.id) {
        previous.clone_from(account);
    } else {
        mirror.accounts.insert(0, account.clone());
    }
    if activate {
        mirror.current_account_id = Some(account.id.clone());
    }
    mirror.sqlite_synced = true;
    write_mirror_store(&mirror)
}

fn find_account_locked(account_id: &str) -> Result<Option<StoredOAuthAccount>, AppError> {
    let (store, _) = synced_accounts_locked()?;
    Ok(store.accounts.into_iter().find(|a| a.id == account_id))
}

pub fn status() -> Result<OpencodeOAuthStatus, AppError> {
    let _guard = lock_file_operation(opencode_config_lock());
    status_from_store_locked()
}

pub async fn start_login(account_id: Option<String>) -> Result<OpencodeLoginStart, String> {
    let server = if let Some(ref target_id) = account_id {
        let _guard = lock_file_operation(opencode_config_lock());
        find_account_locked(target_id)
            .ok()
            .flatten()
            .map(|a| a.normalized_server())
            .unwrap_or_else(|| DEFAULT_CONSOLE_SERVER.to_string())
    } else {
        DEFAULT_CONSOLE_SERVER.to_string()
    };
    start_login_at(&server, account_id).await
}

async fn start_login_at(
    server: &str,
    target_account_id: Option<String>,
) -> Result<OpencodeLoginStart, String> {
    {
        let _guard = lock_file_operation(opencode_config_lock());
        if open_v2_credential_store(OpenFlags::SQLITE_OPEN_READ_ONLY)?.is_none() {
            return Err(V2_REQUIRED_ERROR.to_string());
        }
    }
    let server = normalize_console_server(server);
    let url = format!("{server}/auth/device/code");
    let (_, client) = upstream_for_url(&url);
    let resp = client
        .post(&url)
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .timeout(Duration::from_secs(15))
        .json(&json!({
            "client_id": CLIENT_ID,
            "supports_org_scope": true,
        }))
        .send()
        .await
        .map_err(|e| format!("Failed to reach OpenCode OAuth server: {e}"))?;
    let status = resp.status();
    let payload: Value = resp
        .json()
        .await
        .map_err(|_| format!("Unexpected OpenCode OAuth response (HTTP {status})"))?;
    if !status.is_success() {
        let msg = payload
            .get("error_description")
            .or_else(|| payload.get("message"))
            .or_else(|| payload.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("request rejected");
        return Err(format!(
            "Failed to start OpenCode sign-in (HTTP {status}): {msg}"
        ));
    }

    let device_code = payload["device_code"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("OpenCode OAuth response missing device_code")?
        .to_string();
    let user_code = payload["user_code"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("OpenCode OAuth response missing user_code")?
        .to_string();
    let raw_uri = payload["verification_uri_complete"]
        .as_str()
        .or_else(|| payload["verification_uri"].as_str())
        .filter(|s| !s.is_empty())
        .ok_or("OpenCode OAuth response missing verification URI")?;
    let verification_uri = resolve_verification_uri(&server, raw_uri)?;
    let expires_in = payload["expires_in"]
        .as_u64()
        .unwrap_or(600)
        .clamp(30, 3600);
    let interval = payload["interval"].as_u64().unwrap_or(5).clamp(1, 60);

    let flow_id = uuid::Uuid::new_v4().to_string();
    let mut pending = PENDING_LOGINS.lock().await;
    pending.retain(|_, flow| Instant::now() < flow.expires);
    pending.insert(
        flow_id.clone(),
        PendingLogin {
            polling: false,
            server,
            device_code,
            target_account_id,
            expires: Instant::now() + Duration::from_secs(expires_in),
            next_poll: Instant::now(),
            interval,
            token: None,
        },
    );

    Ok(OpencodeLoginStart {
        flow_id,
        user_code,
        verification_uri,
        expires_in,
        interval,
    })
}

async fn fetch_json_bearer(url: &str, token: &str) -> Result<Value, String> {
    let (_, client) = upstream_for_url(url);
    let resp = client
        .get(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("Network error reaching OpenCode Console: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("OpenCode Console returned HTTP {status} for {url}"));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("Invalid JSON from OpenCode Console: {e}"))
}

async fn build_account_from_token(
    server: &str,
    token: &TokenExchange,
) -> Result<StoredOAuthAccount, String> {
    let user_url = format!("{server}/api/user");
    let orgs_url = format!("{server}/api/orgs");
    let (user_res, orgs_res) = tokio::join!(
        fetch_json_bearer(&user_url, &token.access_token),
        fetch_json_bearer(&orgs_url, &token.access_token),
    );
    let user = user_res?;
    let orgs_value = orgs_res?;
    let orgs = orgs_value
        .as_array()
        .ok_or("OpenCode /api/orgs response was not an array")?;

    let mut parsed_orgs: Vec<(String, String)> = orgs
        .iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.trim().to_string();
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&id)
                .to_string();
            (!id.is_empty()).then_some((id, name))
        })
        .collect();
    parsed_orgs.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let selected_org = match token.org_id.as_deref().filter(|s| !s.is_empty()) {
        Some(target_org) => {
            let found = parsed_orgs
                .into_iter()
                .find(|(id, _)| id == target_org)
                .ok_or_else(|| format!("OpenCode organization not found: {target_org}"))?;
            Some(found)
        }
        None => parsed_orgs.into_iter().next(),
    };

    let account_id = non_empty_str(&user["id"]).map(str::to_owned);
    let email = non_empty_str(&user["email"]).map(str::to_owned);
    let (org_id, org_name) = selected_org.unzip();
    let label = org_name
        .clone()
        .or_else(|| email.clone())
        .unwrap_or_else(|| "OpenCode".to_string());
    Ok(StoredOAuthAccount {
        id: new_credential_id(),
        label,
        access: token.access_token.clone(),
        refresh: token.refresh_token.clone(),
        expires: token.expires,
        server: normalize_console_server(server),
        account_id,
        email,
        org_id,
        org_name,
        rejected: false,
        time_created: now_millis(),
    })
}

pub async fn poll_login(flow_id: &str) -> Result<OpencodeLoginPoll, String> {
    let snapshot = {
        let mut pending = PENDING_LOGINS.lock().await;
        let Some(flow) = pending.get_mut(flow_id) else {
            return Ok(OpencodeLoginPoll::ended("missing"));
        };
        if Instant::now() >= flow.expires {
            pending.remove(flow_id);
            return Ok(OpencodeLoginPoll::ended("expired"));
        }
        if flow.polling || Instant::now() < flow.next_poll {
            return Ok(OpencodeLoginPoll::pending(flow.interval));
        }
        flow.polling = true;
        flow.clone()
    };

    async fn finish_pending(flow_id: &str) {
        let mut pending = PENDING_LOGINS.lock().await;
        if let Some(flow) = pending.get_mut(flow_id) {
            flow.polling = false;
            flow.next_poll = Instant::now() + Duration::from_secs(flow.interval);
        }
    }

    let token = if let Some(cached) = snapshot.token {
        cached
    } else {
        let url = format!("{}/auth/device/token", snapshot.server);
        let (_, client) = upstream_for_url(&url);
        let resp = match client
            .post(&url)
            .header("Accept", "application/json")
            .header("User-Agent", USER_AGENT)
            .timeout(Duration::from_secs(15))
            .json(&json!({
                "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                "device_code": snapshot.device_code,
                "client_id": CLIENT_ID,
            }))
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(e) => {
                finish_pending(flow_id).await;
                return Err(format!("Network error polling OpenCode sign-in: {e}"));
            }
        };
        let status = resp.status();
        let payload: Value = match resp.json().await {
            Ok(v) => v,
            Err(_) => {
                finish_pending(flow_id).await;
                return Err(format!(
                    "Unexpected OpenCode token response (HTTP {status})"
                ));
            }
        };

        if payload["access_token"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        {
            let exchanged = match TokenExchange::parse(&payload) {
                Ok(token) => token,
                Err(e) => {
                    PENDING_LOGINS.lock().await.remove(flow_id);
                    return Err(e);
                }
            };
            let mut pending = PENDING_LOGINS.lock().await;
            if let Some(flow) = pending.get_mut(flow_id) {
                flow.token = Some(exchanged.clone());
            }
            exchanged
        } else {
            let err_code = payload.get("error").and_then(Value::as_str).unwrap_or("");
            match err_code {
                "authorization_pending" => {
                    finish_pending(flow_id).await;
                    return Ok(OpencodeLoginPoll::pending(snapshot.interval));
                }
                "slow_down" => {
                    let mut pending = PENDING_LOGINS.lock().await;
                    let next_interval = if let Some(flow) = pending.get_mut(flow_id) {
                        flow.interval = (flow.interval + 5).min(60);
                        flow.polling = false;
                        flow.next_poll = Instant::now() + Duration::from_secs(flow.interval);
                        flow.interval
                    } else {
                        snapshot.interval + 5
                    };
                    return Ok(OpencodeLoginPoll::pending(next_interval));
                }
                "expired_token" => {
                    PENDING_LOGINS.lock().await.remove(flow_id);
                    return Ok(OpencodeLoginPoll::ended("expired"));
                }
                "access_denied" => {
                    PENDING_LOGINS.lock().await.remove(flow_id);
                    return Ok(OpencodeLoginPoll::ended("denied"));
                }
                _ => {
                    PENDING_LOGINS.lock().await.remove(flow_id);
                    let detail = payload
                        .get("error_description")
                        .or_else(|| payload.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or(if err_code.is_empty() {
                            "sign-in failed"
                        } else {
                            err_code
                        });
                    return Err(format!("OpenCode sign-in failed (HTTP {status}): {detail}"));
                }
            }
        }
    };

    let account = match build_account_from_token(&snapshot.server, &token).await {
        Ok(acc) => acc,
        Err(e) => {
            finish_pending(flow_id).await;
            return Err(e);
        }
    };

    let claimed = PENDING_LOGINS.lock().await.remove(flow_id);
    let Some(mut claimed) = claimed else {
        return Ok(OpencodeLoginPoll::ended("cancelled"));
    };

    let saved = {
        let _guard = lock_file_operation(opencode_config_lock());
        match save_login_locked(account, claimed.target_account_id.as_deref()) {
            Ok(acc) => acc,
            Err(e) => {
                drop(_guard);
                claimed.polling = false;
                claimed.next_poll = Instant::now() + Duration::from_secs(claimed.interval);
                PENDING_LOGINS
                    .lock()
                    .await
                    .insert(flow_id.to_string(), claimed);
                return Err(e.to_string());
            }
        }
    };

    Ok(OpencodeLoginPoll {
        authenticated: true,
        interval: 0,
        ended: None,
        account_id: Some(saved.id),
    })
}

pub async fn cancel_login(flow_id: &str) -> bool {
    PENDING_LOGINS.lock().await.remove(flow_id).is_some()
}

pub fn use_account(account_id: &str) -> Result<OpencodeOAuthStatus, AppError> {
    let _guard = lock_file_operation(opencode_config_lock());
    let mut conn = oauth_db()?;
    let tx = conn.transaction()?;
    let (accounts, _) = read_sqlite_accounts(&tx)?;
    let target = accounts
        .iter()
        .find(|a| a.id == account_id)
        .ok_or_else(|| {
            AppError::InvalidInput(format!("OpenCode OAuth account not found: {account_id}"))
        })?;
    if !target.is_authenticated() {
        return Err(AppError::InvalidInput(
            "This OpenCode session has expired. Please sign in again.".to_string(),
        ));
    }
    tx.execute(
        "UPDATE credential SET active = 0 WHERE integration_id = ?1",
        [OPENCODE_INTEGRATION_ID],
    )?;
    if Database::has_column(&tx, "credential", "time_updated")? {
        tx.execute(
            "UPDATE credential SET active = 1, time_updated = ?1 WHERE id = ?2",
            params![now_millis(), account_id],
        )?;
    } else {
        tx.execute(
            "UPDATE credential SET active = 1 WHERE id = ?1",
            [account_id],
        )?;
    }
    tx.commit()?;
    status_from_store_locked()
}

async fn revoke_refresh_token(server: &str, refresh_token: &str) {
    if refresh_token.is_empty() {
        return;
    }
    let url = format!("{}/auth/oauth/revoke", normalize_console_server(server));
    let (_, client) = upstream_for_url(&url);
    let _ = client
        .post(&url)
        .timeout(Duration::from_secs(3))
        .header("User-Agent", USER_AGENT)
        .form(&[
            ("token", refresh_token),
            ("token_type_hint", "refresh_token"),
            ("client_id", CLIENT_ID),
        ])
        .send()
        .await;
}

pub async fn remove_account(account_id: &str) -> Result<OpencodeOAuthStatus, AppError> {
    let target = {
        let _guard = lock_file_operation(opencode_config_lock());
        find_account_locked(account_id)?
    };
    if let Some(ref acc) = target {
        revoke_refresh_token(&acc.normalized_server(), &acc.refresh).await;
    }

    let _guard = lock_file_operation(opencode_config_lock());
    if let Some(target) = target {
        let mut conn = oauth_db()?;
        let tx = conn.transaction()?;
        let (accounts, _) = read_sqlite_accounts(&tx)?;
        if accounts
            .iter()
            .any(|a| a.id == target.id && a.refresh == target.refresh)
        {
            delete_credential(&tx, OPENCODE_INTEGRATION_ID, account_id)?;
        }
        tx.commit()?;
    }
    status_from_store_locked()
}

fn expired_quota(message: String) -> SubscriptionQuota {
    SubscriptionQuota {
        credential_message: Some("Session expired".to_string()),
        ..SubscriptionQuota::error("opencode_oauth", CredentialStatus::Expired, message)
    }
}

// Compare and write in one transaction. A late refresh (or 401) must not replace a newer login.
fn commit_refresh(
    expected: &StoredOAuthAccount,
    token: Option<TokenExchange>,
) -> Result<Option<StoredOAuthAccount>, AppError> {
    let _guard = lock_file_operation(opencode_config_lock());
    let mut conn = oauth_db()?;
    let tx = conn.transaction()?;
    let (accounts, _) = read_sqlite_accounts(&tx)?;
    let Some(mut account) = accounts
        .into_iter()
        .find(|a| a.id == expected.id && a.is_authenticated())
    else {
        return Ok(None);
    };
    if account.access != expected.access || account.refresh != expected.refresh {
        return Ok(Some(account));
    }
    if let Some(token) = token {
        account.access = token.access_token;
        account.refresh = token.refresh_token;
        account.expires = token.expires;
        if let Some(org_id) = token
            .org_id
            .filter(|id| Some(id) != account.org_id.as_ref())
        {
            account.org_name = Some(org_id.clone());
            account.org_id = Some(org_id);
        }
    } else {
        account.access.clear();
        account.refresh.clear();
        account.expires = 0;
        account.rejected = true;
    }
    write_oauth_row(&tx, &account, false, true)?;
    tx.commit()?;
    save_mirror_account(&account, false)?;
    Ok((!account.rejected).then_some(account))
}

async fn refresh_account_token(
    current: &StoredOAuthAccount,
) -> Result<Option<StoredOAuthAccount>, String> {
    let _refresh_guard = REFRESH_LOCK.lock().await;
    let latest = {
        let _guard = lock_file_operation(opencode_config_lock());
        find_account_locked(&current.id)?
    };
    let Some(latest) = latest.filter(StoredOAuthAccount::is_authenticated) else {
        return Ok(None);
    };
    if latest.access != current.access && latest.expires > now_millis() + REFRESH_MARGIN_MS {
        return Ok(Some(latest));
    }

    let url = format!("{}/auth/device/token", latest.normalized_server());
    let (_, client) = upstream_for_url(&url);
    let resp = client
        .post(&url)
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .timeout(Duration::from_secs(15))
        .json(&json!({
            "grant_type": "refresh_token",
            "refresh_token": latest.refresh,
            "client_id": CLIENT_ID,
        }))
        .send()
        .await
        .map_err(|e| format!("Network error refreshing session: {e}"))?;
    let status = resp.status();
    let payload: Value = resp.json().await.unwrap_or(Value::Null);
    let token = if status == reqwest::StatusCode::UNAUTHORIZED
        || (status == reqwest::StatusCode::BAD_REQUEST && payload["error"] == "invalid_grant")
    {
        None
    } else if status.is_success() {
        Some(TokenExchange::parse(&payload)?)
    } else {
        return Err(format!(
            "Failed to refresh OpenCode session (HTTP {status})"
        ));
    };
    Ok(commit_refresh(&latest, token)?)
}

pub async fn quota(account_id: &str) -> Result<SubscriptionQuota, String> {
    let account = {
        let _guard = lock_file_operation(opencode_config_lock());
        find_account_locked(account_id)?
    }
    .ok_or_else(|| format!("OpenCode OAuth account not found: {account_id}"))?;
    let expired = || {
        expired_quota(
            "Authentication failed: OpenCode session expired, please sign in again".to_string(),
        )
    };
    if !account.is_authenticated() {
        return Ok(expired());
    }

    // Refresh at most once, either proactively or after a 401.
    if account.expires <= 0 || account.expires > now_millis() + REFRESH_MARGIN_MS {
        let (status, raw) = fetch_go_usage(&account).await?;
        if status != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(go_quota(status, &raw));
        }
    }
    let Some(account) = refresh_account_token(&account).await? else {
        return Ok(expired());
    };
    let (status, raw) = fetch_go_usage(&account).await?;
    if status == reqwest::StatusCode::UNAUTHORIZED {
        commit_refresh(&account, None)?;
        return Ok(expired_quota(format!(
            "Authentication failed (HTTP {status})"
        )));
    }
    Ok(go_quota(status, &raw))
}

async fn fetch_go_usage(
    account: &StoredOAuthAccount,
) -> Result<(reqwest::StatusCode, bytes::Bytes), String> {
    let origin = origin_of(&account.normalized_server())?;
    send_opencode_go_usage(
        &format!("{origin}/zen/go/v1/usage"),
        &account.access,
        account.org_id.as_deref(),
    )
    .await
}

fn go_quota(status: reqwest::StatusCode, raw: &[u8]) -> SubscriptionQuota {
    let mut quota = parse_opencode_go_usage(status, raw);
    quota.tool = "opencode_oauth".to_string();
    if !quota.tiers.is_empty() {
        quota.plan_name = Some("Go".to_string());
    }
    quota
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opencode_config::get_opencode_db_path;
    use crate::test_support::EnvVars;
    use serial_test::serial;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex as StdMutex};

    struct TestEnv {
        _dir: tempfile::TempDir,
        _env: EnvVars,
    }

    impl TestEnv {
        fn new() -> Self {
            let dir = tempfile::TempDir::new().unwrap();
            let home = dir.path();
            let data = home.join(".local").join("share");
            let state = home.join(".local").join("state");
            std::fs::create_dir_all(data.join("opencode")).unwrap();
            std::fs::create_dir_all(state.join("opencode")).unwrap();
            let env = EnvVars::new()
                .set("CC_SWITCH_TEST_HOME", home)
                .set("XDG_DATA_HOME", &data)
                .set("XDG_STATE_HOME", &state);
            Self {
                _dir: dir,
                _env: env,
            }
        }

        fn create_v2_db(&self) -> PathBuf {
            let db_path = get_opencode_db_path();
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE session_v2 (id TEXT PRIMARY KEY);
                 CREATE TABLE credential (
                    id TEXT PRIMARY KEY,
                    integration_id TEXT,
                    label TEXT NOT NULL,
                    value TEXT NOT NULL,
                    connector_id TEXT,
                    method_id TEXT,
                    active INTEGER,
                    time_created INTEGER NOT NULL,
                    time_updated INTEGER NOT NULL
                );",
            )
            .unwrap();
            db_path
        }
    }

    fn spawn_mock_server<F>(
        handler: F,
    ) -> (
        String,
        Arc<StdMutex<Vec<String>>>,
        std::thread::JoinHandle<()>,
    )
    where
        F: Fn(&str, &str, &str) -> (u16, String) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let log = Arc::new(StdMutex::new(Vec::new()));
        let log_clone = log.clone();
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming().take(12) {
                let Ok(mut stream) = stream else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = vec![0u8; 8192];
                let Ok(n) = stream.read(&mut buf) else {
                    continue;
                };
                if n == 0 {
                    continue;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = raw.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let body = raw.split("\r\n\r\n").nth(1).unwrap_or("");
                log_clone.lock().unwrap().push(raw.clone());
                let (code, resp_body) = handler(method, path, body);
                let reason = match code {
                    200 => "OK",
                    400 => "Bad Request",
                    401 => "Unauthorized",
                    403 => "Forbidden",
                    _ => "Error",
                };
                let resp = format!(
                    "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                if path == "/__stop" {
                    break;
                }
            }
        });
        (format!("http://127.0.0.1:{}", addr.port()), log, handle)
    }

    #[test]
    fn resolve_verification_uri_handles_relative_console_path() {
        assert_eq!(
            resolve_verification_uri(
                "https://opencode.ai/console",
                "/console/device?user_code=ABCD-EFGH&client_id=opencode-cli"
            )
            .unwrap(),
            "https://opencode.ai/console/device?user_code=ABCD-EFGH&client_id=opencode-cli"
        );
        assert_eq!(
            normalize_console_server("https://console.opencode.ai/"),
            "https://opencode.ai/console"
        );
    }

    #[test]
    fn oauth_insert_and_refresh_support_optional_columns() {
        for columns in [
            "",
            ", method_id TEXT",
            ", time_updated INTEGER NOT NULL",
            ", method_id TEXT, time_updated INTEGER NOT NULL",
        ] {
            let mut conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(&format!(
                "CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, label TEXT,
                 value TEXT, active INTEGER, time_created INTEGER{columns})"
            ))
            .unwrap();
            let tx = conn.transaction().unwrap();
            let mut account = StoredOAuthAccount::from_credential_row(
                "cred".into(),
                "team".into(),
                &json!({"type": "oauth", "access": "old"}),
                1,
            )
            .unwrap();
            write_oauth_row(&tx, &account, true, false).unwrap();
            account.access = "new".into();
            write_oauth_row(&tx, &account, false, true).unwrap();
            let (accounts, _) = read_sqlite_accounts(&tx).unwrap();
            assert_eq!(accounts, [account]);
        }
    }

    #[tokio::test]
    #[serial]
    async fn device_login_roundtrip_and_v2_sqlite_account_lifecycle() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let env = TestEnv::new();
        let db_path = env.create_v2_db();
        // Seed an existing API key row on integration_id = "opencode" to verify preservation
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO credential VALUES ('k1', 'opencode', 'API key', '{\"type\":\"key\",\"key\":\"oc_sk_keep\"}', NULL, NULL, 1, 10, 10)",
            [],
        )
        .unwrap();
        drop(conn);

        let token_calls = Arc::new(StdMutex::new(0usize));
        let token_calls_srv = token_calls.clone();
        let (base_url, reqs, _handle) = spawn_mock_server(move |_method, path, body| {
            match path {
                "/console/auth/device/code" => (
                    200,
                    json!({
                        "device_code": "dev-123",
                        "user_code": "ABCD-1234",
                        "verification_uri": "/console/device",
                        "verification_uri_complete": "/console/device?user_code=ABCD-1234&client_id=opencode-cli",
                        "expires_in": 600,
                        "interval": 1
                    })
                    .to_string(),
                ),
                "/console/auth/device/token" => {
                    let mut count = token_calls_srv.lock().unwrap();
                    *count += 1;
                    if body.contains("refresh_token") {
                        (
                            200,
                            json!({
                                "access_token": "acc-refreshed",
                                "refresh_token": "ref-refreshed",
                                "expires_in": 3600,
                                "org_id": "wrk_1"
                            })
                            .to_string(),
                        )
                    } else if *count == 1 {
                        (400, json!({"error": "authorization_pending"}).to_string())
                    } else {
                        (
                            200,
                            json!({
                                "access_token": "acc-1",
                                "refresh_token": "ref-1",
                                "expires_in": 60,
                                "org_id": "wrk_1"
                            })
                            .to_string(),
                        )
                    }
                }
                "/console/api/user" => (
                    200,
                    json!({"id": "usr_1", "email": "alice@example.com"}).to_string(),
                ),
                "/console/api/orgs" => (
                    200,
                    json!([{"id": "wrk_1", "name": "Personal"}]).to_string(),
                ),
                "/zen/go/v1/usage" => (
                    200,
                    json!({
                        "usage": {
                            "rolling": {"status": "ok", "percent": 12, "resetsAt": "2030-01-01T05:00:00Z"},
                            "weekly": {"status": "ok", "percent": 34, "resetsAt": "2030-01-07T00:00:00Z"},
                            "monthly": {"status": "ok", "percent": 56, "resetsAt": "2030-02-01T00:00:00Z"}
                        }
                    })
                    .to_string(),
                ),
                _ => (404, "{}".to_string()),
            }
        });

        let server = format!("{base_url}/console");
        let start = start_login_at(&server, None).await.unwrap();
        assert_eq!(start.user_code, "ABCD-1234");
        assert_eq!(
            start.verification_uri,
            format!("{base_url}/console/device?user_code=ABCD-1234&client_id=opencode-cli")
        );

        let poll1 = poll_login(&start.flow_id).await.unwrap();
        assert!(!poll1.authenticated);
        assert!(poll1.ended.is_none());

        {
            let mut pending = PENDING_LOGINS.lock().await;
            pending.get_mut(&start.flow_id).unwrap().next_poll = Instant::now();
        }
        let poll2 = poll_login(&start.flow_id).await.unwrap();
        assert!(poll2.authenticated);
        let acc_id = poll2.account_id.unwrap();

        let st = status().unwrap();
        assert_eq!(st.current_account_id.as_deref(), Some(acc_id.as_str()));
        assert!(!st.active_is_api_key);
        assert_eq!(st.accounts.len(), 1);
        assert_eq!(st.accounts[0].email.as_deref(), Some("alice@example.com"));
        assert_eq!(st.accounts[0].org_name.as_deref(), Some("Personal"));

        // Quota auto-refreshes expiring token and sends x-opencode-org-id + User-Agent
        let before_refresh = read_mirror_store().accounts.remove(0);
        let quota = quota(&acc_id).await.unwrap();
        assert!(quota.success);
        assert_eq!(quota.tiers.len(), 3);
        let usage_req = reqs
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.starts_with("GET /zen/go/v1/usage"))
            .unwrap()
            .to_ascii_lowercase();
        assert!(usage_req.contains("authorization: bearer acc-refreshed"));
        assert!(usage_req.contains("x-opencode-org-id: wrk_1"));
        assert!(usage_req.contains("user-agent: cc-switch/"));

        // A concurrent request's late 401 must leave the refreshed credential intact.
        let current = commit_refresh(&before_refresh, None).unwrap().unwrap();
        assert_eq!(current.access, "acc-refreshed");

        // Remove OAuth account restores existing API key row as active
        let after_rm = remove_account(&acc_id).await.unwrap();
        assert!(after_rm.accounts.is_empty());
        assert!(after_rm.active_is_api_key);
        assert!(remove_account("k1").await.unwrap().active_is_api_key);
    }

    #[tokio::test]
    #[serial]
    async fn quota_handles_entitlement_403_and_invalid_grant() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let env = TestEnv::new();
        let _ = env.create_v2_db();

        let (base_url, _reqs, _handle) =
            spawn_mock_server(move |_method, path, _body| match path {
                "/zen/go/v1/usage" => (
                    403,
                    json!({
                        "type": "error",
                        "error": {
                            "type": "EntitlementError",
                            "message": "OpenCode Go subscription required."
                        }
                    })
                    .to_string(),
                ),
                "/console/auth/device/token" => {
                    (400, json!({"error": "invalid_grant"}).to_string())
                }
                _ => (404, "{}".to_string()),
            });

        let server = format!("{base_url}/console");
        let saved = {
            let _guard = lock_file_operation(opencode_config_lock());
            save_login_locked(
                StoredOAuthAccount {
                    id: "cred_go_none".to_string(),
                    label: "Zen Only".to_string(),
                    access: "acc-ok".to_string(),
                    refresh: "ref-ok".to_string(),
                    expires: now_millis() + 3_600_000,
                    server: server.clone(),
                    account_id: Some("usr_z".to_string()),
                    email: Some("zen@example.com".to_string()),
                    org_id: Some("wrk_z".to_string()),
                    org_name: Some("Zen".to_string()),
                    rejected: false,
                    time_created: now_millis(),
                },
                None,
            )
            .unwrap()
        };

        let q = quota(&saved.id).await.unwrap();
        assert!(q.success);
        assert!(q.tiers.is_empty());

        let expiring = {
            let _guard = lock_file_operation(opencode_config_lock());
            save_login_locked(
                StoredOAuthAccount {
                    id: "cred_revoked".to_string(),
                    label: "Revoked".to_string(),
                    access: "acc-old".to_string(),
                    refresh: "ref-old".to_string(),
                    expires: now_millis() + 10_000,
                    server,
                    account_id: Some("usr_r".to_string()),
                    email: Some("revoked@example.com".to_string()),
                    org_id: Some("wrk_r".to_string()),
                    org_name: Some("Revoked".to_string()),
                    rejected: false,
                    time_created: now_millis(),
                },
                None,
            )
            .unwrap()
        };

        let q2 = quota(&expiring.id).await.unwrap();
        assert!(!q2.success);
        assert!(matches!(q2.credential_status, CredentialStatus::Expired));
        let st = status().unwrap();
        let acc = st.accounts.iter().find(|a| a.id == expiring.id).unwrap();
        assert!(!acc.authenticated);
    }

    #[tokio::test]
    #[serial]
    async fn v1_and_1_19_with_unused_credential_table_require_v2_and_never_touch_auth_json() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _env = TestEnv::new();
        let db_path = get_opencode_db_path();
        let auth_path = crate::opencode_config::get_opencode_auth_path();
        let original_auth = json!({
            "opencode": {"type": "api", "key": "zen-1x-key"},
            "anthropic": {"type": "api", "key": "anth-keep"}
        })
        .to_string();
        std::fs::write(&auth_path, &original_auth).unwrap();

        // Pure 1.x (no opencode.db): OAuth requires 2.x and never writes auth.json or creates opencode.db.
        let st1 = status().unwrap();
        assert!(st1.v2_required);
        assert!(st1.accounts.is_empty());
        assert!(st1.current_account_id.is_none());
        assert!(!db_path.exists());
        let start_err = start_login_at(DEFAULT_CONSOLE_SERVER, None)
            .await
            .unwrap_err();
        assert!(start_err.contains("2.x"), "unexpected error: {start_err}");
        assert!(use_account("any").is_err());
        assert_eq!(std::fs::read_to_string(&auth_path).unwrap(), original_auth);

        // OpenCode 1.19.6: opencode.db has unused `credential` table WITHOUT `session_v2`.
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE credential (
                id TEXT PRIMARY KEY,
                integration_id TEXT,
                label TEXT NOT NULL,
                value TEXT NOT NULL,
                connector_id TEXT,
                method_id TEXT,
                active INTEGER,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );",
        )
        .unwrap();
        drop(conn);

        let st2 = status().unwrap();
        assert!(st2.v2_required);
        assert!(st2.accounts.is_empty());
        let start_err2 = start_login_at(DEFAULT_CONSOLE_SERVER, None)
            .await
            .unwrap_err();
        assert!(start_err2.contains("2.x"), "unexpected error: {start_err2}");
        assert_eq!(std::fs::read_to_string(&auth_path).unwrap(), original_auth);
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let row_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM credential", [], |r| r.get(0))
            .unwrap();
        assert_eq!(row_count, 0);
    }

    #[test]
    #[serial]
    fn sqlite_synced_prevents_resurrection_after_external_removal() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let env = TestEnv::new();
        let db_path = env.create_v2_db();

        // Pre-v2 mirror account (sqlite_synced = false) migrates into SQLite once
        let pre_v2 = MirrorStore {
            accounts: vec![StoredOAuthAccount {
                id: "cred_migrate".to_string(),
                label: "Migrated".to_string(),
                access: "acc-mig".to_string(),
                refresh: "ref-mig".to_string(),
                expires: now_millis() + 3_600_000,
                server: DEFAULT_CONSOLE_SERVER.to_string(),
                account_id: Some("usr_mig".to_string()),
                email: Some("mig@example.com".to_string()),
                org_id: Some("wrk_mig".to_string()),
                org_name: Some("Migrated".to_string()),
                rejected: false,
                time_created: now_millis(),
            }],
            current_account_id: Some("cred_migrate".to_string()),
            sqlite_synced: false,
        };
        write_mirror_store(&pre_v2).unwrap();

        let st1 = status().unwrap();
        assert_eq!(st1.accounts.len(), 1);
        assert_eq!(st1.accounts[0].id, "cred_migrate");
        assert!(read_mirror_store().sqlite_synced);

        // Simulate external OpenCode logout deleting the SQLite row while mirror is still stale
        write_mirror_store(&MirrorStore {
            sqlite_synced: true,
            ..pre_v2
        })
        .unwrap();
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute("DELETE FROM credential WHERE id = 'cred_migrate'", [])
            .unwrap();
        drop(conn);

        let st2 = status().unwrap();
        assert!(st2.accounts.is_empty());
        assert!(st2.current_account_id.is_none());
    }

    #[test]
    #[serial]
    fn reauth_with_different_workspace_preserves_original_account() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let env = TestEnv::new();
        let _ = env.create_v2_db();

        let personal = StoredOAuthAccount {
            id: "cred_personal".to_string(),
            label: "Personal".to_string(),
            access: "acc-p".to_string(),
            refresh: "ref-p".to_string(),
            expires: 0,
            server: DEFAULT_CONSOLE_SERVER.to_string(),
            account_id: Some("usr_1".to_string()),
            email: Some("alice@example.com".to_string()),
            org_id: Some("wrk_p".to_string()),
            org_name: Some("Personal".to_string()),
            rejected: true,
            time_created: 10,
        };
        let team = StoredOAuthAccount {
            id: "cred_team_new".to_string(),
            label: "Team".to_string(),
            access: "acc-t".to_string(),
            refresh: "ref-t".to_string(),
            expires: now_millis() + 3_600_000,
            server: DEFAULT_CONSOLE_SERVER.to_string(),
            account_id: Some("usr_1".to_string()),
            email: Some("alice@example.com".to_string()),
            org_id: Some("wrk_t".to_string()),
            org_name: Some("Team".to_string()),
            rejected: false,
            time_created: 20,
        };
        {
            let _guard = lock_file_operation(opencode_config_lock());
            save_login_locked(personal, None).unwrap();
            // User clicked reauth on cred_personal, but signed into Team workspace in browser
            save_login_locked(team, Some("cred_personal")).unwrap();
        }
        let st = status().unwrap();
        assert_eq!(st.accounts.len(), 2);
        let p = st
            .accounts
            .iter()
            .find(|a| a.id == "cred_personal")
            .unwrap();
        assert_eq!(p.org_id.as_deref(), Some("wrk_p"));
        assert!(!p.authenticated);
        let t = st
            .accounts
            .iter()
            .find(|a| a.org_id.as_deref() == Some("wrk_t"))
            .unwrap();
        assert!(t.authenticated);
        assert_eq!(st.current_account_id.as_deref(), Some(t.id.as_str()));
    }

    #[tokio::test]
    #[serial]
    async fn cancelled_poll_does_not_save_account() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let env = TestEnv::new();
        let _ = env.create_v2_db();

        let (base_url, _reqs, _handle) =
            spawn_mock_server(move |_method, path, _body| match path {
                "/console/auth/device/code" => (
                    200,
                    json!({
                        "device_code": "dev-cancel",
                        "user_code": "CNCL-0001",
                        "verification_uri": "/console/device",
                        "expires_in": 600,
                        "interval": 1
                    })
                    .to_string(),
                ),
                "/console/auth/device/token" => (
                    200,
                    json!({
                        "access_token": "acc-c",
                        "refresh_token": "ref-c",
                        "expires_in": 3600,
                        "org_id": "wrk_c"
                    })
                    .to_string(),
                ),
                "/console/api/user" => {
                    std::thread::sleep(Duration::from_millis(200));
                    (
                        200,
                        json!({"id": "usr_c", "email": "cancel@example.com"}).to_string(),
                    )
                }
                "/console/api/orgs" => (
                    200,
                    json!([{"id": "wrk_c", "name": "Cancel Org"}]).to_string(),
                ),
                _ => (404, "{}".to_string()),
            });

        let server = format!("{base_url}/console");
        let start = start_login_at(&server, None).await.unwrap();
        {
            let mut pending = PENDING_LOGINS.lock().await;
            pending.get_mut(&start.flow_id).unwrap().next_poll = Instant::now();
        }
        let flow_id = start.flow_id.clone();
        let poll_task = tokio::spawn(async move { poll_login(&flow_id).await });
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(cancel_login(&start.flow_id).await);
        let poll = poll_task.await.unwrap().unwrap();
        assert!(!poll.authenticated);
        assert_eq!(poll.ended, Some("cancelled"));
        assert!(status().unwrap().accounts.is_empty());
    }

    #[tokio::test]
    #[serial]
    async fn duplicate_workspace_invalid_grant_only_invalidates_target_id() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let env = TestEnv::new();
        let _ = env.create_v2_db();

        let (base_url, _reqs, _handle) = spawn_mock_server(move |_method, path, _body| {
            if path == "/console/auth/device/token" {
                (400, json!({"error": "invalid_grant"}).to_string())
            } else {
                (404, "{}".to_string())
            }
        });
        let server = format!("{base_url}/console");
        let conn = rusqlite::Connection::open(get_opencode_db_path()).unwrap();
        let valid_val = json!({
            "type": "oauth",
            "methodID": "device",
            "access": "acc-valid",
            "refresh": "ref-valid",
            "expires": now_millis() + 3_600_000,
            "metadata": {
                "server": server,
                "accountID": "usr_dup",
                "email": "dup@example.com",
                "orgID": "wrk_dup",
                "orgName": "Shared Workspace"
            }
        });
        let stale_val = json!({
            "type": "oauth",
            "methodID": "device",
            "access": "acc-stale",
            "refresh": "ref-stale",
            "expires": now_millis() + 10_000,
            "metadata": {
                "server": server,
                "accountID": "usr_dup",
                "email": "dup@example.com",
                "orgID": "wrk_dup",
                "orgName": "Shared Workspace"
            }
        });
        conn.execute(
            "INSERT INTO credential VALUES ('cred_a_valid', 'opencode', 'Shared Workspace', ?1, NULL, 'device', 1, 200, 200)",
            [valid_val.to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO credential VALUES ('cred_b_stale', 'opencode', 'Shared Workspace', ?1, NULL, 'device', 0, 100, 100)",
            [stale_val.to_string()],
        )
        .unwrap();
        drop(conn);

        let q = quota("cred_b_stale").await.unwrap();
        assert!(matches!(q.credential_status, CredentialStatus::Expired));

        let st = status().unwrap();
        let acc_a = st.accounts.iter().find(|a| a.id == "cred_a_valid").unwrap();
        let acc_b = st.accounts.iter().find(|a| a.id == "cred_b_stale").unwrap();
        assert!(acc_a.authenticated);
        assert!(!acc_b.authenticated);
        assert_eq!(st.current_account_id.as_deref(), Some("cred_a_valid"));
    }

    #[test]
    #[serial]
    fn v1_to_v2_migration_activates_saved_current_account_not_index_zero() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let env = TestEnv::new();
        let _ = env.create_v2_db();

        let make = |id: &str, org: &str, ts: i64| StoredOAuthAccount {
            id: id.to_string(),
            label: org.to_string(),
            access: format!("acc-{id}"),
            refresh: format!("ref-{id}"),
            expires: now_millis() + 3_600_000,
            server: DEFAULT_CONSOLE_SERVER.to_string(),
            account_id: Some("usr_1".to_string()),
            email: Some("mig2@example.com".to_string()),
            org_id: Some(format!("wrk-{id}")),
            org_name: Some(org.to_string()),
            rejected: false,
            time_created: ts,
        };
        write_mirror_store(&MirrorStore {
            accounts: vec![
                make("cred_b", "Workspace B", 20),
                make("cred_a", "Workspace A", 10),
            ],
            current_account_id: Some("cred_a".to_string()),
            sqlite_synced: false,
        })
        .unwrap();

        let st = status().unwrap();
        assert_eq!(st.accounts.len(), 2);
        assert_eq!(st.current_account_id.as_deref(), Some("cred_a"));
    }
}
