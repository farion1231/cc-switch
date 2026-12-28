//! Grok Build Desktop（原 Cursor 内核）的官方账号快照管理与切换。
//!
//! Grok Build Desktop 把登录状态存在 `<Cursor 用户目录>/User/globalStorage/state.vscdb`
//! 的 `ItemTable` 里（含 `cursor-safe-storage:v1:` 加密令牌与 DPoP 密钥对），与 Grok CLI 的
//! `~/.grok/auth.json` 各自独立。CC Switch 不解密这些令牌，而是把相关键原样拍快照存到
//! `~/.cc-switch/grokbuild_desktop_accounts.json`（0600，不同步云端），切换时用 SQLite
//! `BEGIN IMMEDIATE` 事务原位写回，并清除目标快照里不存在的旧键。
//!
//! 安全规则：
//! - 写 `state.vscdb` 前（切号、准备登录新账号）检查 Desktop 进程是否正在运行；若运行中直接
//!   拒绝并提示用户手动关闭后再试，绝不主动杀进程。
//! - 覆写未收录或认不出的登录前，先把原快照暂存到 `grokbuild-desktop-login-stash.json`（0600）。
//! - 删除账号只删 CC Switch 自己的副本，绝不登出桌面端。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::sync_utils::MutexExt;

const STORE_FILENAME: &str = "grokbuild_desktop_accounts.json";
const STASH_FILENAME: &str = "grokbuild-desktop-login-stash.json";

