//! OpenCode Console / Go official Device OAuth login, multi-account management,
//! token refresh, and Go quota querying.
//!
//! Aligns with upstream `anomalyco/opencode`:
//! - Device flow: `POST {server}/auth/device/code` & `POST {server}/auth/device/token`
//! - Profile / workspaces: `GET {server}/api/user` & `GET {server}/api/orgs`
//! - Go usage: `GET {origin}/zen/go/v1/usage` (with `x-opencode-org-id`)
//! - Credential store: OpenCode v2 SQLite `opencode.db` `credential` table
//!   (`integration_id = "opencode"`, `type = "oauth"`) when migrated, or
//!   legacy `~/.local/share/opencode/auth.json` + CC Switch mirror store
//!   `~/.cc-switch/opencode_oauth_accounts.json` before OpenCode v2 first run.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::config::{get_app_config_dir, write_json_file_private};
use crate::error::AppError;
use crate::opencode_config::{
    get_opencode_auth_path, get_opencode_db_path, open_opencode_db_readwrite, opencode_config_lock,
    read_opencode_auth_json, sqlite_column_exists, sqlite_table_exists, OPENCODE_INTEGRATION_ID,
};
use crate::proxy::http_client::upstream_for_url;
use crate::services::coding_plan::{classify_opencode_go_forbidden, parse_opencode_go_tiers};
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
        normalize_console_server(if self.server.trim().is_empty() {
            DEFAULT_CONSOLE_SERVER
        } else {
            self.server.trim()
        })
    }

    fn is_authenticated(&self) -> bool {
        !self.rejected && (!self.access.is_empty() || !self.refresh.is_empty())
    }

    fn to_credential_value(&self) -> Value {
        let mut metadata = serde_json::Map::new();
        metadata.insert("server".to_string(), json!(self.normalized_server()));
        if let Some(ref v) = self.account_id {
            metadata.insert("accountID".to_string(), json!(v));
        }
        if let Some(ref v) = self.email {
            metadata.insert("email".to_string(), json!(v));
        }
        if let Some(ref v) = self.org_id {
            metadata.insert("orgID".to_string(), json!(v));
        }
        if let Some(ref v) = self.org_name {
            metadata.insert("orgName".to_string(), json!(v));
        }
        if self.rejected {
            metadata.insert("rejected".to_string(), json!(true));
        }
        json!({
            "type": "oauth",
            "methodID": METHOD_ID,
            "access": self.access,
            "refresh": self.refresh,
            "expires": self.expires.max(0),
            "metadata": Value::Object(metadata),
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
        let meta = value.get("metadata").and_then(Value::as_object);
        let opt_str = |key: &str| {
            meta.and_then(|m| m.get(key))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let access = value
            .get("access")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let refresh = value
            .get("refresh")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let expires = value
            .get("expires")
            .and_then(Value::as_i64)
            .or_else(|| {
                value
                    .get("expires")
                    .and_then(Value::as_f64)
                    .map(|f| f as i64)
            })
            .unwrap_or(0);
        let rejected = meta
            .and_then(|m| m.get("rejected"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let server = opt_str("server")
            .map(|s| normalize_console_server(&s))
            .unwrap_or_else(|| DEFAULT_CONSOLE_SERVER.to_string());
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
        if let (Some(a), Some(b)) = (&self.account_id, &other.account_id) {
            if a == b && self.org_id == other.org_id {
                return true;
            }
        }
        if let (Some(a), Some(b)) = (&self.email, &other.email) {
            if a.eq_ignore_ascii_case(b) && self.org_id == other.org_id {
                return true;
            }
        }
        false
    }

    fn can_rebind_to(&self, incoming: &Self) -> bool {
        self.matches_identity(incoming)
            || (self.account_id.is_none() && self.email.is_none() && self.org_id.is_none())
    }

    fn enrich_from(&mut self, other: &Self) -> bool {
        let mut changed = false;
        if self.account_id.is_none() && other.account_id.is_some() {
            self.account_id = other.account_id.clone();
            changed = true;
        }
        if self.email.is_none() && other.email.is_some() {
            self.email = other.email.clone();
            changed = true;
        }
        if self.org_id.is_none() && other.org_id.is_some() {
            self.org_id = other.org_id.clone();
            changed = true;
        }
        if self.org_name.is_none() && other.org_name.is_some() {
            self.org_name = other.org_name.clone();
            changed = true;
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
    /// Backup of an existing non-OAuth `auth.json["opencode"]` entry (e.g. Zen API key)
    /// replaced by CC Switch during v1 OAuth login, restored when the last OAuth account is removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    v1_replaced_entry: Option<Value>,
}

#[derive(Clone, Copy)]
enum SaveMatchMode<'a> {
    Login { reauth_target_id: Option<&'a str> },
    ExactExistingId,
}

#[derive(Debug, Clone)]
struct TokenExchange {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
    org_id: Option<String>,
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
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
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
    let path = mirror_store_path();
    let value = serde_json::to_value(store).map_err(|e| AppError::JsonSerialize { source: e })?;
    write_json_file_private(&path, &value)
}

fn is_api_key_row(value: &Value) -> bool {
    value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| matches!(t, "key" | "api"))
}

fn insert_or_update_sqlite_row(
    tx: &rusqlite::Transaction<'_>,
    account: &StoredOAuthAccount,
    has_method_id: bool,
    has_time_updated: bool,
    activate: bool,
    now_ms: i64,
    exists: bool,
) -> Result<(), AppError> {
    if activate {
        tx.execute(
            "UPDATE credential SET active = 0 WHERE integration_id = ?1",
            [OPENCODE_INTEGRATION_ID],
        )
        .map_err(|e| AppError::Database(format!("更新 OpenCode 凭据激活状态失败: {e}")))?;
    }
    let encoded = serde_json::to_string(&account.to_credential_value())
        .map_err(|e| AppError::JsonSerialize { source: e })?;
    let active_flag = i64::from(activate);

    if exists {
        match (has_method_id, has_time_updated) {
            (true, true) => {
                tx.execute(
                    "UPDATE credential SET label = ?1, value = ?2, method_id = ?3, active = CASE WHEN ?4 = 1 THEN 1 ELSE active END, time_updated = ?5 WHERE id = ?6",
                    rusqlite::params![account.label, encoded, METHOD_ID, active_flag, now_ms, account.id],
                )
            }
            (true, false) => {
                tx.execute(
                    "UPDATE credential SET label = ?1, value = ?2, method_id = ?3, active = CASE WHEN ?4 = 1 THEN 1 ELSE active END WHERE id = ?5",
                    rusqlite::params![account.label, encoded, METHOD_ID, active_flag, account.id],
                )
            }
            (false, true) => {
                tx.execute(
                    "UPDATE credential SET label = ?1, value = ?2, active = CASE WHEN ?3 = 1 THEN 1 ELSE active END, time_updated = ?4 WHERE id = ?5",
                    rusqlite::params![account.label, encoded, active_flag, now_ms, account.id],
                )
            }
            (false, false) => {
                tx.execute(
                    "UPDATE credential SET label = ?1, value = ?2, active = CASE WHEN ?3 = 1 THEN 1 ELSE active END WHERE id = ?4",
                    rusqlite::params![account.label, encoded, active_flag, account.id],
                )
            }
        }
        .map_err(|e| AppError::Database(format!("更新 OpenCode OAuth 凭据失败: {e}")))?;
    } else {
        let created = if account.time_created > 0 {
            account.time_created
        } else {
            now_ms
        };
        match (has_method_id, has_time_updated) {
            (true, true) => {
                tx.execute(
                    "INSERT INTO credential (id, integration_id, label, value, method_id, active, time_created, time_updated) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![account.id, OPENCODE_INTEGRATION_ID, account.label, encoded, METHOD_ID, active_flag, created, now_ms],
                )
            }
            (true, false) => {
                tx.execute(
                    "INSERT INTO credential (id, integration_id, label, value, method_id, active, time_created) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    rusqlite::params![account.id, OPENCODE_INTEGRATION_ID, account.label, encoded, METHOD_ID, active_flag, created],
                )
            }
            (false, true) => {
                tx.execute(
                    "INSERT INTO credential (id, integration_id, label, value, active, time_created, time_updated) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    rusqlite::params![account.id, OPENCODE_INTEGRATION_ID, account.label, encoded, active_flag, created, now_ms],
                )
            }
            (false, false) => {
                tx.execute(
                    "INSERT INTO credential (id, integration_id, label, value, active, time_created) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![account.id, OPENCODE_INTEGRATION_ID, account.label, encoded, active_flag, created],
                )
            }
        }
        .map_err(|e| AppError::Database(format!("写入 OpenCode OAuth 凭据失败: {e}")))?;
    }
    Ok(())
}

type SqliteCredentialRow = (String, String, Value, bool, i64);
type ActiveCredentialRow = (String, Value);

fn read_sqlite_integration_rows(
    conn: &rusqlite::Connection,
) -> Result<(Vec<SqliteCredentialRow>, Option<ActiveCredentialRow>), AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, label, value, COALESCE(active, 0), COALESCE(time_created, 0) \
             FROM credential \
             WHERE integration_id = ?1 \
             ORDER BY COALESCE(active, 0) DESC, COALESCE(time_created, 0) DESC, id DESC",
        )
        .map_err(|e| AppError::Database(format!("查询 OpenCode OAuth 凭据失败: {e}")))?;
    let mut rows = stmt
        .query([OPENCODE_INTEGRATION_ID])
        .map_err(|e| AppError::Database(format!("读取 OpenCode OAuth 凭据失败: {e}")))?;
    let mut all = Vec::new();
    let mut active_row = None;
    while let Some(row) = rows
        .next()
        .map_err(|e| AppError::Database(format!("遍历 OpenCode OAuth 凭据失败: {e}")))?
    {
        let id: String = row
            .get(0)
            .map_err(|e| AppError::Database(format!("读取凭据 ID 失败: {e}")))?;
        let label: String = row
            .get(1)
            .map_err(|e| AppError::Database(format!("读取凭据标签失败: {e}")))?;
        let raw_value: String = row
            .get(2)
            .map_err(|e| AppError::Database(format!("读取凭据值失败: {e}")))?;
        let active_int: i64 = row
            .get(3)
            .map_err(|e| AppError::Database(format!("读取凭据激活状态失败: {e}")))?;
        let time_created: i64 = row
            .get(4)
            .map_err(|e| AppError::Database(format!("读取凭据创建时间失败: {e}")))?;
        let Ok(value) = serde_json::from_str::<Value>(&raw_value) else {
            continue;
        };
        if active_row.is_none() {
            active_row = Some((id.clone(), value.clone()));
        }
        all.push((id, label, value, active_int != 0, time_created));
    }
    Ok((all, active_row))
}

fn write_auth_json_active_oauth(
    account: Option<&StoredOAuthAccount>,
    mirror: &mut MirrorStore,
) -> Result<(), AppError> {
    let auth_path = get_opencode_auth_path();
    let mut map = read_opencode_auth_json(&auth_path)?.unwrap_or_default();
    if let Some(acc) = account {
        if let Some(existing) = map.get(OPENCODE_INTEGRATION_ID) {
            if existing.get("type").and_then(Value::as_str) != Some("oauth") {
                mirror.v1_replaced_entry = Some(existing.clone());
            }
        }
        let mut entry = json!({
            "type": "oauth",
            "refresh": acc.refresh,
            "access": acc.access,
            "expires": acc.expires.max(0),
        });
        if let Some(ref account_id) = acc.account_id {
            entry["accountId"] = json!(account_id);
        }
        map.insert(OPENCODE_INTEGRATION_ID.to_string(), entry);
        write_json_file_private(&auth_path, &Value::Object(map))?;
    } else if map
        .get(OPENCODE_INTEGRATION_ID)
        .and_then(|v| v.get("type"))
        .and_then(Value::as_str)
        == Some("oauth")
    {
        if let Some(restored) = mirror.v1_replaced_entry.take() {
            map.insert(OPENCODE_INTEGRATION_ID.to_string(), restored);
        } else {
            map.remove(OPENCODE_INTEGRATION_ID);
        }
        write_json_file_private(&auth_path, &Value::Object(map))?;
    } else if map.get(OPENCODE_INTEGRATION_ID).is_some() {
        // User externally replaced the slot with a non-OAuth credential; drop any stale backup.
        mirror.v1_replaced_entry = None;
    }
    Ok(())
}

fn status_from_store_locked() -> Result<(OpencodeOAuthStatus, Vec<StoredOAuthAccount>), AppError> {
    let mut mirror = read_mirror_store();
    let mirror_before = mirror.clone();
    let db_path = get_opencode_db_path();

    if let Some(conn) = open_opencode_db_readwrite(&db_path)? {
        if sqlite_table_exists(&conn, "credential")? {
            let has_method_id = sqlite_column_exists(&conn, "credential", "method_id")?;
            let has_time_updated = sqlite_column_exists(&conn, "credential", "time_updated")?;
            let (rows, active_row) = read_sqlite_integration_rows(&conn)?;
            let mut db_accounts: Vec<StoredOAuthAccount> = rows
                .into_iter()
                .filter_map(|(id, label, value, _active, created)| {
                    StoredOAuthAccount::from_credential_row(id, label, &value, created)
                })
                .collect();
            let now_ms = now_millis();

            // Enrich migrated/minimal SQLite rows with metadata cached in the mirror store.
            // Only import missing mirror accounts during the one-time pre-v2 -> v2 migration
            // so deleted or externally logged-out accounts are never resurrected.
            let mut missing_to_insert = Vec::new();
            let mut enriched_to_update = Vec::new();
            for cached in &mirror.accounts {
                if let Some(existing) = db_accounts
                    .iter_mut()
                    .find(|a| a.id == cached.id || a.matches_identity(cached))
                {
                    if existing.enrich_from(cached) {
                        enriched_to_update.push(existing.clone());
                    }
                } else if !mirror.sqlite_synced && cached.is_authenticated() {
                    missing_to_insert.push(cached.clone());
                }
            }

            if !missing_to_insert.is_empty() || !enriched_to_update.is_empty() {
                let has_any_row = active_row.is_some();
                let target_active_id = if !has_any_row {
                    mirror
                        .current_account_id
                        .as_deref()
                        .filter(|cid| missing_to_insert.iter().any(|acc| acc.id == *cid))
                        .map(str::to_owned)
                } else {
                    None
                };
                let tx = conn.unchecked_transaction().map_err(|e| {
                    AppError::Database(format!("开启 OpenCode 数据库事务失败: {e}"))
                })?;
                for acc in &enriched_to_update {
                    insert_or_update_sqlite_row(
                        &tx,
                        acc,
                        has_method_id,
                        has_time_updated,
                        false,
                        now_ms,
                        true,
                    )?;
                }
                for acc in &missing_to_insert {
                    let activate = target_active_id.as_deref() == Some(acc.id.as_str());
                    insert_or_update_sqlite_row(
                        &tx,
                        acc,
                        has_method_id,
                        has_time_updated,
                        activate,
                        now_ms,
                        false,
                    )?;
                }
                tx.commit()
                    .map_err(|e| AppError::Database(format!("提交 OpenCode 凭据同步失败: {e}")))?;
                db_accounts.extend(missing_to_insert);
            }

            let (_, active_row_after) = read_sqlite_integration_rows(&conn)?;
            let (current_account_id, active_is_api_key) = match active_row_after {
                Some((id, value)) if value.get("type").and_then(Value::as_str) == Some("oauth") => {
                    (Some(id), false)
                }
                Some((_, value)) if is_api_key_row(&value) => (None, true),
                _ => (None, false),
            };

            mirror.accounts = db_accounts.clone();
            mirror.current_account_id = current_account_id.clone();
            mirror.sqlite_synced = true;
            if mirror != mirror_before {
                let _ = write_mirror_store(&mirror);
            }

            let public_accounts = db_accounts
                .iter()
                .map(StoredOAuthAccount::to_public)
                .collect();
            return Ok((
                OpencodeOAuthStatus {
                    accounts: public_accounts,
                    current_account_id,
                    active_is_api_key,
                },
                db_accounts,
            ));
        }
    }

    // Legacy / pre-v2 fallback: read auth.json as the authoritative live slot (never create an unmigrated opencode.db)
    let auth_path = get_opencode_auth_path();
    let mut active_is_api_key = false;
    let mut auth_oauth_active_id: Option<String> = None;
    if let Ok(Some(map)) = read_opencode_auth_json(&auth_path) {
        if let Some(entry) = map.get(OPENCODE_INTEGRATION_ID) {
            if is_api_key_row(entry) {
                active_is_api_key = true;
                if mirror.v1_replaced_entry.as_ref() != Some(entry) {
                    mirror.v1_replaced_entry = None;
                }
            } else if entry.get("type").and_then(Value::as_str) == Some("oauth") {
                if let Some(mut imported) = StoredOAuthAccount::from_credential_row(
                    new_credential_id(),
                    "OpenCode".to_string(),
                    entry,
                    now_millis(),
                ) {
                    if let Some(acc_id) = entry.get("accountId").and_then(Value::as_str) {
                        imported.account_id = Some(acc_id.to_string());
                    }
                    let matched_id = mirror
                        .accounts
                        .iter_mut()
                        .find(|a| {
                            (!imported.access.is_empty() && a.access == imported.access)
                                || (!imported.refresh.is_empty() && a.refresh == imported.refresh)
                                || a.matches_identity(&imported)
                        })
                        .map(|existing| {
                            existing.access = imported.access.clone();
                            existing.refresh = imported.refresh.clone();
                            existing.expires = imported.expires;
                            if !imported.access.is_empty() && !imported.refresh.is_empty() {
                                existing.rejected = false;
                            }
                            existing.enrich_from(&imported);
                            existing.id.clone()
                        });
                    let active_id = matched_id.unwrap_or_else(|| {
                        let id = imported.id.clone();
                        mirror.accounts.insert(0, imported);
                        id
                    });
                    auth_oauth_active_id = Some(active_id);
                }
            }
        }
    }

    mirror.current_account_id = auth_oauth_active_id;
    if mirror != mirror_before {
        let _ = write_mirror_store(&mirror);
    }

    let current_account_id = mirror.current_account_id.clone();
    let public_accounts = mirror
        .accounts
        .iter()
        .map(StoredOAuthAccount::to_public)
        .collect();
    Ok((
        OpencodeOAuthStatus {
            accounts: public_accounts,
            current_account_id,
            active_is_api_key,
        },
        mirror.accounts,
    ))
}

fn save_oauth_account_locked(
    mut account: StoredOAuthAccount,
    mode: SaveMatchMode<'_>,
    activate: bool,
) -> Result<StoredOAuthAccount, AppError> {
    let now_ms = now_millis();
    let db_path = get_opencode_db_path();
    let mut mirror = read_mirror_store();

    if let Some(conn) = open_opencode_db_readwrite(&db_path)? {
        if sqlite_table_exists(&conn, "credential")? {
            let has_method_id = sqlite_column_exists(&conn, "credential", "method_id")?;
            let has_time_updated = sqlite_column_exists(&conn, "credential", "time_updated")?;
            let (rows, _) = read_sqlite_integration_rows(&conn)?;
            let existing_oauth: Vec<StoredOAuthAccount> = rows
                .into_iter()
                .filter_map(|(id, label, value, _active, created)| {
                    StoredOAuthAccount::from_credential_row(id, label, &value, created)
                })
                .collect();

            let matched = match mode {
                SaveMatchMode::ExactExistingId => {
                    let found = existing_oauth
                        .iter()
                        .find(|a| a.id == account.id)
                        .ok_or_else(|| {
                            AppError::InvalidInput(format!(
                                "OpenCode OAuth account not found: {}",
                                account.id
                            ))
                        })?;
                    Some(found)
                }
                SaveMatchMode::Login { reauth_target_id } => existing_oauth
                    .iter()
                    .find(|a| a.matches_identity(&account))
                    .or_else(|| {
                        reauth_target_id.and_then(|target| {
                            existing_oauth
                                .iter()
                                .find(|a| a.id == target && a.can_rebind_to(&account))
                        })
                    }),
            };
            let exists = matched.is_some();
            if let Some(prev) = matched {
                account.id = prev.id.clone();
                if prev.time_created > 0 {
                    account.time_created = prev.time_created;
                }
            }
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| AppError::Database(format!("开启 OpenCode 数据库事务失败: {e}")))?;
            insert_or_update_sqlite_row(
                &tx,
                &account,
                has_method_id,
                has_time_updated,
                activate,
                now_ms,
                exists,
            )?;
            tx.commit()
                .map_err(|e| AppError::Database(format!("提交 OpenCode OAuth 凭据失败: {e}")))?;

            if let Some(pos) = mirror.accounts.iter().position(|a| a.id == account.id) {
                mirror.accounts[pos] = account.clone();
            } else {
                mirror.accounts.insert(0, account.clone());
            }
            if activate {
                mirror.current_account_id = Some(account.id.clone());
            }
            mirror.sqlite_synced = true;
            write_mirror_store(&mirror)?;
            return Ok(account);
        }
    }

    // Pre-v2 fallback: save in mirror JSON and sync active slot with auth.json only when live slot still belongs to us
    let matched_pos = match mode {
        SaveMatchMode::ExactExistingId => Some(
            mirror
                .accounts
                .iter()
                .position(|a| a.id == account.id)
                .ok_or_else(|| {
                    AppError::InvalidInput(format!(
                        "OpenCode OAuth account not found: {}",
                        account.id
                    ))
                })?,
        ),
        SaveMatchMode::Login { reauth_target_id } => mirror
            .accounts
            .iter()
            .position(|a| a.matches_identity(&account))
            .or_else(|| {
                reauth_target_id.and_then(|target| {
                    mirror
                        .accounts
                        .iter()
                        .position(|a| a.id == target && a.can_rebind_to(&account))
                })
            }),
    };
    if let Some(pos) = matched_pos {
        let prev = &mirror.accounts[pos];
        account.id = prev.id.clone();
        if prev.time_created > 0 {
            account.time_created = prev.time_created;
        }
        mirror.accounts[pos] = account.clone();
    } else {
        mirror.accounts.insert(0, account.clone());
    }
    let was_current = mirror.current_account_id.as_deref() == Some(account.id.as_str());
    let auth_slot_is_oauth = read_opencode_auth_json(&get_opencode_auth_path())?
        .and_then(|m| {
            m.get(OPENCODE_INTEGRATION_ID)
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str)
                .map(|t| t == "oauth")
        })
        .unwrap_or(false);
    if activate {
        if account.is_authenticated() {
            mirror.current_account_id = Some(account.id.clone());
            write_auth_json_active_oauth(Some(&account), &mut mirror)?;
        } else {
            mirror.current_account_id = None;
            write_auth_json_active_oauth(None, &mut mirror)?;
        }
    } else if was_current {
        if auth_slot_is_oauth {
            if account.is_authenticated() {
                write_auth_json_active_oauth(Some(&account), &mut mirror)?;
            } else {
                mirror.current_account_id = None;
                write_auth_json_active_oauth(None, &mut mirror)?;
            }
        } else {
            // User externally logged out or switched auth.json to an API key: never write back old OAuth!
            mirror.current_account_id = None;
        }
    }
    write_mirror_store(&mirror)?;
    Ok(account)
}

fn find_account_locked(account_id: &str) -> Result<Option<StoredOAuthAccount>, AppError> {
    let (_, accounts) = status_from_store_locked()?;
    Ok(accounts.into_iter().find(|a| a.id == account_id))
}

pub fn status() -> Result<OpencodeOAuthStatus, AppError> {
    let _guard = lock_file_operation(opencode_config_lock());
    status_from_store_locked().map(|(status, _)| status)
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

pub(crate) async fn start_login_at(
    server: &str,
    target_account_id: Option<String>,
) -> Result<OpencodeLoginStart, String> {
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

    let account_id = user
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let email = user
        .get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let (org_id, org_name) = match selected_org {
        Some((id, name)) => (Some(id), Some(name)),
        None => (None, None),
    };
    let label = org_name
        .clone()
        .or_else(|| email.clone())
        .unwrap_or_else(|| "OpenCode".to_string());
    let now_ms = now_millis();
    let expires = if token.expires_in > 0 {
        now_ms + token.expires_in * 1000
    } else {
        0
    };

    Ok(StoredOAuthAccount {
        id: new_credential_id(),
        label,
        access: token.access_token.clone(),
        refresh: token.refresh_token.clone(),
        expires,
        server: normalize_console_server(server),
        account_id,
        email,
        org_id,
        org_name,
        rejected: false,
        time_created: now_ms,
    })
}

pub async fn poll_login(flow_id: &str) -> Result<OpencodeLoginPoll, String> {
    let mut snapshot = {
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

    let token = if let Some(cached) = snapshot.token.clone() {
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

        if let Some(access_token) = payload
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let Some(refresh_token) = payload
                .get("refresh_token")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                PENDING_LOGINS.lock().await.remove(flow_id);
                return Err("OpenCode token response missing refresh_token".to_string());
            };
            let expires_in = payload
                .get("expires_in")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let org_id = payload
                .get("org_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let exchanged = TokenExchange {
                access_token: access_token.to_string(),
                refresh_token: refresh_token.to_string(),
                expires_in,
                org_id,
            };
            snapshot.token = Some(exchanged.clone());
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

    let claimed = {
        let mut pending = PENDING_LOGINS.lock().await;
        pending.remove(flow_id)
    };
    let Some(mut claimed) = claimed else {
        return Ok(OpencodeLoginPoll::ended("cancelled"));
    };

    let saved = {
        let _guard = lock_file_operation(opencode_config_lock());
        match save_oauth_account_locked(
            account,
            SaveMatchMode::Login {
                reauth_target_id: claimed.target_account_id.as_deref(),
            },
            true,
        ) {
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
    let db_path = get_opencode_db_path();
    let mut mirror = read_mirror_store();

    if let Some(conn) = open_opencode_db_readwrite(&db_path)? {
        if sqlite_table_exists(&conn, "credential")? {
            let (rows, _) = read_sqlite_integration_rows(&conn)?;
            let target = rows
                .into_iter()
                .filter_map(|(id, label, value, _active, created)| {
                    StoredOAuthAccount::from_credential_row(id, label, &value, created)
                })
                .find(|a| a.id == account_id)
                .ok_or_else(|| {
                    AppError::InvalidInput(format!(
                        "OpenCode OAuth account not found: {account_id}"
                    ))
                })?;
            if !target.is_authenticated() {
                return Err(AppError::InvalidInput(
                    "This OpenCode session has expired. Please sign in again.".to_string(),
                ));
            }
            let has_time_updated = sqlite_column_exists(&conn, "credential", "time_updated")?;
            let now_ms = now_millis();
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| AppError::Database(format!("开启 OpenCode 数据库事务失败: {e}")))?;
            tx.execute(
                "UPDATE credential SET active = 0 WHERE integration_id = ?1",
                [OPENCODE_INTEGRATION_ID],
            )
            .map_err(|e| AppError::Database(format!("重置 OpenCode 激活状态失败: {e}")))?;
            if has_time_updated {
                tx.execute(
                    "UPDATE credential SET active = 1, time_updated = ?1 WHERE id = ?2",
                    rusqlite::params![now_ms, account_id],
                )
            } else {
                tx.execute(
                    "UPDATE credential SET active = 1 WHERE id = ?1",
                    [account_id],
                )
            }
            .map_err(|e| AppError::Database(format!("切换 OpenCode 账号失败: {e}")))?;
            tx.commit()
                .map_err(|e| AppError::Database(format!("提交 OpenCode 账号切换失败: {e}")))?;
            mirror.current_account_id = Some(account_id.to_string());
            mirror.sqlite_synced = true;
            write_mirror_store(&mirror)?;
            return status_from_store_locked().map(|(status, _)| status);
        }
    }

    let target = mirror
        .accounts
        .iter()
        .find(|a| a.id == account_id)
        .cloned()
        .ok_or_else(|| {
            AppError::InvalidInput(format!("OpenCode OAuth account not found: {account_id}"))
        })?;
    if !target.is_authenticated() {
        return Err(AppError::InvalidInput(
            "This OpenCode session has expired. Please sign in again.".to_string(),
        ));
    }
    mirror.current_account_id = Some(target.id.clone());
    write_auth_json_active_oauth(Some(&target), &mut mirror)?;
    write_mirror_store(&mirror)?;
    status_from_store_locked().map(|(status, _)| status)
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
    let mut mirror = read_mirror_store();
    mirror.accounts.retain(|a| a.id != account_id);

    let db_path = get_opencode_db_path();
    if let Some(conn) = open_opencode_db_readwrite(&db_path)? {
        if sqlite_table_exists(&conn, "credential")? {
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| AppError::Database(format!("开启 OpenCode 数据库事务失败: {e}")))?;
            tx.execute(
                "DELETE FROM credential WHERE id = ?1 AND integration_id = ?2",
                rusqlite::params![account_id, OPENCODE_INTEGRATION_ID],
            )
            .map_err(|e| AppError::Database(format!("删除 OpenCode 账号失败: {e}")))?;
            let has_active: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM credential WHERE integration_id = ?1 AND COALESCE(active, 0) = 1)",
                    [OPENCODE_INTEGRATION_ID],
                    |row| row.get(0),
                )
                .map_err(|e| AppError::Database(format!("检查 OpenCode 激活账号失败: {e}")))?;
            if !has_active {
                let next_id: Option<String> = tx
                    .query_row(
                        "SELECT id FROM credential WHERE integration_id = ?1 \
                         ORDER BY COALESCE(time_created, 0) DESC, id DESC LIMIT 1",
                        [OPENCODE_INTEGRATION_ID],
                        |row| row.get(0),
                    )
                    .ok();
                if let Some(next_id) = next_id {
                    tx.execute("UPDATE credential SET active = 1 WHERE id = ?1", [next_id])
                        .map_err(|e| {
                            AppError::Database(format!("恢复 OpenCode 默认账号失败: {e}"))
                        })?;
                }
            }
            tx.commit()
                .map_err(|e| AppError::Database(format!("提交 OpenCode 账号删除失败: {e}")))?;
            if mirror.current_account_id.as_deref() == Some(account_id) {
                mirror.current_account_id = None;
            }
            mirror.sqlite_synced = true;
            write_mirror_store(&mirror)?;
            return status_from_store_locked().map(|(status, _)| status);
        }
    }

    let was_current = mirror.current_account_id.as_deref() == Some(account_id);
    if was_current || mirror.accounts.is_empty() {
        let next_active = mirror
            .accounts
            .iter()
            .find(|a| a.is_authenticated())
            .cloned();
        mirror.current_account_id = next_active.as_ref().map(|a| a.id.clone());
        write_auth_json_active_oauth(next_active.as_ref(), &mut mirror)?;
    }
    write_mirror_store(&mirror)?;
    status_from_store_locked().map(|(status, _)| status)
}

fn expired_quota(message: String) -> SubscriptionQuota {
    SubscriptionQuota {
        tool: "opencode_oauth".to_string(),
        credential_status: CredentialStatus::Expired,
        credential_message: Some("Session expired".to_string()),
        success: false,
        tiers: vec![],
        extra_usage: None,
        reset_credits: None,
        credits_balance: None,
        plan_name: None,
        error: Some(message),
        queried_at: Some(now_millis()),
    }
}

fn error_quota(message: String) -> SubscriptionQuota {
    SubscriptionQuota {
        tool: "opencode_oauth".to_string(),
        credential_status: CredentialStatus::Valid,
        credential_message: None,
        success: false,
        tiers: vec![],
        extra_usage: None,
        reset_credits: None,
        credits_balance: None,
        plan_name: None,
        error: Some(message),
        queried_at: Some(now_millis()),
    }
}

enum RefreshOutcome {
    Refreshed(Box<StoredOAuthAccount>),
    Invalidated,
    Failed(String),
}

fn invalidate_account_if_unchanged_locked(expected: &StoredOAuthAccount) -> bool {
    let Ok(Some(mut disk)) = find_account_locked(&expected.id) else {
        return true;
    };
    if !disk.is_authenticated() {
        return true;
    }
    if disk.access != expected.access || disk.refresh != expected.refresh {
        return false;
    }
    disk.access.clear();
    disk.refresh.clear();
    disk.expires = 0;
    disk.rejected = true;
    let _ = save_oauth_account_locked(disk, SaveMatchMode::ExactExistingId, false);
    true
}

async fn refresh_account_token(current: &StoredOAuthAccount) -> RefreshOutcome {
    let _refresh_guard = REFRESH_LOCK.lock().await;
    // Re-read inside lock in case another caller refreshed or deleted it meanwhile
    let latest = {
        let _guard = lock_file_operation(opencode_config_lock());
        match find_account_locked(&current.id) {
            Ok(Some(acc)) => acc,
            Ok(None) => return RefreshOutcome::Invalidated,
            Err(e) => return RefreshOutcome::Failed(e.to_string()),
        }
    };
    if !latest.is_authenticated() {
        return RefreshOutcome::Invalidated;
    }
    if latest.access != current.access && latest.expires > now_millis() + REFRESH_MARGIN_MS {
        return RefreshOutcome::Refreshed(Box::new(latest));
    }

    let url = format!("{}/auth/device/token", latest.normalized_server());
    let (_, client) = upstream_for_url(&url);
    let resp = match client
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
    {
        Ok(resp) => resp,
        Err(e) => return RefreshOutcome::Failed(format!("Network error refreshing session: {e}")),
    };
    let status = resp.status();
    let payload: Value = resp.json().await.unwrap_or(Value::Null);

    if (status == reqwest::StatusCode::BAD_REQUEST
        && payload.get("error").and_then(Value::as_str) == Some("invalid_grant"))
        || status == reqwest::StatusCode::UNAUTHORIZED
    {
        let _guard = lock_file_operation(opencode_config_lock());
        if let Ok(Some(disk)) = find_account_locked(&latest.id) {
            if (disk.access != latest.access || disk.refresh != latest.refresh)
                && disk.is_authenticated()
            {
                return RefreshOutcome::Refreshed(Box::new(disk));
            }
        }
        invalidate_account_if_unchanged_locked(&latest);
        return RefreshOutcome::Invalidated;
    }
    if !status.is_success() {
        return RefreshOutcome::Failed(format!(
            "Failed to refresh OpenCode session (HTTP {status})"
        ));
    }

    let Some(access) = payload
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return RefreshOutcome::Failed("Refresh response missing access_token".to_string());
    };
    let Some(refresh) = payload
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return RefreshOutcome::Failed("Refresh response missing refresh_token".to_string());
    };
    let expires_in = payload
        .get("expires_in")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let mut updated = latest.clone();
    updated.access = access.to_string();
    updated.refresh = refresh.to_string();
    updated.expires = if expires_in > 0 {
        now_millis() + expires_in * 1000
    } else {
        0
    };
    updated.rejected = false;
    if let Some(org_id) = payload
        .get("org_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if updated.org_id.as_deref() != Some(org_id) {
            updated.org_id = Some(org_id.to_string());
            updated.org_name = Some(org_id.to_string());
        }
    }

    let saved = {
        let _guard = lock_file_operation(opencode_config_lock());
        match find_account_locked(&latest.id) {
            Ok(None) => return RefreshOutcome::Invalidated,
            Ok(Some(disk)) if disk.access != latest.access || disk.refresh != latest.refresh => {
                return RefreshOutcome::Refreshed(Box::new(disk));
            }
            Ok(Some(_)) => {}
            Err(e) => return RefreshOutcome::Failed(e.to_string()),
        }
        match save_oauth_account_locked(updated, SaveMatchMode::ExactExistingId, false) {
            Ok(saved) => saved,
            Err(e) => return RefreshOutcome::Failed(e.to_string()),
        }
    };
    RefreshOutcome::Refreshed(Box::new(saved))
}

async fn send_go_usage_oauth(
    url: &str,
    access_token: &str,
    org_id: Option<&str>,
) -> Result<(reqwest::StatusCode, bytes::Bytes), String> {
    let (_, client) = upstream_for_url(url);
    let mut req = client
        .get(url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .timeout(Duration::from_secs(15));
    if let Some(org) = org_id.filter(|s| !s.is_empty()) {
        req = req.header("x-opencode-org-id", org);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    let status = resp.status();
    let raw = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed to read response: {e}"))?;
    Ok((status, raw))
}

pub async fn quota(account_id: &str) -> Result<SubscriptionQuota, String> {
    let account = {
        let _guard = lock_file_operation(opencode_config_lock());
        find_account_locked(account_id).map_err(|e| e.to_string())?
    }
    .ok_or_else(|| format!("OpenCode OAuth account not found: {account_id}"))?;
    let origin = origin_of(&account.normalized_server())?;
    let usage_url = format!("{origin}/zen/go/v1/usage");
    quota_at(&account.id, &usage_url).await
}

pub(crate) async fn quota_at(
    account_id: &str,
    usage_url: &str,
) -> Result<SubscriptionQuota, String> {
    let mut account = {
        let _guard = lock_file_operation(opencode_config_lock());
        find_account_locked(account_id).map_err(|e| e.to_string())?
    }
    .ok_or_else(|| format!("OpenCode OAuth account not found: {account_id}"))?;

    if !account.is_authenticated() {
        return Ok(expired_quota(
            "Authentication failed: OpenCode session expired, please sign in again".to_string(),
        ));
    }

    let mut refreshed = false;
    if account.expires > 0 && account.expires <= now_millis() + REFRESH_MARGIN_MS {
        match refresh_account_token(&account).await {
            RefreshOutcome::Refreshed(next) => {
                account = *next;
                refreshed = true;
            }
            RefreshOutcome::Invalidated => {
                return Ok(expired_quota(
                    "Authentication failed: OpenCode session expired, please sign in again"
                        .to_string(),
                ));
            }
            RefreshOutcome::Failed(err) => return Err(err),
        }
    }

    let (mut status, mut raw) =
        send_go_usage_oauth(usage_url, &account.access, account.org_id.as_deref()).await?;

    if status == reqwest::StatusCode::UNAUTHORIZED && !refreshed {
        match refresh_account_token(&account).await {
            RefreshOutcome::Refreshed(next) => {
                account = *next;
                (status, raw) =
                    send_go_usage_oauth(usage_url, &account.access, account.org_id.as_deref())
                        .await?;
            }
            RefreshOutcome::Invalidated => {
                return Ok(expired_quota(
                    "Authentication failed: OpenCode session expired, please sign in again"
                        .to_string(),
                ));
            }
            RefreshOutcome::Failed(err) => return Err(err),
        }
    }

    if status == reqwest::StatusCode::UNAUTHORIZED {
        let _guard = lock_file_operation(opencode_config_lock());
        invalidate_account_if_unchanged_locked(&account);
        return Ok(expired_quota(format!(
            "Authentication failed (HTTP {status})"
        )));
    }
    if status == reqwest::StatusCode::FORBIDDEN {
        let is_entitlement = serde_json::from_slice::<Value>(&raw).ok().is_some_and(|v| {
            v.pointer("/error/type").and_then(Value::as_str) == Some("EntitlementError")
                || v.pointer("/error/message")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.contains("Go subscription"))
        });
        if is_entitlement {
            // Pure Console / Zen workspace without a Go subscription
            return Ok(SubscriptionQuota {
                tool: "opencode_oauth".to_string(),
                credential_status: CredentialStatus::Valid,
                credential_message: None,
                success: true,
                tiers: vec![],
                extra_usage: None,
                reset_credits: None,
                credits_balance: None,
                plan_name: None,
                error: None,
                queried_at: Some(now_millis()),
            });
        }
        return Ok(error_quota(classify_opencode_go_forbidden(&raw)));
    }
    if !status.is_success() {
        return Ok(error_quota(format!(
            "API error (HTTP {status}): {}",
            String::from_utf8_lossy(&raw)
        )));
    }

    let body: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(e) => return Ok(error_quota(format!("Failed to parse response: {e}"))),
    };
    let tiers = parse_opencode_go_tiers(&body);
    if tiers.is_empty() {
        return Ok(error_quota("Unexpected usage response shape".to_string()));
    }
    Ok(SubscriptionQuota {
        tool: "opencode_oauth".to_string(),
        credential_status: CredentialStatus::Valid,
        credential_message: None,
        success: true,
        tiers,
        extra_usage: None,
        reset_credits: None,
        credits_balance: None,
        plan_name: Some("Go".to_string()),
        error: None,
        queried_at: Some(now_millis()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let quota = quota_at(&acc_id, &format!("{base_url}/zen/go/v1/usage"))
            .await
            .unwrap();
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

        // Remove OAuth account restores existing API key row as active
        let after_rm = remove_account(&acc_id).await.unwrap();
        assert!(after_rm.accounts.is_empty());
        assert!(after_rm.active_is_api_key);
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
            save_oauth_account_locked(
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
                SaveMatchMode::Login {
                    reauth_target_id: None,
                },
                true,
            )
            .unwrap()
        };

        let q = quota_at(&saved.id, &format!("{base_url}/zen/go/v1/usage"))
            .await
            .unwrap();
        assert!(q.success);
        assert!(q.tiers.is_empty());

        let expiring = {
            let _guard = lock_file_operation(opencode_config_lock());
            save_oauth_account_locked(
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
                SaveMatchMode::Login {
                    reauth_target_id: None,
                },
                true,
            )
            .unwrap()
        };

        let q2 = quota_at(&expiring.id, &format!("{base_url}/zen/go/v1/usage"))
            .await
            .unwrap();
        assert!(!q2.success);
        assert!(matches!(q2.credential_status, CredentialStatus::Expired));
        let st = status().unwrap();
        let acc = st.accounts.iter().find(|a| a.id == expiring.id).unwrap();
        assert!(!acc.authenticated);
    }

    #[test]
    #[serial]
    fn v1_fallback_writes_auth_json_without_creating_opencode_db() {
        let _env = TestEnv::new();
        let db_path = get_opencode_db_path();
        assert!(!db_path.exists());

        let auth_path = get_opencode_auth_path();
        std::fs::write(
            &auth_path,
            json!({"anthropic": {"type": "api", "key": "anth-keep"}}).to_string(),
        )
        .unwrap();

        let acc = StoredOAuthAccount {
            id: "cred_v1_1".to_string(),
            label: "Workspace A".to_string(),
            access: "acc-v1".to_string(),
            refresh: "ref-v1".to_string(),
            expires: now_millis() + 3_600_000,
            server: DEFAULT_CONSOLE_SERVER.to_string(),
            account_id: Some("usr_1".to_string()),
            email: Some("v1@example.com".to_string()),
            org_id: Some("wrk_a".to_string()),
            org_name: Some("Workspace A".to_string()),
            rejected: false,
            time_created: now_millis(),
        };
        {
            let _guard = lock_file_operation(opencode_config_lock());
            save_oauth_account_locked(
                acc,
                SaveMatchMode::Login {
                    reauth_target_id: None,
                },
                true,
            )
            .unwrap();
        }
        assert!(!db_path.exists());
        let auth_val: Value =
            serde_json::from_str(&std::fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(auth_val["anthropic"]["key"], "anth-keep");
        assert_eq!(auth_val["opencode"]["type"], "oauth");
        assert_eq!(auth_val["opencode"]["access"], "acc-v1");
    }

    #[tokio::test]
    #[serial]
    async fn legacy_auth_json_refresh_persists_and_invalid_grant_clears() {
        let _env = TestEnv::new();
        let auth_path = get_opencode_auth_path();
        std::fs::write(
            &auth_path,
            json!({"anthropic": {"type": "api", "key": "anth-keep"}}).to_string(),
        )
        .unwrap();

        let (base_url, _reqs, _handle) = spawn_mock_server(move |_method, path, _body| {
            if path == "/console/auth/device/token" {
                (
                    200,
                    json!({
                        "access_token": "acc-v1-new",
                        "refresh_token": "ref-v1-new",
                        "expires_in": 3600
                    })
                    .to_string(),
                )
            } else {
                (404, "{}".to_string())
            }
        });
        let server = format!("{base_url}/console");
        let saved = {
            let _guard = lock_file_operation(opencode_config_lock());
            save_oauth_account_locked(
                StoredOAuthAccount {
                    id: "cred_v1_refresh".to_string(),
                    label: "Legacy Active".to_string(),
                    access: "acc-v1-old".to_string(),
                    refresh: "ref-v1-old".to_string(),
                    expires: now_millis() + 10_000,
                    server: server.clone(),
                    account_id: Some("usr_v1".to_string()),
                    email: Some("v1@example.com".to_string()),
                    org_id: Some("wrk_v1".to_string()),
                    org_name: Some("Legacy Active".to_string()),
                    rejected: false,
                    time_created: now_millis(),
                },
                SaveMatchMode::Login {
                    reauth_target_id: None,
                },
                true,
            )
            .unwrap()
        };

        let outcome = refresh_account_token(&saved).await;
        assert!(matches!(outcome, RefreshOutcome::Refreshed(_)));
        let auth_val: Value =
            serde_json::from_str(&std::fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(auth_val["opencode"]["access"], "acc-v1-new");
        assert_eq!(auth_val["opencode"]["refresh"], "ref-v1-new");
        assert_eq!(auth_val["anthropic"]["key"], "anth-keep");

        // Now simulate invalid_grant clearing the active legacy credential
        let (base_url2, _reqs2, _handle2) = spawn_mock_server(move |_method, path, _body| {
            if path == "/console/auth/device/token" {
                (400, json!({"error": "invalid_grant"}).to_string())
            } else {
                (404, "{}".to_string())
            }
        });
        let mut stale = saved.clone();
        stale.server = format!("{base_url2}/console");
        stale.access = "acc-v1-new".to_string();
        stale.refresh = "ref-v1-new".to_string();
        {
            let _guard = lock_file_operation(opencode_config_lock());
            save_oauth_account_locked(stale.clone(), SaveMatchMode::ExactExistingId, false)
                .unwrap();
        }
        let outcome2 = refresh_account_token(&stale).await;
        assert!(matches!(outcome2, RefreshOutcome::Invalidated));
        let auth_after: Value =
            serde_json::from_str(&std::fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert!(auth_after.get("opencode").is_none());
        assert_eq!(auth_after["anthropic"]["key"], "anth-keep");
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
            v1_replaced_entry: None,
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
            save_oauth_account_locked(
                personal,
                SaveMatchMode::Login {
                    reauth_target_id: None,
                },
                true,
            )
            .unwrap();
            // User clicked reauth on cred_personal, but signed into Team workspace in browser
            save_oauth_account_locked(
                team,
                SaveMatchMode::Login {
                    reauth_target_id: Some("cred_personal"),
                },
                true,
            )
            .unwrap();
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
    async fn v1_preserves_and_restores_zen_api_key_and_respects_external_logout() {
        let _env = TestEnv::new();
        let auth_path = get_opencode_auth_path();
        std::fs::write(
            &auth_path,
            json!({
                "opencode": {"type": "api", "key": "zen-key-keep"},
                "anthropic": {"type": "api", "key": "anth-keep"}
            })
            .to_string(),
        )
        .unwrap();

        let (base_url, _reqs, _handle) = spawn_mock_server(move |_method, path, _body| {
            if path == "/console/auth/device/token" {
                (
                    200,
                    json!({
                        "access_token": "acc-refreshed-bg",
                        "refresh_token": "ref-refreshed-bg",
                        "expires_in": 3600
                    })
                    .to_string(),
                )
            } else {
                (404, "{}".to_string())
            }
        });

        let acc = StoredOAuthAccount {
            id: "cred_v1_oauth".to_string(),
            label: "Workspace".to_string(),
            access: "acc-1".to_string(),
            refresh: "ref-1".to_string(),
            expires: now_millis() + 10_000,
            server: format!("{base_url}/console"),
            account_id: Some("usr_1".to_string()),
            email: Some("v1@example.com".to_string()),
            org_id: Some("wrk_1".to_string()),
            org_name: Some("Workspace".to_string()),
            rejected: false,
            time_created: now_millis(),
        };
        {
            let _guard = lock_file_operation(opencode_config_lock());
            save_oauth_account_locked(
                acc.clone(),
                SaveMatchMode::Login {
                    reauth_target_id: None,
                },
                true,
            )
            .unwrap();
        }
        let auth_during: Value =
            serde_json::from_str(&std::fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(auth_during["opencode"]["type"], "oauth");

        // Removing the last managed OAuth account restores the replaced Zen API key
        let after_rm = remove_account(&acc.id).await.unwrap();
        assert!(after_rm.accounts.is_empty());
        assert!(after_rm.active_is_api_key);
        let auth_restored: Value =
            serde_json::from_str(&std::fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(auth_restored["opencode"]["type"], "api");
        assert_eq!(auth_restored["opencode"]["key"], "zen-key-keep");
        assert_eq!(auth_restored["anthropic"]["key"], "anth-keep");

        // Re-login, then simulate external switch back to API key in auth.json
        {
            let _guard = lock_file_operation(opencode_config_lock());
            save_oauth_account_locked(
                acc.clone(),
                SaveMatchMode::Login {
                    reauth_target_id: None,
                },
                true,
            )
            .unwrap();
        }
        std::fs::write(
            &auth_path,
            json!({"opencode": {"type": "api", "key": "zen-key-new"}}).to_string(),
        )
        .unwrap();
        let st_ext = status().unwrap();
        assert!(st_ext.active_is_api_key);
        assert!(st_ext.current_account_id.is_none());

        // Background refresh must NOT overwrite user's newly configured API key
        let refreshed = refresh_account_token(&acc).await;
        assert!(matches!(refreshed, RefreshOutcome::Refreshed(_)));
        let auth_after_refresh: Value =
            serde_json::from_str(&std::fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(auth_after_refresh["opencode"]["type"], "api");
        assert_eq!(auth_after_refresh["opencode"]["key"], "zen-key-new");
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

        let q = quota_at("cred_b_stale", &format!("{base_url}/zen/go/v1/usage"))
            .await
            .unwrap();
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
            v1_replaced_entry: None,
        })
        .unwrap();

        let st = status().unwrap();
        assert_eq!(st.accounts.len(), 2);
        assert_eq!(st.current_account_id.as_deref(), Some("cred_a"));
    }
}