/// `state.vscdb` `ItemTable` 中归属于桌面端登录状态的全部键。
pub const DESKTOP_AUTH_KEYS: &[&str] = &[
    "cursorAuth/accessToken",
    "cursorAuth/refreshToken",
    "cursorAuth/dpopKey",
    "cursorAuth/dpopJkt",
    "secret://cursorAuth/xaiBrowserSession",
    "cursorAuth/cachedEmail",
    "cursorAuth/cachedScopedProfile",
    "cursorAuth/cachedSignUpType",
    "cursorAuth/storedServerBackendUrl",
    "cursorAuth/stripeMembershipAuthId",
    "cursorAuth/stripeMembershipType",
    "cursorAuth/stripeSubscriptionStatus",
    "cursorAuth/cachedTeam",
    "adminSettings.cachedAuthId",
    "glass.lastSignedInAuthId",
    "cursor.agentsWindow.requestAccount",
    "cursor.agentsWindow.gateMirror",
    "mcpService.userToolChoiceSync",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AccountData {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sign_up_type: Option<String>,
    #[serde(default)]
    snapshot: BTreeMap<String, String>,
    added_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    accounts: BTreeMap<String, AccountData>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StashFile {
    version: u32,
    captured_at: i64,
    snapshot: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GrokBuildDesktopAccount {
    pub id: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub plan: Option<String>,
    pub sign_up_type: Option<String>,
    pub added_at: i64,
}

impl GrokBuildDesktopAccount {
    pub fn label(&self) -> String {
        self.email
            .clone()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| self.display_name.clone().filter(|v| !v.trim().is_empty()))
            .unwrap_or_else(|| self.id.clone())
    }
}

impl From<&AccountData> for GrokBuildDesktopAccount {
    fn from(data: &AccountData) -> Self {
        Self {
            id: data.id.clone(),
            email: data.email.clone(),
            display_name: data.display_name.clone(),
            plan: data.plan.clone(),
            sign_up_type: data.sign_up_type.clone(),
            added_at: data.added_at,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GrokBuildDesktopAccountStatus {
    pub accounts: Vec<GrokBuildDesktopAccount>,
    pub current_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uncollected_login: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrokBuildDesktopLiveState {
    pub running: bool,
    pub signed_in: bool,
    pub recognized: bool,
    pub imported: bool,
    pub current_account_id: Option<String>,
    pub uncollected_login: Option<String>,
    pub plan: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImportOutcome {
    pub account: GrokBuildDesktopAccount,
    pub created: bool,
}

#[derive(Debug, Clone)]
struct ParsedIdentity {
    id: String,
    email: Option<String>,
    display_name: Option<String>,
    plan: Option<String>,
    sign_up_type: Option<String>,
}

enum LiveSnapshotKind {
    SignedOut,
    Unrecognized,
    Recognized(ParsedIdentity),
}

fn non_empty_map(map: &BTreeMap<String, String>, key: &str) -> Option<String> {
    map.get(key)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn json_str(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_identity(snapshot: &BTreeMap<String, String>) -> LiveSnapshotKind {
    let has_token = [
        "cursorAuth/accessToken",
        "cursorAuth/refreshToken",
        "secret://cursorAuth/xaiBrowserSession",
    ]
    .iter()
    .any(|key| non_empty_map(snapshot, key).is_some());

    if !has_token {
        return LiveSnapshotKind::SignedOut;
    }

    let email = non_empty_map(snapshot, "cursorAuth/cachedEmail");
    let scoped_profile = snapshot
        .get("cursorAuth/cachedScopedProfile")
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let request_account = snapshot
        .get("cursor.agentsWindow.requestAccount")
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());

    let display_name = scoped_profile
        .as_ref()
        .and_then(|v| json_str(v, "displayName"));
    let plan = non_empty_map(snapshot, "cursorAuth/stripeMembershipType");
    let sign_up_type = non_empty_map(snapshot, "cursorAuth/cachedSignUpType");

    let id = scoped_profile
        .as_ref()
        .and_then(|v| json_str(v, "authId"))
        .or_else(|| non_empty_map(snapshot, "adminSettings.cachedAuthId"))
        .or_else(|| non_empty_map(snapshot, "glass.lastSignedInAuthId"))
        .or_else(|| non_empty_map(snapshot, "cursorAuth/stripeMembershipAuthId"))
        .or_else(|| request_account.as_ref().and_then(|v| json_str(v, "authId")))
        .or_else(|| email.as_ref().map(|e| format!("email:{e}")));

    match id {
        Some(id) => LiveSnapshotKind::Recognized(ParsedIdentity {
            id,
            email,
            display_name,
            plan,
            sign_up_type,
        }),
        None => LiveSnapshotKind::Unrecognized,
    }
}

fn sqlite_value_to_string(value: rusqlite::types::Value) -> Option<String> {
    match value {
        rusqlite::types::Value::Text(s) => Some(s),
        rusqlite::types::Value::Blob(bytes) => String::from_utf8(bytes).ok(),
        rusqlite::types::Value::Integer(n) => Some(n.to_string()),
        rusqlite::types::Value::Real(n) => Some(n.to_string()),
        rusqlite::types::Value::Null => None,
    }
}

fn read_live_snapshot(db_path: &Path) -> Result<Option<BTreeMap<String, String>>, AppError> {
    if !db_path.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| AppError::Config(format!("打开 state.vscdb 失败: {e}")))?;
    conn.busy_timeout(Duration::from_secs(2))
        .map_err(|e| AppError::Config(format!("设置 state.vscdb busy_timeout 失败: {e}")))?;

    let placeholders = std::iter::repeat_n("?", DESKTOP_AUTH_KEYS.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("SELECT key, value FROM ItemTable WHERE key IN ({placeholders})");
    let mut stmt = match conn.prepare(&sql) {
        Ok(stmt) => stmt,
        Err(e) => {
            if e.to_string().contains("no such table") {
                return Ok(None);
            }
            return Err(AppError::Config(format!("查询 state.vscdb 失败: {e}")));
        }
    };

    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(DESKTOP_AUTH_KEYS.iter()),
            |row| {
                let key: String = row.get(0)?;
                let val: rusqlite::types::Value = row.get(1)?;
                Ok((key, val))
            },
        )
        .map_err(|e| AppError::Config(format!("读取 state.vscdb 失败: {e}")))?;

    let mut out = BTreeMap::new();
    for row in rows {
        let (key, val) =
            row.map_err(|e| AppError::Config(format!("解析 state.vscdb 行失败: {e}")))?;
        if let Some(text) = sqlite_value_to_string(val) {
            out.insert(key, text);
        }
    }
    Ok(Some(out))
}

fn write_live_snapshot(
    db_path: &Path,
    target: Option<&BTreeMap<String, String>>,
) -> Result<(), AppError> {
    if !db_path.is_file() {
        return Err(AppError::localized(
            "grokbuild.desktop.state_db_missing",
            "未找到 Grok Build Desktop 数据文件（state.vscdb），请先启动并登录一次 Grok Build Desktop。",
            "Grok Build Desktop state.vscdb was not found. Launch and sign in to Grok Build Desktop first.",
        ));
    }
    let mut conn = Connection::open(db_path)
        .map_err(|e| AppError::Config(format!("打开 state.vscdb 失败: {e}")))?;
    conn.busy_timeout(Duration::from_secs(3))
        .map_err(|e| AppError::Config(format!("设置 state.vscdb busy_timeout 失败: {e}")))?;

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| AppError::Config(format!("开启 state.vscdb 事务失败: {e}")))?;
    for key in DESKTOP_AUTH_KEYS {
        if let Some(val) = target.and_then(|map| map.get(*key)) {
            tx.execute(
                "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![key, val],
            )
            .map_err(|e| AppError::Config(format!("写入 state.vscdb 键 {key} 失败: {e}")))?;
        } else {
            tx.execute(
                "DELETE FROM ItemTable WHERE key = ?1",
                rusqlite::params![key],
            )
            .map_err(|e| AppError::Config(format!("清理 state.vscdb 键 {key} 失败: {e}")))?;
        }
    }
    tx.commit()
        .map_err(|e| AppError::Config(format!("提交 state.vscdb 事务失败: {e}")))?;
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    Ok(())
}

fn clear_molten_account_caches(db_path: &Path) {
    // db_path is <user_data>/User/globalStorage/state.vscdb
    let Some(user_data_dir) = db_path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
    else {
        return;
    };
    let molten_dir = user_data_dir.join("molten");
    for filename in ["hosted-account.json", "account-plan.json"] {
        let cache_path = molten_dir.join(filename);
        if cache_path.is_file() {
            if let Err(err) = std::fs::remove_file(&cache_path) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("清理 Molten 账号缓存失败 ({}): {err}", cache_path.display());
                }
            }
        }
    }
}

pub struct GrokBuildDesktopAccountManager {
    data_dir: PathBuf,
    db_path: Box<dyn Fn() -> PathBuf + Send + Sync>,
    is_running: Box<dyn Fn() -> bool + Send + Sync>,
    lock: Mutex<()>,
}

impl GrokBuildDesktopAccountManager {
    pub fn new(app_config_dir: PathBuf) -> Self {
        Self {
            data_dir: app_config_dir,
            db_path: Box::new(crate::grok_desktop::desktop_state_db_path),
            is_running: Box::new(crate::grok_desktop::is_desktop_running),
            lock: Mutex::new(()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_hooks(
        app_config_dir: PathBuf,
        db_path: Box<dyn Fn() -> PathBuf + Send + Sync>,
        is_running: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            data_dir: app_config_dir,
            db_path,
            is_running,
            lock: Mutex::new(()),
        }
    }

    fn store_path(&self) -> PathBuf {
        self.data_dir.join(STORE_FILENAME)
    }

    fn stash_path(&self) -> PathBuf {
        self.data_dir.join(STASH_FILENAME)
    }

    fn load_store(&self) -> Result<StoreFile, AppError> {
        let path = self.store_path();
        match std::fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw)
                .map_err(|e| AppError::Config(format!("解析 {} 失败: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(StoreFile {
                version: 1,
                accounts: BTreeMap::new(),
            }),
            Err(e) => Err(AppError::io(&path, e)),
        }
    }

    fn save_store(&self, store: &StoreFile) -> Result<(), AppError> {
        let mut store_to_write = StoreFile {
            version: if store.version == 0 { 1 } else { store.version },
            accounts: store.accounts.clone(),
        };
        if store_to_write.version == 0 {
            store_to_write.version = 1;
        }
        let bytes = serde_json::to_vec_pretty(&store_to_write)
            .map_err(|e| AppError::Config(format!("序列化 Desktop 账号表失败: {e}")))?;
        atomic_write_private(&self.store_path(), &bytes)
    }

    fn write_stash(&self, snapshot: &BTreeMap<String, String>) -> Result<(), AppError> {
        let stash = StashFile {
            version: 1,
            captured_at: chrono::Utc::now().timestamp(),
            snapshot: snapshot.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&stash)
            .map_err(|e| AppError::Config(format!("序列化 Desktop 暂存失败: {e}")))?;
        atomic_write_private(&self.stash_path(), &bytes)
    }

    fn ensure_not_running(&self) -> Result<(), AppError> {
        if (self.is_running)() {
            return Err(AppError::localized(
                "grokbuild.desktop.running",
                "Grok Build Desktop 正在运行，请先手动关闭桌面端后再重试。",
                "Grok Build Desktop is running. Please close it manually and try again.",
            ));
        }
        Ok(())
    }

    fn sorted_accounts(store: &StoreFile) -> Vec<GrokBuildDesktopAccount> {
        let mut list: Vec<GrokBuildDesktopAccount> =
            store.accounts.values().map(Into::into).collect();
        list.sort_by(|a, b| b.added_at.cmp(&a.added_at).then_with(|| a.id.cmp(&b.id)));
        list
    }

    fn refresh_existing_in_store(
        store: &mut StoreFile,
        identity: &ParsedIdentity,
        snapshot: &BTreeMap<String, String>,
    ) -> bool {
        let Some(existing) = store.accounts.get_mut(&identity.id) else {
            return false;
        };
        let changed = existing.snapshot != *snapshot
            || existing.email != identity.email
            || existing.display_name != identity.display_name
            || existing.plan != identity.plan
            || existing.sign_up_type != identity.sign_up_type;
        if changed {
            existing.email = identity.email.clone();
            existing.display_name = identity.display_name.clone();
            existing.plan = identity.plan.clone();
            existing.sign_up_type = identity.sign_up_type.clone();
            existing.snapshot = snapshot.clone();
        }
        changed
    }

    pub fn status(&self) -> Result<GrokBuildDesktopAccountStatus, AppError> {
        let _guard = self.lock.lock_recover();
        let mut store = self.load_store()?;
        let db_path = (self.db_path)();
        let mut current_account_id = None;
        let mut uncollected_login = None;

        if let Some(snapshot) = read_live_snapshot(&db_path)? {
            if let LiveSnapshotKind::Recognized(identity) = parse_identity(&snapshot) {
                if store.accounts.contains_key(&identity.id) {
                    if Self::refresh_existing_in_store(&mut store, &identity, &snapshot) {
                        self.save_store(&store)?;
                    }
                    current_account_id = Some(identity.id);
                } else {
                    uncollected_login = Some(
                        identity
                            .email
                            .clone()
                            .or(identity.display_name.clone())
                            .unwrap_or_else(|| identity.id.clone()),
                    );
                }
            }
        }

        Ok(GrokBuildDesktopAccountStatus {
            accounts: Self::sorted_accounts(&store),
            current_account_id,
            uncollected_login,
        })
    }

    pub fn live_state(&self) -> GrokBuildDesktopLiveState {
        let running = (self.is_running)();
        let _guard = self.lock.lock_recover();
        let store = self.load_store().unwrap_or_default();
        let db_path = (self.db_path)();
        let Ok(Some(snapshot)) = read_live_snapshot(&db_path) else {
            return GrokBuildDesktopLiveState {
                running,
                signed_in: false,
                recognized: false,
                imported: false,
                current_account_id: None,
                uncollected_login: None,
                plan: None,
            };
        };

        match parse_identity(&snapshot) {
            LiveSnapshotKind::SignedOut => GrokBuildDesktopLiveState {
                running,
                signed_in: false,
                recognized: false,
                imported: false,
                current_account_id: None,
                uncollected_login: None,
                plan: None,
            },
            LiveSnapshotKind::Unrecognized => GrokBuildDesktopLiveState {
                running,
                signed_in: true,
                recognized: false,
                imported: false,
                current_account_id: None,
                uncollected_login: None,
                plan: None,
            },
            LiveSnapshotKind::Recognized(identity) => {
                let imported = store.accounts.contains_key(&identity.id);
                let label = identity
                    .email
                    .clone()
                    .or(identity.display_name.clone())
                    .unwrap_or_else(|| identity.id.clone());
                GrokBuildDesktopLiveState {
                    running,
                    signed_in: true,
                    recognized: true,
                    imported,
                    current_account_id: imported.then_some(identity.id),
                    uncollected_login: (!imported).then_some(label),
                    plan: identity.plan,
                }
            }
        }
    }

    pub fn import_current(&self) -> Result<ImportOutcome, AppError> {
        let _guard = self.lock.lock_recover();
        let mut store = self.load_store()?;
        let db_path = (self.db_path)();
        let snapshot = read_live_snapshot(&db_path)?.ok_or_else(|| {
            AppError::localized(
                "grokbuild.desktop.not_signed_in",
                "Grok Build Desktop 当前未登录，请先在桌面端里登录后再收录。",
                "Grok Build Desktop is not signed in. Sign in there first, then import.",
            )
        })?;

        let identity = match parse_identity(&snapshot) {
            LiveSnapshotKind::SignedOut => {
                return Err(AppError::localized(
                    "grokbuild.desktop.not_signed_in",
                    "Grok Build Desktop 当前未登录，请先在桌面端里登录后再收录。",
                    "Grok Build Desktop is not signed in. Sign in there first, then import.",
                ));
            }
            LiveSnapshotKind::Unrecognized => {
                return Err(AppError::localized(
                    "grokbuild.desktop.unrecognized",
                    "无法识别 Grok Build Desktop 当前登录的账号信息。",
                    "Could not recognize the account currently signed in to Grok Build Desktop.",
                ));
            }
            LiveSnapshotKind::Recognized(id) => id,
        };

        let created = !store.accounts.contains_key(&identity.id);
        let added_at = store
            .accounts
            .get(&identity.id)
            .map(|a| a.added_at)
            .unwrap_or_else(|| chrono::Utc::now().timestamp());
        let data = AccountData {
            id: identity.id.clone(),
            email: identity.email,
            display_name: identity.display_name,
            plan: identity.plan,
            sign_up_type: identity.sign_up_type,
            snapshot,
            added_at,
        };
        let dto = GrokBuildDesktopAccount::from(&data);
        store.accounts.insert(identity.id, data);
        self.save_store(&store)?;

        Ok(ImportOutcome {
            account: dto,
            created,
        })
    }

    /// 预检是否需要切换桌面端账号：
    /// - 找不到目标账号 -> 返回 `account_not_found`。
    /// - 桌面端当前已经登录该目标账号 -> 返回 `Ok(false)`（即使桌面端正在运行也不阻塞）。
    /// - 需要写入 `state.vscdb` 时若桌面端正在运行 -> 返回提示手动关闭的错误，否则 `Ok(true)`。
    pub fn preflight_switch(&self, account_id: &str) -> Result<bool, AppError> {
        let _guard = self.lock.lock_recover();
        let store = self.load_store()?;
        if !store.accounts.contains_key(account_id) {
            return Err(AppError::localized(
                "grokbuild.desktop.account_not_found",
                format!("找不到 Grok Build Desktop 账号：{account_id}"),
                format!("Grok Build Desktop account not found: {account_id}"),
            ));
        }
        let db_path = (self.db_path)();
        if let Some(live_snapshot) = read_live_snapshot(&db_path)? {
            if matches!(
                parse_identity(&live_snapshot),
                LiveSnapshotKind::Recognized(identity) if identity.id == account_id
            ) {
                return Ok(false);
            }
        }
        self.ensure_not_running()?;
        Ok(true)
    }

    pub fn switch_to(&self, account_id: &str) -> Result<(), AppError> {
        let _guard = self.lock.lock_recover();

        let mut store = self.load_store()?;
        let target = store.accounts.get(account_id).cloned().ok_or_else(|| {
            AppError::localized(
                "grokbuild.desktop.account_not_found",
                format!("找不到 Grok Build Desktop 账号：{account_id}"),
                format!("Grok Build Desktop account not found: {account_id}"),
            )
        })?;

        let db_path = (self.db_path)();
        let live_snapshot = read_live_snapshot(&db_path)?;
        if let Some(live_snapshot) = live_snapshot.as_ref() {
            if let LiveSnapshotKind::Recognized(identity) = parse_identity(live_snapshot) {
                if identity.id == account_id {
                    if Self::refresh_existing_in_store(&mut store, &identity, live_snapshot) {
                        self.save_store(&store)?;
                    }
                    return Ok(());
                }
            }
        }

        self.ensure_not_running()?;

        if let Some(live_snapshot) = live_snapshot {
            match parse_identity(&live_snapshot) {
                LiveSnapshotKind::SignedOut => {}
                LiveSnapshotKind::Recognized(identity) => {
                    if store.accounts.contains_key(&identity.id) {
                        if Self::refresh_existing_in_store(&mut store, &identity, &live_snapshot) {
                            self.save_store(&store)?;
                        }
                    } else {
                        self.write_stash(&live_snapshot)?;
                    }
                }
                LiveSnapshotKind::Unrecognized => {
                    self.write_stash(&live_snapshot)?;
                }
            }
        }

        write_live_snapshot(&db_path, Some(&target.snapshot))?;
        clear_molten_account_caches(&db_path);

        let verified = read_live_snapshot(&db_path)?;
        let matches = verified.as_ref().map(parse_identity).is_some_and(
            |kind| matches!(kind, LiveSnapshotKind::Recognized(id) if id.id == account_id),
        );
        if !matches {
            return Err(AppError::localized(
                "grokbuild.desktop.switch_verify_failed",
                "写入 state.vscdb 后校验账号失败，请确认桌面端已完全退出后重试。",
                "Failed to verify account after writing state.vscdb. Make sure Grok Build Desktop is closed and retry.",
            ));
        }

        Ok(())
    }

    pub fn prepare_new_login(&self) -> Result<Option<GrokBuildDesktopAccount>, AppError> {
        let _guard = self.lock.lock_recover();
        self.ensure_not_running()?;

        let mut store = self.load_store()?;
        let db_path = (self.db_path)();
        let mut captured = None;

        if let Some(live_snapshot) = read_live_snapshot(&db_path)? {
            match parse_identity(&live_snapshot) {
                LiveSnapshotKind::SignedOut => {}
                LiveSnapshotKind::Recognized(identity) => {
                    let added_at = store
                        .accounts
                        .get(&identity.id)
                        .map(|a| a.added_at)
                        .unwrap_or_else(|| chrono::Utc::now().timestamp());
                    let data = AccountData {
                        id: identity.id.clone(),
                        email: identity.email,
                        display_name: identity.display_name,
                        plan: identity.plan,
                        sign_up_type: identity.sign_up_type,
                        snapshot: live_snapshot,
                        added_at,
                    };
                    captured = Some(GrokBuildDesktopAccount::from(&data));
                    store.accounts.insert(identity.id, data);
                    self.save_store(&store)?;
                }
                LiveSnapshotKind::Unrecognized => {
                    self.write_stash(&live_snapshot)?;
                }
            }
        }

        if db_path.is_file() {
            write_live_snapshot(&db_path, None)?;
            clear_molten_account_caches(&db_path);
        }

        Ok(captured)
    }

    pub fn remove(&self, account_id: &str) -> Result<(), AppError> {
        let _guard = self.lock.lock_recover();
        let mut store = self.load_store()?;
        store.accounts.remove(account_id);
        self.save_store(&store)
    }
}

fn desktop_account_id_for(provider: &crate::provider::Provider) -> Option<String> {
    provider
        .has_official_category()
        .then_some(provider.meta.as_ref())
        .flatten()
        .and_then(|m| m.grok_desktop_account_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 桌面端没跟上这次切换（或跟上了但要重启）时给用户看的提示：主界面弹提示，托盘多一行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DesktopSyncNotice {
    /// 前端按它选文案，见 `src/lib/grokDesktopSync.ts`
    pub code: &'static str,
    /// 失败原因；只是要重启时没有
    pub detail: Option<String>,
}

const NOTICE_RESTART_REQUIRED: &str = "restart_required";

impl DesktopSyncNotice {
    pub(crate) fn restart_only(&self) -> bool {
        self.code == NOTICE_RESTART_REQUIRED
    }
}

impl From<AppError> for DesktopSyncNotice {
    fn from(err: AppError) -> Self {
        use crate::grok_desktop_byok::{ERR_NOT_INITIALIZED, ERR_OWN_KEYS, ERR_UNSUPPORTED};
        let code = match &err {
            AppError::Localized { key, .. } => match *key {
                "grokbuild.desktop.running" => "running",
                ERR_NOT_INITIALIZED => "not_initialized",
                ERR_OWN_KEYS => "has_own_keys",
                ERR_UNSUPPORTED => "unsupported_card",
                _ => "failed",
            },
            _ => "failed",
        };
        Self {
            code,
            detail: Some(err.to_string()),
        }
    }
}

fn syncs_byok(provider: &crate::provider::Provider) -> bool {
    !provider.has_official_category()
        && provider
            .meta
            .as_ref()
            .and_then(|meta| meta.grok_desktop_sync)
            .unwrap_or(false)
}

enum ByokStep {
    /// 没打开同步的第三方卡：不碰桌面端
    Keep,
    Apply,
    Release,
}

fn byok_step(target: &crate::provider::Provider) -> ByokStep {
    if target.has_official_category() {
        ByokStep::Release
    } else if syncs_byok(target) {
        ByokStep::Apply
    } else {
        ByokStep::Keep
    }
}

/// 这张卡有没有要同步到桌面端的东西。
pub(crate) fn follows_card(target: &crate::provider::Provider) -> bool {
    syncs_byok(target) || desktop_account_id_for(target).is_some()
}

/// Grok Build 切到这张卡之后同步桌面端。CLI 已经切完，这里失败不回滚，只返回提示。
pub(crate) fn sync_after_switch(
    target: &crate::provider::Provider,
    accounts: &GrokBuildDesktopAccountManager,
) -> Option<DesktopSyncNotice> {
    let account = desktop_account_id_for(target);
    sync_desktop(target, accounts, account, byok_step(target))
}

/// 进出路由、换了路由目标之后同步桌面端。只管 Key：用户没有切换官方卡，登录账号不跟着动。
pub(crate) fn sync_after_mode_change(
    target: &crate::provider::Provider,
    accounts: &GrokBuildDesktopAccountManager,
) -> Option<DesktopSyncNotice> {
    sync_desktop(target, accounts, None, byok_step(target))
}

/// 保存了正在用的卡之后同步桌面端：只处理这次改动的部分。
pub(crate) fn sync_after_save(
    previous: &crate::provider::Provider,
    next: &crate::provider::Provider,
    accounts: &GrokBuildDesktopAccountManager,
) -> Option<DesktopSyncNotice> {
    let account = desktop_account_id_for(next)
        .filter(|id| desktop_account_id_for(previous).as_ref() != Some(id));
    let byok = match (syncs_byok(previous), syncs_byok(next)) {
        (true, true)
            if matches!(
                (
                    crate::grok_desktop_byok::from_provider(previous),
                    crate::grok_desktop_byok::from_provider(next),
                ),
                (Ok(before), Ok(after)) if before == after
            ) && wrote_key_of(next) =>
        {
            ByokStep::Keep
        }
        // 上次没写成的也走这里：重新保存一次就是重试
        (_, true) => ByokStep::Apply,
        (true, false) => ByokStep::Release,
        (false, false) => ByokStep::Keep,
    };
    sync_desktop(next, accounts, account, byok)
}

/// 桌面端里我们写的 Key 是不是这张卡的。
fn wrote_key_of(provider: &crate::provider::Provider) -> bool {
    crate::grok_desktop_byok::from_provider(provider)
        .and_then(|card| {
            crate::grok_desktop_byok::last_written(
                &card,
                &crate::grok_desktop_byok::ByokPaths::live(),
            )
        })
        .unwrap_or(false)
}

/// 保存或删除（`next` 为空）了一张没在用的卡。切到没打开同步的卡时桌面端会留着上一张卡的 Key，
/// 所以这张卡的 Key 可能还在桌面端里，要跟着换掉或收回。`current` 是正在用的卡。
pub(crate) fn sync_after_idle_card_change(
    previous: &crate::provider::Provider,
    next: Option<&crate::provider::Provider>,
    current: Option<&crate::provider::Provider>,
    accounts: &GrokBuildDesktopAccountManager,
) -> Option<DesktopSyncNotice> {
    use crate::grok_desktop_byok::from_provider;
    if !wrote_key_of(previous) {
        return None;
    }
    let held = from_provider(previous).ok()?;
    // 正在用的卡填的是同一个地址和 Key：那份算它的
    let used_by_current = current
        .filter(|card| syncs_byok(card))
        .and_then(|card| from_provider(card).ok())
        .is_some_and(|card| card.same_credentials(&held));
    if used_by_current {
        return None;
    }
    let byok = match next.filter(|next| syncs_byok(next)) {
        Some(next) if from_provider(next).is_ok_and(|next| next == held) => ByokStep::Keep,
        Some(_) => ByokStep::Apply,
        None => ByokStep::Release,
    };
    sync_desktop(next.unwrap_or(previous), accounts, None, byok)
}

fn sync_desktop(
    target: &crate::provider::Provider,
    accounts: &GrokBuildDesktopAccountManager,
    account_id: Option<String>,
    byok: ByokStep,
) -> Option<DesktopSyncNotice> {
    let account = match account_id {
        Some(id) => accounts.switch_to(&id),
        None => Ok(()),
    };
    let byok = if crate::grok_desktop::is_desktop_detected() {
        let paths = crate::grok_desktop_byok::ByokPaths::live();
        match byok {
            ByokStep::Keep => Ok(false),
            ByokStep::Apply => crate::grok_desktop_byok::from_provider(target)
                .and_then(|desired| crate::grok_desktop_byok::apply(&desired, &paths)),
            ByokStep::Release => crate::grok_desktop_byok::release(&paths),
        }
    } else {
        Ok(false)
    };
    let notice = match (account, byok) {
        (Err(err), _) | (_, Err(err)) => DesktopSyncNotice::from(err),
        (Ok(()), Ok(true)) if (accounts.is_running)() => DesktopSyncNotice {
            code: NOTICE_RESTART_REQUIRED,
            detail: None,
        },
        _ => return None,
    };
    if !notice.restart_only() {
        log::warn!(
            "Grok Build 已切换，但桌面端没有同步: {}",
            notice.detail.as_deref().unwrap_or_default()
        );
    }
    Some(notice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn create_test_db(path: &Path, entries: &[(&str, &str)]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)",
            [],
        )
        .unwrap();
        for (k, v) in entries {
            conn.execute(
                "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![k, v],
            )
            .unwrap();
        }
    }

    fn read_db_key(path: &Path, key: &str) -> Option<String> {
        let conn = Connection::open(path).unwrap();
        conn.query_row(
            "SELECT value FROM ItemTable WHERE key = ?1",
            rusqlite::params![key],
            |row| row.get::<_, rusqlite::types::Value>(0),
        )
        .ok()
        .and_then(sqlite_value_to_string)
    }

    fn account_entries<'a>(
        id: &'a str,
        email: &'a str,
        token: &'a str,
        dpop: &'a str,
    ) -> Vec<(&'a str, &'a str)> {
        vec![
            ("cursorAuth/accessToken", token),
            ("cursorAuth/refreshToken", "cursor-safe-storage:v1:refresh"),
            ("cursorAuth/dpopKey", dpop),
            ("cursorAuth/dpopJkt", "jkt-123"),
            ("cursorAuth/cachedEmail", email),
            ("cursorAuth/cachedSignUpType", "Grok"),
            ("cursorAuth/stripeMembershipType", "plus"),
            ("adminSettings.cachedAuthId", id),
            ("glass.lastSignedInAuthId", id),
        ]
    }

    #[test]
    fn import_status_switch_and_remove_preserve_tokens_and_stash() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("cc");
        let db_path = dir.path().join("Cursor/User/globalStorage/state.vscdb");
        let running = Arc::new(AtomicBool::new(false));
        let running_flag = Arc::clone(&running);
        let db_for_hook = db_path.clone();

        let mgr = GrokBuildDesktopAccountManager::with_hooks(
            data_dir.clone(),
            Box::new(move || db_for_hook.clone()),
            Box::new(move || running_flag.load(Ordering::SeqCst)),
        );

        let a_entries = account_entries(
            "grok|user_A",
            "alice@example.com",
            "cursor-safe-storage:v1:tokA",
            "{\"dpop\":\"A\"}",
        );
        create_test_db(&db_path, &a_entries);
        // Add an unrelated key that switch_to must preserve untouched
        create_test_db(&db_path, &[("unrelated.setting", "keep-me")]);

        // status() must not auto-import an unknown login
        let before = mgr.status().unwrap();
        assert!(before.accounts.is_empty());
        assert!(before.current_account_id.is_none());
        assert_eq!(
            before.uncollected_login.as_deref(),
            Some("alice@example.com")
        );

        // import_current() imports alice
        let imported_a = mgr.import_current().unwrap();
        assert!(imported_a.created);
        assert_eq!(imported_a.account.id, "grok|user_A");
        assert_eq!(imported_a.account.plan.as_deref(), Some("plus"));

        let reimported = mgr.import_current().unwrap();
        assert!(!reimported.created);

        // Overwrite DB externally with uncollected account B (with extra cachedTeam key)
        let mut b_entries = account_entries(
            "grok|user_B",
            "bob@example.com",
            "cursor-safe-storage:v1:tokB",
            "{\"dpop\":\"B\"}",
        );
        b_entries.push(("cursorAuth/cachedTeam", "team-b"));
        create_test_db(&db_path, &b_entries);

        // Switching to A while running is blocked without touching DB
        running.store(true, Ordering::SeqCst);
        let err = mgr.switch_to("grok|user_A").unwrap_err();
        assert!(err.to_string().contains("关闭") || err.to_string().contains("close"));
        assert_eq!(
            read_db_key(&db_path, "cursorAuth/cachedEmail").as_deref(),
            Some("bob@example.com")
        );
        running.store(false, Ordering::SeqCst);

        // Switch to A: stashes uncollected B, restores A's tokens & DPoP, deletes B's stale cachedTeam, keeps unrelated key
        mgr.switch_to("grok|user_A").unwrap();
        assert!(data_dir.join(STASH_FILENAME).is_file());
        assert_eq!(
            read_db_key(&db_path, "cursorAuth/accessToken").as_deref(),
            Some("cursor-safe-storage:v1:tokA")
        );
        assert_eq!(
            read_db_key(&db_path, "cursorAuth/dpopKey").as_deref(),
            Some("{\"dpop\":\"A\"}")
        );
        assert_eq!(read_db_key(&db_path, "cursorAuth/cachedTeam"), None);
        assert_eq!(
            read_db_key(&db_path, "unrelated.setting").as_deref(),
            Some("keep-me")
        );

        // prepare_new_login captures A and clears auth keys (keeps unrelated key)
        let captured = mgr.prepare_new_login().unwrap().expect("should capture A");
        assert_eq!(captured.id, "grok|user_A");
        assert_eq!(read_db_key(&db_path, "cursorAuth/accessToken"), None);
        assert_eq!(read_db_key(&db_path, "cursorAuth/cachedEmail"), None);
        assert_eq!(
            read_db_key(&db_path, "unrelated.setting").as_deref(),
            Some("keep-me")
        );
        assert!(!mgr.live_state().signed_in);

        // remove() only deletes local store copy
        mgr.remove("grok|user_A").unwrap();
        assert!(mgr.status().unwrap().accounts.is_empty());
    }

    #[test]
    fn switch_to_and_preflight_allow_same_account_while_running_and_sync_extended_keys() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("cc");
        let db_path = dir.path().join("Cursor/User/globalStorage/state.vscdb");
        let running = Arc::new(AtomicBool::new(false));
        let running_flag = Arc::clone(&running);
        let db_for_hook = db_path.clone();

        let mgr = GrokBuildDesktopAccountManager::with_hooks(
            data_dir,
            Box::new(move || db_for_hook.clone()),
            Box::new(move || running_flag.load(Ordering::SeqCst)),
        );

        let mut a_entries = account_entries(
            "grok|user_A",
            "alice@example.com",
            "cursor-safe-storage:v1:tokA",
            "{\"dpop\":\"A\"}",
        );
        a_entries.push((
            "cursor.agentsWindow.gateMirror",
            r#"{"authId":"grok|user_A"}"#,
        ));
        a_entries.push((
            "mcpService.userToolChoiceSync",
            r#"{"account":"grok|user_A"}"#,
        ));
        create_test_db(&db_path, &a_entries);
        mgr.import_current().unwrap();

        let mut b_entries = account_entries(
            "grok|user_B",
            "bob@example.com",
            "cursor-safe-storage:v1:tokB",
            "{\"dpop\":\"B\"}",
        );
        b_entries.push((
            "cursor.agentsWindow.gateMirror",
            r#"{"authId":"grok|user_B"}"#,
        ));
        b_entries.push((
            "mcpService.userToolChoiceSync",
            r#"{"account":"grok|user_B"}"#,
        ));
        create_test_db(&db_path, &b_entries);
        mgr.import_current().unwrap();

        // Already signed in as B while running: preflight returns Ok(false) and switch_to is a no-op
        running.store(true, Ordering::SeqCst);
        assert!(!mgr.preflight_switch("grok|user_B").unwrap());
        mgr.switch_to("grok|user_B").unwrap();

        // Missing account always fails preflight
        assert!(mgr.preflight_switch("grok|missing").is_err());

        // Switching to A while running fails preflight without mutating DB
        let err = mgr.preflight_switch("grok|user_A").unwrap_err();
        assert!(err.to_string().contains("关闭") || err.to_string().contains("close"));
        assert_eq!(
            read_db_key(&db_path, "cursor.agentsWindow.gateMirror").as_deref(),
            Some(r#"{"authId":"grok|user_B"}"#)
        );

        // Once stopped, preflight returns Ok(true) and switch_to restores extended auth keys
        // and clears stale molten/hosted-account.json and molten/account-plan.json caches
        let molten_dir = db_path
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("molten");
        std::fs::create_dir_all(&molten_dir).unwrap();
        let hosted_cache = molten_dir.join("hosted-account.json");
        let plan_cache = molten_dir.join("account-plan.json");
        std::fs::write(&hosted_cache, r#"{"authId":"grok|user_B"}"#).unwrap();
        std::fs::write(&plan_cache, r#"{"authId":"grok|user_B","type":"pro"}"#).unwrap();

        running.store(false, Ordering::SeqCst);
        assert!(mgr.preflight_switch("grok|user_A").unwrap());
        mgr.switch_to("grok|user_A").unwrap();
        assert!(!hosted_cache.exists());
        assert!(!plan_cache.exists());
        assert_eq!(
            read_db_key(&db_path, "cursor.agentsWindow.gateMirror").as_deref(),
            Some(r#"{"authId":"grok|user_A"}"#)
        );
        assert_eq!(
            read_db_key(&db_path, "mcpService.userToolChoiceSync").as_deref(),
            Some(r#"{"account":"grok|user_A"}"#)
        );

        // prepare_new_login clears extended auth keys too
        mgr.prepare_new_login().unwrap();
        assert_eq!(
            read_db_key(&db_path, "cursor.agentsWindow.gateMirror"),
            None
        );
        assert_eq!(read_db_key(&db_path, "mcpService.userToolChoiceSync"), None);
    }

    struct Desktop {
        _home: tempfile::TempDir,
        _env: crate::test_support::EnvVars,
        accounts: GrokBuildDesktopAccountManager,
        running: Arc<AtomicBool>,
    }

    /// 装着桌面端、启动过一次、没设过 Key 的电脑。
    fn desktop() -> Desktop {
        let home = tempfile::tempdir().unwrap();
        let env = crate::test_support::EnvVars::new()
            .remove(crate::grok_desktop::DESKTOP_USER_DATA_DIR_ENV)
            .set("CC_SWITCH_TEST_HOME", home.path());
        for (path, body) in [
            (
                crate::grok_desktop::grok_build_desktop_byok_path(),
                r#"{"openAIKey":"","useOpenAIKey":false,"secretsImported":true}"#,
            ),
            (
                crate::grok_desktop::grok_build_desktop_run_modes_path(),
                "{}",
            ),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        let running = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&running);
        let accounts = GrokBuildDesktopAccountManager::with_hooks(
            home.path().join(".cc-switch"),
            Box::new(crate::grok_desktop::desktop_state_db_path),
            Box::new(move || flag.load(Ordering::SeqCst)),
        );
        Desktop {
            _home: home,
            _env: env,
            accounts,
            running,
        }
    }

    fn card(key: &str, sync: bool) -> crate::provider::Provider {
        let mut provider = crate::provider::Provider::with_id(
            "relay".into(),
            "Relay".into(),
            serde_json::json!({ "config": format!(
                "[models]\ndefault = \"grok-4.7\"\n\n[model.\"grok-4.7\"]\nmodel = \"grok-4.7\"\nbase_url = \"https://relay.test/v1\"\nname = \"Relay\"\napi_key = \"{key}\"\napi_backend = \"responses\"\ncontext_window = 500000\n"
            )}),
            None,
        );
        provider.category = Some("custom".into());
        provider.meta = Some(crate::provider::ProviderMeta {
            grok_desktop_sync: sync.then_some(true),
            ..Default::default()
        });
        provider
    }

    fn official(account: Option<&str>) -> crate::provider::Provider {
        let mut provider = crate::provider::Provider::with_id(
            "grokbuild-official".into(),
            "Grok Official".into(),
            serde_json::json!({ "config": "" }),
            None,
        );
        provider.category = Some("official".into());
        provider.meta = Some(crate::provider::ProviderMeta {
            grok_desktop_account_id: account.map(str::to_string),
            ..Default::default()
        });
        provider
    }

    fn desktop_key() -> String {
        let raw =
            std::fs::read_to_string(crate::grok_desktop::grok_build_desktop_byok_path()).unwrap();
        let byok: Value = serde_json::from_str(&raw).unwrap();
        byok["openAIKey"].as_str().unwrap().to_string()
    }

    fn code(notice: Option<DesktopSyncNotice>) -> Option<&'static str> {
        notice.map(|notice| notice.code)
    }

    #[test]
    #[serial_test::serial]
    fn switching_touches_the_desktop_only_for_cards_that_opted_in() {
        let desktop = desktop();
        assert_eq!(
            sync_after_switch(&card("sk-off", false), &desktop.accounts),
            None
        );
        assert_eq!(desktop_key(), "");

        assert_eq!(
            sync_after_switch(&card("sk-a", true), &desktop.accounts),
            None
        );
        assert_eq!(desktop_key(), "sk-a");
        // 换到没打开同步的卡：桌面端保持原样
        assert_eq!(
            sync_after_switch(&card("sk-off", false), &desktop.accounts),
            None
        );
        assert_eq!(desktop_key(), "sk-a");

        // 开着也照写，但要告诉用户重启
        desktop.running.store(true, Ordering::SeqCst);
        assert_eq!(
            code(sync_after_switch(&card("sk-b", true), &desktop.accounts)),
            Some("restart_required")
        );
        assert_eq!(desktop_key(), "sk-b");
        // 没有要改的就不提示
        assert_eq!(
            sync_after_switch(&card("sk-b", true), &desktop.accounts),
            None
        );

        assert_eq!(
            code(sync_after_switch(&official(None), &desktop.accounts)),
            Some("restart_required")
        );
        assert_eq!(desktop_key(), "");
        assert_eq!(sync_after_switch(&official(None), &desktop.accounts), None);
    }

    #[test]
    #[serial_test::serial]
    fn failures_reach_the_user_with_their_own_code() {
        let desktop = desktop();
        let byok = crate::grok_desktop::grok_build_desktop_byok_path();

        let mut claude = card("sk-a", true);
        let config = claude.settings_config["config"].as_str().unwrap();
        claude.settings_config = serde_json::json!({
            "config": config.replace("model = \"grok-4.7\"", "model = \"claude-sonnet-5-6\"")
        });
        assert_eq!(
            code(sync_after_switch(&claude, &desktop.accounts)),
            Some("unsupported_card")
        );

        std::fs::write(&byok, r#"{"sealed":"mine"}"#).unwrap();
        assert_eq!(
            code(sync_after_switch(&card("sk-a", true), &desktop.accounts)),
            Some("has_own_keys")
        );
        std::fs::remove_file(&byok).unwrap();
        assert_eq!(
            code(sync_after_switch(&card("sk-a", true), &desktop.accounts)),
            Some("not_initialized")
        );
        std::fs::write(&byok, "{oops").unwrap();
        let failed = sync_after_switch(&card("sk-a", true), &desktop.accounts).unwrap();
        assert_eq!(failed.code, "failed");
        assert!(failed.detail.is_some());

        assert_eq!(
            code(sync_after_switch(
                &official(Some("missing")),
                &desktop.accounts
            )),
            Some("failed")
        );
    }

    #[test]
    #[serial_test::serial]
    fn saving_the_current_card_syncs_only_what_changed() {
        let desktop = desktop();
        let sync = |before: &crate::provider::Provider, after: &crate::provider::Provider| {
            code(sync_after_save(before, after, &desktop.accounts))
        };
        assert_eq!(sync(&card("sk-a", false), &card("sk-b", false)), None);
        assert_eq!(desktop_key(), "");
        assert_eq!(sync(&card("sk-a", false), &card("sk-a", true)), None);
        assert_eq!(desktop_key(), "sk-a");
        assert_eq!(sync(&card("sk-a", true), &card("sk-b", true)), None);
        assert_eq!(desktop_key(), "sk-b");

        // 只改名字之类：不碰桌面端
        let byok = crate::grok_desktop::grok_build_desktop_byok_path();
        std::fs::write(&byok, r#"{"sealed":"b64"}"#).unwrap();
        assert_eq!(sync(&card("sk-b", true), &card("sk-b", true)), None);
        assert_eq!(
            std::fs::read_to_string(&byok).unwrap(),
            r#"{"sealed":"b64"}"#
        );

        // 关掉同步：收回我们写的 Key
        assert_eq!(sync(&card("sk-b", true), &card("sk-b", false)), None);
        assert_eq!(desktop_key(), "");

        assert_eq!(
            sync(&official(None), &official(Some("missing"))),
            Some("failed")
        );
        assert_eq!(
            sync(&official(Some("missing")), &official(Some("missing"))),
            None
        );
        assert_eq!(sync(&official(Some("missing")), &official(None)), None);
    }

    #[test]
    #[serial_test::serial]
    fn saving_again_retries_a_sync_that_never_happened() {
        let desktop = desktop();
        let byok = crate::grok_desktop::grok_build_desktop_byok_path();
        let empty = std::fs::read(&byok).unwrap();
        let on = card("sk-a", true);
        std::fs::remove_file(&byok).unwrap();
        assert_eq!(
            code(sync_after_switch(&on, &desktop.accounts)),
            Some("not_initialized")
        );
        // 新窗口打开过了，卡片没有改动，重新保存就同步上
        std::fs::write(&byok, empty).unwrap();
        assert_eq!(sync_after_save(&on, &on, &desktop.accounts), None);
        assert_eq!(desktop_key(), "sk-a");
    }

    #[test]
    #[serial_test::serial]
    fn a_key_left_by_an_idle_card_follows_that_card() {
        let desktop = desktop();
        let idle = |before: &crate::provider::Provider,
                    after: Option<&crate::provider::Provider>,
                    current: &crate::provider::Provider| {
            code(sync_after_idle_card_change(
                before,
                after,
                Some(current),
                &desktop.accounts,
            ))
        };
        let (on, off) = (card("sk-a", true), card("sk-a", false));
        let plain = card("sk-other", false);
        let put = || {
            sync_after_switch(&on, &desktop.accounts);
            sync_after_switch(&plain, &desktop.accounts);
            assert_eq!(desktop_key(), "sk-a");
        };

        // 关掉同步、删掉这张卡：收回
        put();
        assert_eq!(idle(&on, Some(&off), &plain), None);
        assert_eq!(desktop_key(), "");
        put();
        assert_eq!(idle(&on, None, &plain), None);
        assert_eq!(desktop_key(), "");
        // 换了 Key：跟着换
        put();
        assert_eq!(idle(&on, Some(&card("sk-new", true)), &plain), None);
        assert_eq!(desktop_key(), "sk-new");
        // 桌面端里不是这张卡的 Key：不碰
        assert_eq!(idle(&on, Some(&off), &plain), None);
        assert_eq!(idle(&on, None, &plain), None);
        assert_eq!(desktop_key(), "sk-new");
        // 正在用的卡填的是同一个 Key：不能收走
        put();
        assert_eq!(idle(&on, Some(&off), &on), None);
        assert_eq!(idle(&on, None, &on), None);
        assert_eq!(desktop_key(), "sk-a");
    }

    #[test]
    #[serial_test::serial]
    fn mode_changes_move_the_key_but_never_the_login() {
        let desktop = desktop();
        assert_eq!(
            sync_after_mode_change(&card("sk-a", true), &desktop.accounts),
            None
        );
        assert_eq!(desktop_key(), "sk-a");
        // 退出路由回到官方卡：收回 Key；绑定的账号（这里不存在，去切就会报错）不动
        assert_eq!(
            sync_after_mode_change(&official(Some("missing")), &desktop.accounts),
            None
        );
        assert_eq!(desktop_key(), "");
    }

    #[test]
    #[serial_test::serial]
    fn nothing_is_created_when_the_desktop_is_not_installed() {
        let home = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvVars::new()
            .remove(crate::grok_desktop::DESKTOP_USER_DATA_DIR_ENV)
            .set("CC_SWITCH_TEST_HOME", home.path());
        let accounts = GrokBuildDesktopAccountManager::with_hooks(
            home.path().join(".cc-switch"),
            Box::new(crate::grok_desktop::desktop_state_db_path),
            Box::new(|| false),
        );
        assert_eq!(sync_after_switch(&card("sk-a", true), &accounts), None);
        assert!(!crate::grok_desktop::grok_build_desktop_dir().exists());
    }
}
