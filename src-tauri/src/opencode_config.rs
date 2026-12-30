use crate::config::atomic_write;
use crate::error::AppError;
use crate::jsonc_document::JsoncDocument;
use crate::provider::OpenCodeConfigFormat;
use crate::settings::get_override_dir;
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const STANDARD_OMO_PLUGIN_PREFIXES: [&str; 2] = ["oh-my-openagent", "oh-my-opencode"];
const SLIM_OMO_PLUGIN_PREFIXES: [&str; 1] = ["oh-my-opencode-slim"];
pub const OPENCODE_GO_PROVIDER_ID: &str = "opencode-go";
pub const OPENCODE_GO_DEFAULT_BASE_URL: &str = "https://opencode.ai/inference/go/openai/v1";
pub(crate) const OPENCODE_INTEGRATION_ID: &str = "opencode";
#[cfg(windows)]
const WINDOWS_DESKTOP_EXES: &[&str] = &["opencode-desktop.exe", "OpenCode.exe"];
#[cfg(any(windows, test))]
pub(crate) const WINDOWS_DESKTOP_DIRS: &[&str] = &["ai.opencode.desktop", "@opencode-aidesktop"];
pub(crate) fn opencode_config_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn read_config_contents(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    match std::fs::read(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(AppError::io(path, err)),
    }
}

fn matches_plugin_prefix(plugin_name: &str, prefix: &str) -> bool {
    plugin_name == prefix
        || plugin_name
            .strip_prefix(prefix)
            .map(|suffix| suffix.starts_with('@'))
            .unwrap_or(false)
}

fn matches_any_plugin_prefix(plugin_name: &str, prefixes: &[&str]) -> bool {
    prefixes
        .iter()
        .any(|prefix| matches_plugin_prefix(plugin_name, prefix))
}

fn canonicalize_plugin_name(plugin_name: &str) -> String {
    if let Some(suffix) = plugin_name.strip_prefix("oh-my-opencode") {
        if suffix.is_empty() || suffix.starts_with('@') {
            return format!("oh-my-openagent{suffix}");
        }
    }
    plugin_name.to_string()
}

pub fn get_opencode_dir() -> PathBuf {
    if let Some(override_dir) = get_override_dir(&crate::app_config::AppType::OpenCode) {
        return override_dir;
    }

    crate::config::get_home_dir()
        .join(".config")
        .join("opencode")
}

pub fn get_opencode_config_path() -> Result<PathBuf, AppError> {
    resolve_config_path(&get_opencode_dir())
}

fn resolve_config_path(dir: &Path) -> Result<PathBuf, AppError> {
    for name in ["opencode.jsonc", "opencode.json"] {
        let path = dir.join(name);
        if path.try_exists().map_err(|e| AppError::io(&path, e))? {
            return Ok(path);
        }
    }
    Ok(dir.join("opencode.json"))
}

/// 获取 OpenCode SQLite 数据库路径
/// 优先级: OPENCODE_DB 环境变量 > XDG_DATA_HOME > ~/.local/share/opencode
pub fn get_opencode_db_path() -> PathBuf {
    // 支持 OPENCODE_DB 环境变量覆盖（忽略空字符串）
    if let Ok(custom_path) = std::env::var("OPENCODE_DB") {
        if !custom_path.is_empty() {
            let path = PathBuf::from(&custom_path);
            if path.is_absolute() {
                return path;
            }
            // 相对路径基于数据目录
            return get_opencode_data_dir().join(path);
        }
    }

    get_opencode_data_dir().join("opencode.db")
}

fn get_opencode_data_dir() -> PathBuf {
    // 尊重 XDG_DATA_HOME（按 XDG 规范，空字符串视为未设置）
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            return PathBuf::from(xdg_data).join("opencode");
        }
    }

    // OpenCode 使用 xdg-basedir，不遵守 macOS/Windows 平台约定，
    // 所有平台默认都落在 ~/.local/share/opencode
    crate::config::get_home_dir()
        .join(".local")
        .join("share")
        .join("opencode")
}

/// 获取 OpenCode v1 凭据文件路径 (`~/.local/share/opencode/auth.json`)
pub fn get_opencode_auth_path() -> PathBuf {
    get_opencode_data_dir().join("auth.json")
}

/// 获取 OpenCode 状态目录 (`$XDG_STATE_HOME/opencode` 或 `~/.local/state/opencode`)
pub fn get_opencode_state_dir() -> PathBuf {
    if let Ok(xdg_state) = std::env::var("XDG_STATE_HOME") {
        if !xdg_state.is_empty() {
            return PathBuf::from(xdg_state).join("opencode");
        }
    }

    crate::config::get_home_dir()
        .join(".local")
        .join("state")
        .join("opencode")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeGoCredential {
    pub api_key: String,
    pub integration_id: &'static str,
    pub credential_id: Option<String>,
}

/// 解析 OpenCode 配置中的 `{env:VAR_NAME}` 环境变量引用，供用量/额度查询使用。
///
/// - `{env:NAME}` → 读取当前进程环境变量 `NAME`（未设置或为空时返回空串，以便回退原生凭据库）。
/// - `{file:...}` → 安全边界：绝不按任意供应商配置路径读取本地文件外发到 HTTP 请求头，返回空串。
/// - 其余字面量原样返回。
pub fn resolve_usage_api_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(var_name) = trimmed
        .strip_prefix("{env:")
        .and_then(|rest| rest.strip_suffix('}'))
    {
        let var_name = var_name.trim();
        if var_name.is_empty() {
            return String::new();
        }
        return std::env::var(var_name)
            .ok()
            .map(|v| v.trim().to_string())
            .unwrap_or_default();
    }
    if trimmed.starts_with("{file:") && trimmed.ends_with('}') {
        return String::new();
    }
    trimmed.to_string()
}

pub(crate) fn open_opencode_db_readonly(
    path: &Path,
) -> Result<Option<rusqlite::Connection>, AppError> {
    if !path.try_exists().map_err(|e| AppError::io(path, e))? {
        return Ok(None);
    }
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = rusqlite::Connection::open_with_flags(path, flags)
        .map_err(|e| AppError::Database(format!("打开 OpenCode 数据库失败: {e}")))?;
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(|e| AppError::Database(format!("设置 OpenCode 数据库超时失败: {e}")))?;
    Ok(Some(conn))
}

pub(crate) fn open_opencode_db_readwrite(
    path: &Path,
) -> Result<Option<rusqlite::Connection>, AppError> {
    if !path.try_exists().map_err(|e| AppError::io(path, e))? {
        return Ok(None);
    }
    let conn = rusqlite::Connection::open(path)
        .map_err(|e| AppError::Database(format!("打开 OpenCode 数据库失败: {e}")))?;
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(|e| AppError::Database(format!("设置 OpenCode 数据库超时失败: {e}")))?;
    Ok(Some(conn))
}

pub(crate) fn sqlite_table_exists(
    conn: &rusqlite::Connection,
    table: &str,
) -> Result<bool, AppError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
    .map_err(|e| AppError::Database(format!("查询 OpenCode 表 {table} 失败: {e}")))
}

/// OpenCode 1.x（v1.17.4+，含当前 npm `latest` v1.19.6）已在 `opencode.db` 中建了未启用的
/// `credential` 表，但 1.x 运行时仅读写 `auth.json`；只有 2.x（含 `session_v2` 表）才真正使用 SQLite 凭据库。
pub(crate) fn has_v2_credential_store(conn: &rusqlite::Connection) -> Result<bool, AppError> {
    Ok(sqlite_table_exists(conn, "session_v2")? && sqlite_table_exists(conn, "credential")?)
}

pub(crate) fn sqlite_column_exists(
    conn: &rusqlite::Connection,
    table: &str,
    column: &str,
) -> Result<bool, AppError> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| AppError::Database(format!("检查 OpenCode 表 {table} 结构失败: {e}")))?;
    let mut rows = stmt
        .query([])
        .map_err(|e| AppError::Database(format!("读取 OpenCode 表 {table} 结构失败: {e}")))?;
    while let Some(row) = rows
        .next()
        .map_err(|e| AppError::Database(format!("遍历 OpenCode 表 {table} 结构失败: {e}")))?
    {
        let name: String = row
            .get(1)
            .map_err(|e| AppError::Database(format!("读取 OpenCode 列名失败: {e}")))?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_api_key_credential_value(value: &Value) -> bool {
    value
        .as_object()
        .and_then(|obj| obj.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|t| matches!(t, "key" | "api"))
}

fn extract_api_key_from_credential_value(value: &Value) -> Option<String> {
    if !is_api_key_credential_value(value) {
        return None;
    }
    value
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn is_opencode_go_model_ref(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|s| s.starts_with("opencode-go/"))
}

fn config_has_opencode_go_trace(config: &Value) -> bool {
    if is_opencode_go_model_ref(config.get("model"))
        || is_opencode_go_model_ref(config.get("small_model"))
    {
        return true;
    }
    for section in ["agent", "command"] {
        if let Some(map) = config.get(section).and_then(Value::as_object) {
            if map
                .values()
                .any(|entry| is_opencode_go_model_ref(entry.get("model")))
            {
                return true;
            }
        }
    }
    false
}

fn model_pref_has_opencode_go_trace(pref: &Value) -> bool {
    for section in ["recent", "favorite"] {
        if let Some(items) = pref.get(section).and_then(Value::as_array) {
            if items.iter().any(|item| {
                item.get("providerID").and_then(Value::as_str) == Some(OPENCODE_GO_PROVIDER_ID)
            }) {
                return true;
            }
        }
    }
    if let Some(variants) = pref.get("variant").and_then(Value::as_object) {
        if variants.keys().any(|key| key.starts_with("opencode-go/")) {
            return true;
        }
    }
    false
}

fn has_local_opencode_go_trace(conn: &rusqlite::Connection) -> bool {
    // 1. opencode.json / opencode.jsonc 中的默认/agent/command 模型引用
    if let Ok(config_path) = get_opencode_config_path() {
        if config_path.try_exists().unwrap_or(false) {
            if let Ok(config) = read_opencode_config_from_path(&config_path) {
                if config_has_opencode_go_trace(&config) {
                    return true;
                }
            }
        }
    }

    // 2. <state>/model.json 中的 recent / favorite / variant 痕迹
    let model_pref_path = get_opencode_state_dir().join("model.json");
    if let Ok(contents) = std::fs::read_to_string(&model_pref_path) {
        let trimmed = contents.trim_start_matches('\u{feff}');
        if let Ok(pref) = serde_json::from_str::<Value>(trimmed) {
            if model_pref_has_opencode_go_trace(&pref) {
                return true;
            }
        }
    }

    // 3. opencode.db 历史会话消息中的 providerID 痕迹
    for table in ["session_message", "message"] {
        if !sqlite_table_exists(conn, table).unwrap_or(false) {
            continue;
        }
        let sql = format!(
            "SELECT EXISTS(
                SELECT 1 FROM {table}
                WHERE data LIKE '%opencode-go%'
                  AND json_valid(data)
                  AND (
                      json_extract(data, '$.model.providerID') = 'opencode-go'
                      OR json_extract(data, '$.providerID') = 'opencode-go'
                  )
                LIMIT 1
            )"
        );
        if conn
            .query_row(&sql, [], |row| row.get::<_, bool>(0))
            .unwrap_or(false)
        {
            return true;
        }
    }

    false
}

fn active_credential_row(
    conn: &rusqlite::Connection,
    integration_id: &str,
) -> Result<Option<(String, Value)>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, value FROM credential \
             WHERE integration_id = ?1 \
             ORDER BY active DESC, time_created DESC, id DESC \
             LIMIT 1",
        )
        .map_err(|e| AppError::Database(format!("查询 OpenCode 凭据失败: {e}")))?;
    let mut rows = stmt
        .query([integration_id])
        .map_err(|e| AppError::Database(format!("读取 OpenCode 凭据失败: {e}")))?;
    let Some(row) = rows
        .next()
        .map_err(|e| AppError::Database(format!("遍历 OpenCode 凭据失败: {e}")))?
    else {
        return Ok(None);
    };
    let id: String = row
        .get(0)
        .map_err(|e| AppError::Database(format!("读取 OpenCode 凭据 ID 失败: {e}")))?;
    let raw_value: String = row
        .get(1)
        .map_err(|e| AppError::Database(format!("读取 OpenCode 凭据内容失败: {e}")))?;
    let parsed = match serde_json::from_str::<Value>(&raw_value) {
        Ok(val) => val,
        Err(e) => {
            log::warn!("Invalid JSON in OpenCode credential '{id}': {e}");
            return Ok(None);
        }
    };
    Ok(Some((id, parsed)))
}

fn active_key_for_integration(
    conn: &rusqlite::Connection,
    integration_id: &'static str,
) -> Result<Option<OpenCodeGoCredential>, AppError> {
    let Some((row_id, value)) = active_credential_row(conn, integration_id)? else {
        return Ok(None);
    };
    Ok(
        extract_api_key_from_credential_value(&value).map(|api_key| OpenCodeGoCredential {
            api_key,
            integration_id,
            credential_id: Some(row_id),
        }),
    )
}

pub(crate) fn read_opencode_auth_json(path: &Path) -> Result<Option<Map<String, Value>>, AppError> {
    let Some(contents) = read_config_contents(path)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&contents).map_err(|e| {
        AppError::Config(format!(
            "Invalid UTF-8 in OpenCode auth file {}: {e}",
            path.display()
        ))
    })?;
    let value: Value = serde_json::from_str(text).map_err(|e| {
        AppError::Config(format!(
            "Invalid JSON in OpenCode auth file {}: {e}",
            path.display()
        ))
    })?;
    match value {
        Value::Object(map) => Ok(Some(map)),
        _ => Err(AppError::Config(format!(
            "OpenCode auth file {} root must be a JSON object",
            path.display()
        ))),
    }
}

/// 只读读取 OpenCode 原生凭据库中的 OpenCode Go API Key。
///
/// - V2 (`opencode.db` 同时含 `session_v2` 与 `credential` 表) 为权威源，不会回退到遗留 `auth.json`。
/// - 1.x（即使 `opencode.db` 中已有未启用的 `credential` 表）仍以 `auth.json` 为权威源。
/// - 仅返回当前生效且类型为 `key` / `api` 的凭据，跳过 `oauth` / `external`。
/// - `integration_id = "opencode"` 的 API Key 仅在已绑定 (`integration_hint == Some("opencode")`)
///   或本机存在 `opencode-go` 模型使用痕迹时才识别为 OpenCode Go。
pub fn read_opencode_go_credential_with_hint(
    integration_hint: Option<&str>,
) -> Result<Option<OpenCodeGoCredential>, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(opencode_config_lock());

    let db_path = get_opencode_db_path();
    if let Some(conn) = open_opencode_db_readonly(&db_path)? {
        if has_v2_credential_store(&conn)? {
            if integration_hint == Some(OPENCODE_INTEGRATION_ID) {
                if let Some(cred) = active_key_for_integration(&conn, OPENCODE_INTEGRATION_ID)? {
                    return Ok(Some(cred));
                }
                return active_key_for_integration(&conn, OPENCODE_GO_PROVIDER_ID);
            }
            if let Some(cred) = active_key_for_integration(&conn, OPENCODE_GO_PROVIDER_ID)? {
                return Ok(Some(cred));
            }
            if let Some(cred) = active_key_for_integration(&conn, OPENCODE_INTEGRATION_ID)? {
                if has_local_opencode_go_trace(&conn) {
                    return Ok(Some(cred));
                }
            }
            return Ok(None);
        }
    }

    let auth_path = get_opencode_auth_path();
    let map = match read_opencode_auth_json(&auth_path) {
        Ok(Some(map)) => map,
        Ok(None) => return Ok(None),
        Err(e) => {
            log::warn!("Ignoring unreadable OpenCode auth.json during discovery: {e}");
            return Ok(None);
        }
    };
    for (key, value) in &map {
        if key.trim_end_matches('/') == OPENCODE_GO_PROVIDER_ID {
            if let Some(api_key) = extract_api_key_from_credential_value(value) {
                return Ok(Some(OpenCodeGoCredential {
                    api_key,
                    integration_id: OPENCODE_GO_PROVIDER_ID,
                    credential_id: None,
                }));
            }
        }
    }
    Ok(None)
}

fn credential_key_row_by_id(
    conn: &rusqlite::Connection,
    integration_id: &str,
    credential_id: &str,
) -> Result<Option<(String, Value)>, AppError> {
    let mut stmt = conn
        .prepare("SELECT id, value FROM credential WHERE id = ?1 AND integration_id = ?2 LIMIT 1")
        .map_err(|e| AppError::Database(format!("查询指定 OpenCode 凭据失败: {e}")))?;
    let mut rows = stmt
        .query([credential_id, integration_id])
        .map_err(|e| AppError::Database(format!("读取指定 OpenCode 凭据失败: {e}")))?;
    let Some(row) = rows
        .next()
        .map_err(|e| AppError::Database(format!("遍历指定 OpenCode 凭据失败: {e}")))?
    else {
        return Ok(None);
    };
    let id: String = row
        .get(0)
        .map_err(|e| AppError::Database(format!("读取 OpenCode 凭据 ID 失败: {e}")))?;
    let raw_value: String = row
        .get(1)
        .map_err(|e| AppError::Database(format!("读取 OpenCode 凭据内容失败: {e}")))?;
    let Ok(parsed) = serde_json::from_str::<Value>(&raw_value) else {
        return Ok(None);
    };
    Ok(is_api_key_credential_value(&parsed).then_some((id, parsed)))
}

fn upsert_sqlite_key_credential(
    tx: &rusqlite::Transaction<'_>,
    integration_id: &'static str,
    api_key: &str,
    has_time_updated: bool,
    now_ms: i64,
    active_row: Option<(String, Value)>,
) -> Result<String, AppError> {
    tx.execute(
        "UPDATE credential SET active = 0 WHERE integration_id = ?1",
        [integration_id],
    )
    .map_err(|e| AppError::Database(format!("更新 OpenCode 凭据激活状态失败: {e}")))?;

    if let Some((row_id, mut existing_value)) = active_row {
        if let Some(obj) = existing_value.as_object_mut() {
            obj.insert("type".to_string(), Value::String("key".to_string()));
            obj.insert("key".to_string(), Value::String(api_key.to_string()));
        } else {
            existing_value = json!({ "type": "key", "key": api_key });
        }
        let encoded = serde_json::to_string(&existing_value)
            .map_err(|e| AppError::JsonSerialize { source: e })?;
        if has_time_updated {
            tx.execute(
                "UPDATE credential SET value = ?1, active = 1, time_updated = ?2 WHERE id = ?3",
                rusqlite::params![encoded, now_ms, row_id],
            )
            .map_err(|e| AppError::Database(format!("更新 OpenCode 凭据失败: {e}")))?;
        } else {
            tx.execute(
                "UPDATE credential SET value = ?1, active = 1 WHERE id = ?2",
                rusqlite::params![encoded, row_id],
            )
            .map_err(|e| AppError::Database(format!("更新 OpenCode 凭据失败: {e}")))?;
        }
        Ok(row_id)
    } else {
        let id = format!("cred_ccswitch_{}", uuid::Uuid::new_v4().simple());
        let encoded = serde_json::to_string(&json!({ "type": "key", "key": api_key }))
            .map_err(|e| AppError::JsonSerialize { source: e })?;
        if has_time_updated {
            tx.execute(
                "INSERT INTO credential (id, integration_id, label, value, active, time_created, time_updated) \
                 VALUES (?1, ?2, 'API key', ?3, 1, ?4, ?4)",
                rusqlite::params![id, integration_id, encoded, now_ms],
            )
            .map_err(|e| AppError::Database(format!("写入 OpenCode 凭据失败: {e}")))?;
        } else {
            tx.execute(
                "INSERT INTO credential (id, integration_id, label, value, active, time_created) \
                 VALUES (?1, ?2, 'API key', ?3, 1, ?4)",
                rusqlite::params![id, integration_id, encoded, now_ms],
            )
            .map_err(|e| AppError::Database(format!("写入 OpenCode 凭据失败: {e}")))?;
        }
        Ok(id)
    }
}

/// 将 OpenCode Go API Key 写回 OpenCode 原生凭据库（V2 `opencode.db` 或 V1 `auth.json`）。
/// 返回实际写入的 `integration_id` 与 `credential_id`（不会覆盖已激活的 `oauth` 凭据）。
pub fn set_opencode_go_credential(
    integration_hint: Option<&str>,
    credential_id_hint: Option<&str>,
    api_key: &str,
) -> Result<OpenCodeGoCredential, AppError> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err(AppError::localized(
            "provider.opencode.api_key_required",
            "OpenCode Go 需要填写 API Key",
            "OpenCode Go requires an API key",
        ));
    }

    let _guard = crate::sync_utils::lock_file_operation(opencode_config_lock());

    let db_path = get_opencode_db_path();
    if let Some(conn) = open_opencode_db_readwrite(&db_path)? {
        if has_v2_credential_store(&conn)? {
            let preferred = if integration_hint == Some(OPENCODE_INTEGRATION_ID) {
                OPENCODE_INTEGRATION_ID
            } else {
                OPENCODE_GO_PROVIDER_ID
            };
            let has_time_updated = sqlite_column_exists(&conn, "credential", "time_updated")?;
            let now_ms = chrono::Utc::now().timestamp_millis();
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| AppError::Database(format!("开启 OpenCode 数据库事务失败: {e}")))?;

            let target_row_by_id = if let Some(cid) = credential_id_hint.filter(|s| !s.is_empty()) {
                credential_key_row_by_id(&tx, preferred, cid)?
            } else {
                None
            };

            let (target, written_id) = if let Some(exact_row) = target_row_by_id {
                let id = upsert_sqlite_key_credential(
                    &tx,
                    preferred,
                    api_key,
                    has_time_updated,
                    now_ms,
                    Some(exact_row),
                )?;
                (preferred, id)
            } else {
                match active_credential_row(&tx, preferred)? {
                    Some((row_id, value))
                        if extract_api_key_from_credential_value(&value).as_deref()
                            == Some(api_key) =>
                    {
                        let id = upsert_sqlite_key_credential(
                            &tx,
                            preferred,
                            api_key,
                            has_time_updated,
                            now_ms,
                            Some((row_id, value)),
                        )?;
                        (preferred, id)
                    }
                    Some((_, value))
                        if preferred == OPENCODE_INTEGRATION_ID
                            && !is_api_key_credential_value(&value) =>
                    {
                        let fallback_row = active_credential_row(&tx, OPENCODE_GO_PROVIDER_ID)?
                            .filter(|(_, val)| {
                                extract_api_key_from_credential_value(val).as_deref()
                                    == Some(api_key)
                            });
                        let id = upsert_sqlite_key_credential(
                            &tx,
                            OPENCODE_GO_PROVIDER_ID,
                            api_key,
                            has_time_updated,
                            now_ms,
                            fallback_row,
                        )?;
                        (OPENCODE_GO_PROVIDER_ID, id)
                    }
                    _ => {
                        let id = upsert_sqlite_key_credential(
                            &tx,
                            preferred,
                            api_key,
                            has_time_updated,
                            now_ms,
                            None,
                        )?;
                        (preferred, id)
                    }
                }
            };

            tx.commit()
                .map_err(|e| AppError::Database(format!("提交 OpenCode 凭据写入失败: {e}")))?;
            return Ok(OpenCodeGoCredential {
                api_key: api_key.to_string(),
                integration_id: target,
                credential_id: Some(written_id),
            });
        }
    }

    let auth_path = get_opencode_auth_path();
    let mut map = read_opencode_auth_json(&auth_path)?.unwrap_or_default();
    let mut preserved_metadata: Option<Value> = None;
    let stale_keys: Vec<String> = map
        .keys()
        .filter(|k| k.trim_end_matches('/') == OPENCODE_GO_PROVIDER_ID)
        .cloned()
        .collect();
    for key in stale_keys {
        if let Some(entry) = map.remove(&key) {
            if key == OPENCODE_GO_PROVIDER_ID || preserved_metadata.is_none() {
                if let Some(meta) = entry.get("metadata").filter(|v| v.is_object()) {
                    preserved_metadata = Some(meta.clone());
                }
            }
        }
    }
    let mut entry = json!({
        "type": "api",
        "key": api_key,
    });
    if let Some(meta) = preserved_metadata {
        entry["metadata"] = meta;
    }
    map.insert(OPENCODE_GO_PROVIDER_ID.to_string(), entry);
    crate::config::write_json_file_private(&auth_path, &Value::Object(map))?;
    Ok(OpenCodeGoCredential {
        api_key: api_key.to_string(),
        integration_id: OPENCODE_GO_PROVIDER_ID,
        credential_id: None,
    })
}

fn delete_sqlite_key_credentials(
    tx: &rusqlite::Transaction<'_>,
    integration_id: &str,
    credential_id_hint: Option<&str>,
    literal_key: Option<&str>,
) -> Result<bool, AppError> {
    let key_rows: Vec<(String, Value, bool)> = {
        let mut stmt = tx
            .prepare(
                "SELECT id, value, COALESCE(active, 0) FROM credential WHERE integration_id = ?1",
            )
            .map_err(|e| AppError::Database(format!("查询待删除 OpenCode 凭据失败: {e}")))?;
        let mut rows = stmt
            .query([integration_id])
            .map_err(|e| AppError::Database(format!("读取待删除 OpenCode 凭据失败: {e}")))?;
        let mut items = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| AppError::Database(format!("遍历待删除 OpenCode 凭据失败: {e}")))?
        {
            let id: String = row
                .get(0)
                .map_err(|e| AppError::Database(format!("读取凭据 ID 失败: {e}")))?;
            let raw_value: String = row
                .get(1)
                .map_err(|e| AppError::Database(format!("读取凭据值失败: {e}")))?;
            let active = row.get::<_, i64>(2).unwrap_or(0) != 0;
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw_value) {
                if is_api_key_credential_value(&parsed) {
                    items.push((id, parsed, active));
                }
            }
        }
        items
    };

    let ids_to_delete: Vec<String> = if let Some(cid) = credential_id_hint.filter(|s| !s.is_empty())
    {
        if key_rows.iter().any(|(id, _, _)| id == cid) {
            vec![cid.to_string()]
        } else if let Some(key) = literal_key {
            key_rows
                .iter()
                .filter(|(_, val, active)| {
                    *active && extract_api_key_from_credential_value(val).as_deref() == Some(key)
                })
                .map(|(id, _, _)| id.clone())
                .collect()
        } else {
            Vec::new()
        }
    } else if let Some(key) = literal_key {
        let exact_matches: Vec<String> = key_rows
            .iter()
            .filter(|(_, val, _)| {
                extract_api_key_from_credential_value(val).as_deref() == Some(key)
            })
            .map(|(id, _, _)| id.clone())
            .collect();
        if exact_matches.len() > 1 {
            let active_matches: Vec<String> = key_rows
                .iter()
                .filter(|(_, val, active)| {
                    *active && extract_api_key_from_credential_value(val).as_deref() == Some(key)
                })
                .map(|(id, _, _)| id.clone())
                .collect();
            if !active_matches.is_empty() {
                active_matches
            } else {
                Vec::new()
            }
        } else {
            exact_matches
        }
    } else if key_rows.len() == 1 {
        vec![key_rows[0].0.clone()]
    } else {
        Vec::new()
    };

    let mut deleted_any = false;
    for id in ids_to_delete {
        tx.execute("DELETE FROM credential WHERE id = ?1", [id])
            .map_err(|e| AppError::Database(format!("删除 OpenCode 凭据失败: {e}")))?;
        deleted_any = true;
    }

    if deleted_any {
        let has_active: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM credential WHERE integration_id = ?1 AND COALESCE(active, 0) = 1)",
                [integration_id],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(format!("检查 OpenCode 激活凭据失败: {e}")))?;
        if !has_active {
            let next_id: Option<String> = tx
                .query_row(
                    "SELECT id FROM credential WHERE integration_id = ?1 \
                     ORDER BY time_created DESC, id DESC LIMIT 1",
                    [integration_id],
                    |row| row.get(0),
                )
                .ok();
            if let Some(next_id) = next_id {
                tx.execute("UPDATE credential SET active = 1 WHERE id = ?1", [next_id])
                    .map_err(|e| {
                        AppError::Database(format!("恢复 OpenCode 凭据激活状态失败: {e}"))
                    })?;
            }
        }
    }

    Ok(deleted_any)
}

/// 从 OpenCode 原生凭据库精确移除 OpenCode Go 的 API Key 凭据（不会触碰备用 Key 或 `oauth` / `external` 行）。
pub fn remove_opencode_go_credential(
    integration_hint: Option<&str>,
    credential_id_hint: Option<&str>,
    api_key_hint: Option<&str>,
) -> Result<bool, AppError> {
    let literal_key = api_key_hint.map(str::trim).filter(|s| {
        !s.is_empty() && !s.starts_with("{env:") && !s.starts_with("{file:") && !s.starts_with('$')
    });
    let _guard = crate::sync_utils::lock_file_operation(opencode_config_lock());

    let db_path = get_opencode_db_path();
    if let Some(conn) = open_opencode_db_readwrite(&db_path)? {
        if has_v2_credential_store(&conn)? {
            let has_trace = has_local_opencode_go_trace(&conn);
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| AppError::Database(format!("开启 OpenCode 数据库事务失败: {e}")))?;
            let deleted = match integration_hint {
                Some(OPENCODE_INTEGRATION_ID) => delete_sqlite_key_credentials(
                    &tx,
                    OPENCODE_INTEGRATION_ID,
                    credential_id_hint,
                    literal_key,
                )?,
                Some(OPENCODE_GO_PROVIDER_ID) => delete_sqlite_key_credentials(
                    &tx,
                    OPENCODE_GO_PROVIDER_ID,
                    credential_id_hint,
                    literal_key,
                )?,
                _ => {
                    let mut d = delete_sqlite_key_credentials(
                        &tx,
                        OPENCODE_GO_PROVIDER_ID,
                        credential_id_hint,
                        literal_key,
                    )?;
                    if !d && has_trace {
                        d = delete_sqlite_key_credentials(
                            &tx,
                            OPENCODE_INTEGRATION_ID,
                            credential_id_hint,
                            literal_key,
                        )?;
                    }
                    d
                }
            };
            tx.commit()
                .map_err(|e| AppError::Database(format!("提交 OpenCode 凭据删除失败: {e}")))?;
            return Ok(deleted);
        }
    }

    let auth_path = get_opencode_auth_path();
    let Some(mut map) = read_opencode_auth_json(&auth_path)? else {
        return Ok(false);
    };
    let to_remove: Vec<String> = map
        .iter()
        .filter(|(k, v)| {
            if k.trim_end_matches('/') != OPENCODE_GO_PROVIDER_ID || !is_api_key_credential_value(v)
            {
                return false;
            }
            match literal_key {
                Some(key) => extract_api_key_from_credential_value(v).as_deref() == Some(key),
                None => true,
            }
        })
        .map(|(k, _)| k.clone())
        .collect();
    if to_remove.is_empty() {
        return Ok(false);
    }
    for key in to_remove {
        map.remove(&key);
    }
    crate::config::write_json_file_private(&auth_path, &Value::Object(map))?;
    Ok(true)
}

struct OpenCodeDocument {
    path: PathBuf,
    previous_contents: Option<Vec<u8>>,
    document: JsoncDocument,
}

impl OpenCodeDocument {
    fn load(path: &Path) -> Result<Self, AppError> {
        let previous_contents = read_config_contents(path)?;
        let source = match &previous_contents {
            Some(contents) => std::str::from_utf8(contents).map_err(|e| {
                AppError::Config(format!(
                    "Invalid UTF-8 in OpenCode config {}: {e}",
                    path.display()
                ))
            })?,
            None => "{\n  \"$schema\": \"https://opencode.ai/config.json\"\n}\n",
        };
        let document = JsoncDocument::parse(source).map_err(|e| {
            AppError::Config(format!("Invalid OpenCode config {}: {e}", path.display()))
        })?;
        Ok(Self {
            path: path.to_path_buf(),
            previous_contents,
            document,
        })
    }

    // The caller holds opencode_config_lock from path selection through commit.
    fn save(self) -> Result<(), AppError> {
        let source = self.document.validated_source()?;
        if read_config_contents(&self.path)? != self.previous_contents {
            return Err(AppError::Config(format!(
                "OpenCode config changed on disk. Please reload and try again: {}",
                self.path.display()
            )));
        }
        if self.previous_contents.as_deref() != Some(source.as_bytes()) {
            atomic_write(&self.path, source.as_bytes())?;
        }
        Ok(())
    }
}

pub(crate) fn read_opencode_config_from_path(path: &Path) -> Result<Value, AppError> {
    Ok(OpenCodeDocument::load(path)?.document.value().clone())
}

pub fn read_opencode_config() -> Result<Value, AppError> {
    read_opencode_config_from_path(&get_opencode_config_path()?)
}

fn edit_config(
    resolve_path: impl FnOnce() -> Result<PathBuf, AppError>,
    edit: impl FnOnce(&mut Value),
) -> Result<bool, AppError> {
    try_edit_config(resolve_path, |config| {
        edit(config);
        Ok(())
    })
}

/// Like `edit_config`, but the edit may reject the change; nothing is written then.
fn try_edit_config(
    resolve_path: impl FnOnce() -> Result<PathBuf, AppError>,
    edit: impl FnOnce(&mut Value) -> Result<(), AppError>,
) -> Result<bool, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(opencode_config_lock());
    let path = resolve_path()?;
    let mut document = OpenCodeDocument::load(&path)?;
    let mut desired = document.document.value().clone();
    edit(&mut desired)?;
    if !document.document.apply(&desired)? {
        return Ok(false);
    }
    document.save()?;
    Ok(true)
}

pub fn get_providers() -> Result<Map<String, Value>, AppError> {
    Ok(get_providers_with_format()?
        .into_iter()
        .map(|(id, (value, _))| (id, value))
        .collect())
}

/// Preserve the declaration's format alongside its JSON, including package-less
/// built-in overrides. Do not recursively mix legacy and native entries.
pub fn get_providers_with_format(
) -> Result<IndexMap<String, (Value, OpenCodeConfigFormat)>, AppError> {
    let mut config = read_opencode_config()?;
    let mut take = |key| match config.get_mut(key).map(Value::take) {
        Some(Value::Object(providers)) => providers,
        _ => Map::new(),
    };
    let (legacy, native) = (take("provider"), take("providers"));
    let mut providers: IndexMap<_, _> = legacy
        .into_iter()
        .map(|(id, value)| (id, (value, OpenCodeConfigFormat::V1)))
        .collect();
    for (id, value) in native {
        match native_provider_problem(&value) {
            None => {
                providers.insert(id, (value, OpenCodeConfigFormat::V2));
            }
            Some(path) => {
                let field = if path.is_empty() { "<root>" } else { &path };
                log::warn!(
                    "Invalid native OpenCode provider '{id}' at {field}, leaving its source untouched"
                );
            }
        }
    }
    Ok(providers)
}

/// Validate known native fields before giving V2 precedence over V1. Keep the
/// original JSON (including unknown extensions) rather than projecting it into
/// a partial type. Constraints follow OpenCode v2.0.12, commit 2670273ff17d:
/// packages/schema/src/config/provider.ts, model.ts and provider.ts.
pub fn is_native_provider(value: &Value) -> bool {
    native_provider_problem(value).is_none()
}

/// The dotted path of the first known field that does not match the native
/// schema; an empty path means the declaration is not an object. Like OpenCode,
/// which decodes with `onExcessProperty: "ignore"`, treat V1-only keys such as
/// `npm` and `options` as unknown extensions rather than as a format mismatch.
pub fn native_provider_problem(value: &Value) -> Option<String> {
    let Some(obj) = value.as_object() else {
        return Some(String::new());
    };
    if let Some(key) = first_invalid_field(
        obj,
        &[
            ("name", Value::is_string),
            ("package", Value::is_string),
            ("canonical", Value::is_string),
            ("env", native_string_array),
            ("settings", native_provider_settings),
            ("headers", native_headers),
            ("body", Value::is_object),
        ],
    ) {
        return Some(key.to_string());
    }
    match obj.get("models") {
        None => None,
        Some(Value::Object(models)) => models.iter().find_map(|(id, model)| {
            native_model_problem(model).map(|key| match key {
                "" => format!("models.{id}"),
                key => format!("models.{id}.{key}"),
            })
        }),
        Some(_) => Some("models".to_string()),
    }
}

type NativeFieldCheck<'a> = (&'a str, fn(&Value) -> bool);

/// Optional means absent, not null. Unknown keys remain untouched at every level.
fn first_invalid_field<'a>(
    obj: &Map<String, Value>,
    fields: &[NativeFieldCheck<'a>],
) -> Option<&'a str> {
    fields
        .iter()
        .find(|(key, check)| obj.get(*key).is_some_and(|value| !check(value)))
        .map(|(key, _)| *key)
}

fn native_fields_valid(value: &Value, fields: &[NativeFieldCheck<'_>]) -> bool {
    value
        .as_object()
        .is_some_and(|obj| first_invalid_field(obj, fields).is_none())
}

fn native_string_array(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|values| values.iter().all(Value::is_string))
}

fn native_finite(value: &Value) -> bool {
    value.as_f64().is_some_and(f64::is_finite)
}

fn native_integer(value: &Value) -> bool {
    // Effect Schema.Int uses JavaScript's safe integer range, including 1.0.
    value
        .as_f64()
        .is_some_and(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0)
}

fn native_compaction(value: &Value) -> bool {
    value.as_object().is_some_and(|obj| {
        matches!(
            obj.get("type").and_then(Value::as_str),
            Some("summary" | "native")
        )
    })
}

fn native_provider_settings(value: &Value) -> bool {
    native_fields_valid(
        value,
        &[
            ("timeout", |v| v == &Value::Bool(false) || native_finite(v)),
            ("chunkTimeout", native_finite),
            ("compaction", native_compaction),
            ("transport", |v| {
                matches!(v.as_str(), Some("http" | "websocket"))
            }),
        ],
    )
}

fn native_headers(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|headers| headers.values().all(Value::is_string))
}

// Model/variant settings only constrain compaction; timeout and transport here
// are package-specific extensions, unlike provider settings.
fn native_model_settings(value: &Value) -> bool {
    native_fields_valid(value, &[("compaction", native_compaction)])
}

fn native_model_overlays(value: &Value) -> bool {
    native_fields_valid(
        value,
        &[
            ("settings", native_model_settings),
            ("headers", native_headers),
            ("body", Value::is_object),
        ],
    )
}

/// The first invalid field of a model; an empty name means it is not an object.
fn native_model_problem(value: &Value) -> Option<&'static str> {
    let Some(obj) = value.as_object() else {
        return Some("");
    };
    first_invalid_field(
        obj,
        &[
            ("modelID", Value::is_string),
            ("family", Value::is_string),
            ("name", Value::is_string),
            ("package", Value::is_string),
            ("disabled", Value::is_boolean),
            ("settings", native_model_settings),
            ("headers", native_headers),
            ("body", Value::is_object),
            ("compatibility", native_compatibility),
            ("capabilities", |v| {
                v.as_object().is_some_and(|obj| {
                    obj.get("tools").is_some_and(Value::is_boolean)
                        && obj.get("input").is_some_and(native_string_array)
                        && obj.get("output").is_some_and(native_string_array)
                })
            }),
            ("variants", |v| {
                v.as_array().is_some_and(|variants| {
                    variants.iter().all(|variant| {
                        variant.get("id").is_some_and(Value::is_string)
                            && native_model_overlays(variant)
                    })
                })
            }),
            ("cost", |v| match v.as_array() {
                Some(costs) => costs.iter().all(native_cost),
                None => native_cost(v),
            }),
            ("limit", |v| {
                native_fields_valid(
                    v,
                    &[
                        ("context", native_integer),
                        ("input", native_integer),
                        ("output", native_integer),
                    ],
                )
            }),
        ],
    )
}

fn native_compatibility(value: &Value) -> bool {
    native_fields_valid(
        value,
        &[
            ("reasoningField", Value::is_string),
            ("requireReasoning", Value::is_boolean),
            ("maxTokensField", |v| {
                matches!(v.as_str(), Some("max_completion_tokens" | "max_tokens"))
            }),
            ("requireFinishReason", Value::is_boolean),
            ("requireAssistantAfterTool", Value::is_boolean),
            ("supportsPromptCacheKey", Value::is_boolean),
        ],
    )
}

fn native_cost(value: &Value) -> bool {
    value.get("input").is_some_and(native_finite)
        && value.get("output").is_some_and(native_finite)
        && native_fields_valid(
            value,
            &[
                ("tier", |v| {
                    v.as_object().is_some_and(|obj| {
                        obj.get("type").and_then(Value::as_str) == Some("context")
                            && obj.get("size").is_some_and(native_integer)
                    })
                }),
                ("cache", |v| {
                    native_fields_valid(v, &[("read", native_finite), ("write", native_finite)])
                }),
            ],
        )
}

// Keys only a V1 declaration has, and keys only a native one has. Mirrored by
// isNativeOpencodeConfig in src/components/providers/forms/helpers/opencodeFormUtils.ts.
const LEGACY_ONLY_KEYS: [&str; 3] = ["npm", "options", "api"];
const NATIVE_ONLY_KEYS: [&str; 5] = ["package", "settings", "headers", "body", "canonical"];

/// Infer the format of a declaration whose source is unknown. Unlike validation,
/// V1-only keys decide here: a native declaration would not normally carry them.
pub fn provider_format(
    value: &Value,
    source: Option<OpenCodeConfigFormat>,
) -> OpenCodeConfigFormat {
    source.unwrap_or_else(|| {
        let has_any = |keys: &[&str]| keys.iter().any(|key| value.get(*key).is_some());
        if !has_any(&LEGACY_ONLY_KEYS) && has_any(&NATIVE_ONLY_KEYS) {
            OpenCodeConfigFormat::V2
        } else {
            OpenCodeConfigFormat::V1
        }
    })
}

/// The declaration to write for a stored provider, and its format. Settings are
/// normally the declaration itself but may hold a full config (older copies or a
/// pasted file); pick from it as the reader does, preferring a valid native entry.
pub fn provider_fragment<'a>(
    id: &str,
    settings: &'a Value,
    source: Option<OpenCodeConfigFormat>,
) -> Result<(&'a Value, OpenCodeConfigFormat), AppError> {
    let Some(obj) = settings.as_object().filter(|obj| {
        ["$schema", "provider", "providers"]
            .iter()
            .any(|key| obj.contains_key(*key))
    }) else {
        return Ok((settings, provider_format(settings, source)));
    };
    log::warn!(
        "OpenCode provider '{id}' has full config structure in settings_config, attempting to extract fragment"
    );
    let native = obj.get("providers").and_then(|providers| providers.get(id));
    let legacy = obj.get("provider").and_then(|providers| providers.get(id));
    match (native, legacy) {
        (Some(native), legacy) if legacy.is_none() || is_native_provider(native) => {
            Ok((native, OpenCodeConfigFormat::V2))
        }
        (_, Some(legacy)) => Ok((legacy, OpenCodeConfigFormat::V1)),
        _ if obj.contains_key("provider") || obj.contains_key("providers") => {
            Err(AppError::localized(
                "provider.opencode.fragment_missing",
                format!("OpenCode 配置中没有供应商「{id}」"),
                format!("OpenCode config does not contain provider '{id}'"),
            ))
        }
        _ => Ok((settings, provider_format(settings, source))),
    }
}

/// Reject a native declaration OpenCode would skip, naming the offending field.
pub fn validate_native_provider(id: &str, value: &Value) -> Result<(), AppError> {
    match native_provider_problem(value) {
        None => Ok(()),
        Some(path) if path.is_empty() => Err(AppError::localized(
            "provider.opencode.native_not_object",
            format!("OpenCode 原生供应商「{id}」必须是 JSON 对象"),
            format!("Native OpenCode provider '{id}' must be a JSON object"),
        )),
        Some(path) => Err(AppError::localized(
            "provider.opencode.native_invalid_field",
            format!("OpenCode 原生供应商「{id}」的字段 {path} 不符合 OpenCode V2 配置格式"),
            format!("Native OpenCode provider '{id}' has an invalid field: {path}"),
        )),
    }
}

/// Test convenience: writes with the format inferred from the content alone.
#[cfg(test)]
pub fn set_provider(id: &str, config: Value) -> Result<(), AppError> {
    let format = provider_format(&config, None);
    set_provider_with_format(id, config, format)
}

pub fn set_provider_with_format(
    id: &str,
    mut config: Value,
    format: OpenCodeConfigFormat,
) -> Result<(), AppError> {
    // Explicit blank display names must fall back to the model ID in both
    // formats. Leave missing/non-string names and unrelated fields untouched.
    if let Some(models) = config.get_mut("models").and_then(Value::as_object_mut) {
        for (model_id, model) in models {
            if let Some(name) = model.get_mut("name") {
                if name.as_str().is_some_and(|name| name.trim().is_empty()) {
                    *name = Value::String(model_id.clone());
                }
            }
        }
    }

    try_edit_config(get_opencode_config_path, |full_config| {
        let key = match format {
            OpenCodeConfigFormat::V1 => {
                if full_config
                    .get("providers")
                    .and_then(|providers| providers.get(id))
                    .is_some_and(is_native_provider)
                {
                    return Err(AppError::localized(
                        "provider.opencode.native_shadows_legacy",
                        format!("OpenCode 配置中已有原生 V2 格式的供应商「{id}」，请重新导入供应商后再编辑"),
                        format!(
                            "OpenCode provider '{id}' has a native V2 declaration. Reload providers before editing it."
                        ),
                    ));
                }
                "provider"
            }
            OpenCodeConfigFormat::V2 => {
                validate_native_provider(id, &config)?;
                "providers"
            }
        };

        // 判空要连「存在但不是对象」一起算：否则写入会静默失效——界面显示添加成功而
        // 文件里没有。provider 段是 cc-switch 的投影区，归一化不会碰用户自有的
        // model / theme 等顶层配置；providers 是原生声明，格式有误时拒绝而不是清空。
        match full_config.get(key) {
            Some(Value::Object(_)) => {}
            Some(_) if format == OpenCodeConfigFormat::V2 => {
                return Err(AppError::localized(
                    "provider.opencode.providers_not_object",
                    "OpenCode 配置中的 providers 必须是 JSON 对象",
                    "OpenCode providers must be a JSON object",
                ));
            }
            Some(_) => {
                log::warn!("OpenCode 的供应商配置格式有误，将清空原有供应商配置，再保存当前供应商");
                full_config[key] = json!({});
            }
            None => full_config[key] = json!({}),
        }
        full_config[key][id] = config;
        Ok(())
    })
    .map(|_| ())
}

pub fn remove_provider(id: &str) -> Result<(), AppError> {
    edit_config(get_opencode_config_path, |config| {
        let removed_legacy = config
            .get_mut("provider")
            .and_then(Value::as_object_mut)
            .is_some_and(|providers| providers.remove(id).is_some());
        // A valid native declaration shadowed the legacy one; remove both so the
        // older one cannot resurface. An invalid one never took effect: leave it.
        if let Some(providers) = config.get_mut("providers").and_then(Value::as_object_mut) {
            if !removed_legacy || providers.get(id).is_some_and(is_native_provider) {
                providers.remove(id);
            }
        }
    })
    .map(|_| ())
}

/// Top-level `model` (`"<provider>/<model>"`): the model OpenCode starts with.
pub fn get_default_model() -> Result<Option<String>, AppError> {
    Ok(read_opencode_config()?
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string))
}

/// Only rewrites the top-level `model`; `small_model` and everything else stay as is.
pub fn set_default_model(model: &str) -> Result<(), AppError> {
    let model = model.trim();
    if !model
        .split_once('/')
        .is_some_and(|(provider, id)| !provider.is_empty() && !id.is_empty())
    {
        return Err(AppError::InvalidInput(format!(
            "OpenCode model must be \"<provider>/<model>\": {model}"
        )));
    }
    edit_config(get_opencode_config_path, |config| {
        config["model"] = json!(model);
    })
    .map(|_| ())
}

/// OpenCode v2 keys reserved inside `mcp`: `servers` holds native declarations and
/// `timeout` the shared defaults, unless the value is itself a legacy server entry.
fn is_mcp_reserved_key(key: &str, value: &Value) -> bool {
    (key == "servers" || key == "timeout")
        && !value
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t == "local" || t == "remote")
}

/// Native v2 servers live in `mcp.servers.<name>`; v2 still loads flat legacy
/// `mcp.<name>` entries, with the native one winning on the same name.
fn native_mcp_servers(config: &Value) -> Option<&Map<String, Value>> {
    let servers = config.get("mcp")?.get("servers")?;
    if is_mcp_reserved_key("servers", servers) {
        servers.as_object()
    } else {
        None
    }
}

pub fn get_mcp_servers() -> Result<Map<String, Value>, AppError> {
    let config = read_opencode_config()?;
    let mut servers: Map<String, Value> = config
        .get("mcp")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(key, value)| !is_mcp_reserved_key(key, value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if let Some(native) = native_mcp_servers(&config) {
        servers.extend(native.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    Ok(servers)
}

/// Writes into `mcp.servers` when the file already uses the v2 layout, otherwise
/// as a flat `mcp.<id>` entry, which both v1 and v2 load.
pub fn set_mcp_server(id: &str, config: Value) -> Result<(), AppError> {
    edit_config(get_opencode_config_path, |full_config| {
        if native_mcp_servers(full_config).is_some() {
            let mcp = &mut full_config["mcp"];
            // A flat entry of the same name would be shadowed and flagged as a conflict.
            if !mcp.get(id).is_some_and(|v| is_mcp_reserved_key(id, v)) {
                if let Some(mcp) = mcp.as_object_mut() {
                    mcp.remove(id);
                }
            }
            let mut config = config;
            // v2 has `disabled` instead of v1's `enabled`; an enabled server needs neither.
            if let Some(obj) = config.as_object_mut() {
                if obj.get("enabled") == Some(&Value::Bool(true)) {
                    obj.remove("enabled");
                }
            }
            mcp["servers"][id] = config;
            return;
        }
        if !full_config.get("mcp").is_some_and(Value::is_object) {
            if full_config.get("mcp").is_some() {
                log::warn!(
                    "OpenCode 的 MCP 服务配置格式有误，将清空原有 MCP 服务配置，再保存当前服务"
                );
            }
            full_config["mcp"] = json!({});
        }
        full_config["mcp"][id] = config;
    })
    .map(|_| ())
}

/// Removes the server from both layouts so a shadowed entry cannot resurface.
pub fn remove_mcp_server(id: &str) -> Result<(), AppError> {
    edit_config(get_opencode_config_path, |config| {
        let Some(mcp) = config.get_mut("mcp").and_then(Value::as_object_mut) else {
            return;
        };
        if let Some(servers) = mcp
            .get_mut("servers")
            .filter(|v| is_mcp_reserved_key("servers", v))
            .and_then(Value::as_object_mut)
        {
            servers.remove(id);
        }
        if !mcp.get(id).is_some_and(|v| is_mcp_reserved_key(id, v)) {
            mcp.remove(id);
        }
    })
    .map(|_| ())
}

pub fn add_plugin(plugin_name: &str) -> Result<(), AppError> {
    edit_config(get_opencode_config_path, |config| {
        insert_plugin(config, plugin_name)
    })
    .map(|_| ())
}

fn insert_plugin(config: &mut Value, plugin_name: &str) {
    let normalized = canonicalize_plugin_name(plugin_name);
    let target_is_omo = matches_any_plugin_prefix(&normalized, &STANDARD_OMO_PLUGIN_PREFIXES)
        || matches_any_plugin_prefix(&normalized, &SLIM_OMO_PLUGIN_PREFIXES);
    if let Some(plugins) = config.get_mut("plugin").and_then(Value::as_array_mut) {
        let mut found = false;
        plugins.retain(|value| {
            let Some(name) = value.as_str() else {
                return true;
            };
            if name == normalized {
                let keep = !found;
                found = true;
                return keep;
            }
            // Standard OMO and OMO Slim remain mutually exclusive.
            !(target_is_omo
                && (matches_any_plugin_prefix(name, &STANDARD_OMO_PLUGIN_PREFIXES)
                    || matches_any_plugin_prefix(name, &SLIM_OMO_PLUGIN_PREFIXES)))
        });
        if !found {
            plugins.push(Value::String(normalized));
        }
    } else {
        config["plugin"] = json!([normalized]);
    }
}

pub fn remove_plugins_by_prefixes(prefixes: &[&str]) -> Result<bool, AppError> {
    edit_config(get_opencode_config_path, |config| {
        remove_plugins(config, prefixes)
    })
}

fn remove_plugins(config: &mut Value, prefixes: &[&str]) {
    if let Some(plugins) = config.get_mut("plugin").and_then(Value::as_array_mut) {
        let previous_len = plugins.len();
        plugins.retain(|value| {
            value
                .as_str()
                .is_none_or(|name| !matches_any_plugin_prefix(name, prefixes))
        });
        if plugins.len() != previous_len && plugins.is_empty() {
            config
                .as_object_mut()
                .expect("validated object root")
                .remove("plugin");
        }
    }
}

fn read_sidecar_version_file(dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(dir.join("opencode-cli.version")).ok()?;
    crate::desktop_app::sanitize_version(&raw)
}

/// `<prefix>/bin/{opencode,opencode-desktop}` 是不是桌面版主程序。
///
/// 官方 CLI 也叫 `opencode`，可以和桌面版装在同一前缀（Arch 的 `opencode` 与 AUR 的
/// `opencode-desktop-bin`），所以桌面版的文件在场不算数，以启动项实际运行的程序为准；
/// 没有启动项或看不出它运行什么时才按附带文件判断。
#[cfg(any(target_os = "linux", test))]
fn is_linux_desktop_gui_in_prefix(path: &Path, file_name: &str, prefix: &Path) -> bool {
    let entry = prefix.join("share/applications/ai.opencode.desktop.desktop");
    if let Some(program) = desktop_entry_exec_program(&entry) {
        let program = Path::new(&program);
        if program.is_absolute() {
            return program == path
                || std::fs::canonicalize(program)
                    .ok()
                    .zip(std::fs::canonicalize(path).ok())
                    .is_some_and(|(program, path)| program == path);
        }
        // 其余写法（如 `sh -c …`）看不出真正的程序，落到下面按附带文件判断
        if let Some(name @ ("opencode" | "opencode-desktop")) = program.to_str() {
            return name == file_name;
        }
    }
    if file_name == "opencode" && prefix.join("bin/opencode-desktop").is_file() {
        return false;
    }
    prefix.join("share/opencode/opencode-cli").is_file()
        || prefix.join("share/opencode/apparmor-profile").is_file()
}

#[cfg(any(target_os = "linux", test))]
fn is_linux_desktop_gui_at(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some(parent) = path.parent() else {
        return false;
    };
    if matches!(file_name, "opencode" | "opencode-desktop")
        && parent.file_name().and_then(|name| name.to_str()) == Some("bin")
    {
        if let Some(prefix) = parent.parent() {
            if is_linux_desktop_gui_in_prefix(path, file_name, prefix) {
                return true;
            }
        }
    }
    matches!(file_name, "ai.opencode" | "opencode-desktop" | "opencode")
        && parent.join("resources/app.asar").is_file()
        && !crate::desktop_app::is_vscode_ide(parent)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_linux_desktop_gui_binary(path: &Path) -> bool {
    if is_linux_desktop_gui_at(path) {
        return true;
    }
    std::fs::canonicalize(path)
        .ok()
        .is_some_and(|real| is_linux_desktop_gui_at(&real))
}

#[cfg(any(target_os = "linux", test))]
fn read_package_json_version(parent: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(parent.join("resources/app/package.json")).ok()?;
    let json: Value = serde_json::from_str(&raw).ok()?;
    json.get("version")
        .and_then(Value::as_str)
        .and_then(crate::desktop_app::sanitize_version)
}

#[cfg(any(target_os = "linux", test))]
fn linux_desktop_version_for_gui(gui_path: &Path) -> Option<String> {
    let real = std::fs::canonicalize(gui_path).unwrap_or_else(|_| gui_path.to_path_buf());
    for candidate in [gui_path, real.as_path()] {
        let Some(parent) = candidate.parent() else {
            continue;
        };
        if candidate
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| matches!(name, "opencode" | "opencode-desktop"))
            && parent.file_name().and_then(|name| name.to_str()) == Some("bin")
        {
            if let Some(version) = parent
                .parent()
                .and_then(|prefix| read_sidecar_version_file(&prefix.join("share/opencode")))
            {
                return Some(version);
            }
        }
        if let Some(version) = read_sidecar_version_file(&parent.join("resources"))
            .or_else(|| read_sidecar_version_file(parent))
            .or_else(|| read_package_json_version(parent))
        {
            return Some(version);
        }
    }
    None
}

#[cfg(any(target_os = "linux", test))]
fn desktop_entry_exec_program(desktop_file: &Path) -> Option<String> {
    let content = std::fs::read_to_string(desktop_file).ok()?;
    let mut in_desktop_entry = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_desktop_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some(exec_value) = trimmed.strip_prefix("Exec=") else {
            continue;
        };
        let mut exec = exec_value.trim();
        for code in ["%u", "%U", "%f", "%F"] {
            exec = exec.trim_end().strip_suffix(code).unwrap_or(exec);
        }
        let mut exec = exec.trim();
        // AppImage 管理工具常写成 `env NAME=value /path/App.AppImage`
        if let Some(rest) = ["env ", "/usr/bin/env "]
            .iter()
            .find_map(|env| exec.strip_prefix(env))
        {
            exec = rest.trim_start();
            while let Some((head, rest)) = exec.split_once(char::is_whitespace) {
                if head.starts_with(['"', '/']) || !head.contains('=') {
                    break;
                }
                exec = rest.trim_start();
            }
        }
        let target = if let Some(rest) = exec.strip_prefix('"') {
            rest.split_once('"').map(|(head, _)| head)?
        } else {
            exec.split_whitespace().next()?
        };
        return (!target.is_empty()).then(|| target.to_string());
    }
    None
}

#[cfg(any(target_os = "linux", test))]
fn desktop_entry_exec_target(desktop_file: &Path) -> Option<PathBuf> {
    desktop_entry_exec_program(desktop_file)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

#[cfg(any(target_os = "linux", test))]
fn detect_linux_desktop(
    bin_candidates: &[PathBuf],
    legacy_candidates: &[PathBuf],
    desktop_entries: &[PathBuf],
) -> Option<crate::desktop_app::DetectedApp> {
    for bin in bin_candidates {
        if bin.is_file() && is_linux_desktop_gui_binary(bin) {
            return Some((bin.clone(), linux_desktop_version_for_gui(bin)));
        }
    }
    for bin in legacy_candidates {
        if bin.is_file() && is_linux_desktop_gui_binary(bin) {
            return Some((bin.clone(), linux_desktop_version_for_gui(bin)));
        }
    }
    for entry in desktop_entries {
        let Some(target) = desktop_entry_exec_target(entry) else {
            continue;
        };
        let is_appimage = target
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("appimage"));
        if target.is_file() && (is_appimage || is_linux_desktop_gui_binary(&target)) {
            let version = linux_desktop_version_for_gui(&target);
            return Some((target, version));
        }
    }
    None
}

#[cfg(any(windows, test))]
fn is_windows_opencode_desktop_exe(exe: &Path) -> bool {
    if exe
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("opencode-desktop.exe"))
    {
        return true;
    }
    let Some(parent) = exe.parent() else {
        return false;
    };
    parent.join("resources/app.asar").is_file()
        || parent.join("opencode-cli.exe").is_file()
        || parent.join("resources/opencode-cli.exe").is_file()
        || parent.join("opencode-desktop.dll").is_file()
        || parent.join("WebView2Loader.dll").is_file()
}

/// 找 Windows 上的桌面版主程序；卸载注册表里同名的 winget 独立 CLI 不算。
#[cfg(windows)]
pub(crate) fn detect_windows_desktop() -> Option<crate::desktop_app::DetectedApp> {
    crate::desktop_app::detect_windows_candidates_matching(
        "OpenCode",
        WINDOWS_DESKTOP_EXES,
        WINDOWS_DESKTOP_DIRS,
        is_windows_opencode_desktop_exe,
    )
}

/// 探测当前平台上的 OpenCode Desktop 安装位置与版本（仅查本机，不联网）。
fn detect_current_platform_desktop() -> Option<crate::desktop_app::DetectedApp> {
    #[cfg(windows)]
    {
        let (exe, version) = detect_windows_desktop()?;
        let version = version.or_else(|| {
            let dir = exe.parent()?;
            read_sidecar_version_file(dir)
                .or_else(|| read_sidecar_version_file(&dir.join("resources")))
        });
        Some((exe, version))
    }
    #[cfg(target_os = "macos")]
    {
        let (bundle, version) = crate::desktop_app::detect("OpenCode", "")?;
        let version =
            version.or_else(|| read_sidecar_version_file(&bundle.join("Contents/Resources")));
        Some((bundle, version))
    }
    #[cfg(target_os = "linux")]
    {
        let home = crate::config::get_home_dir();
        let bin_candidates = [
            PathBuf::from("/usr/bin/opencode"),
            PathBuf::from("/usr/local/bin/opencode"),
            home.join(".local/bin/opencode"),
            // AUR 的桌面版把主程序改名，给官方 CLI 让出 /usr/bin/opencode
            PathBuf::from("/usr/bin/opencode-desktop"),
        ];
        let legacy_candidates = [
            PathBuf::from("/opt/OpenCode/ai.opencode"),
            PathBuf::from("/opt/OpenCode/opencode-desktop"),
            PathBuf::from("/opt/OpenCode/opencode"),
        ];
        let mut desktop_entries = vec![PathBuf::from(
            "/usr/share/applications/ai.opencode.desktop.desktop",
        )];
        if let Some(xdg_data) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty())
        {
            desktop_entries
                .push(PathBuf::from(xdg_data).join("applications/ai.opencode.desktop.desktop"));
        }
        let default_user_entry = home.join(".local/share/applications/ai.opencode.desktop.desktop");
        if !desktop_entries.contains(&default_user_entry) {
            desktop_entries.push(default_user_entry);
        }
        detect_linux_desktop(&bin_candidates, &legacy_candidates, &desktop_entries)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// OpenCode 桌面应用的本机安装状态（仅本机检测，不联网）。
pub fn desktop_status() -> crate::desktop_app::DesktopAppStatus {
    crate::desktop_app::DesktopAppStatus::from_detected(detect_current_platform_desktop())
}

#[cfg(test)]
mod tests {
    #[test]
    #[serial_test::serial]
    fn config_edits_recover_after_poison() {
        if !crate::sync_utils::in_isolated_process(
            "opencode_config::tests::config_edits_recover_after_poison",
        ) {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.json");
        std::fs::write(&path, r#"{"model":"original"}"#).unwrap();
        assert!(std::panic::catch_unwind(|| {
            let _ = super::edit_config(
                || Ok(path.clone()),
                |value| {
                    value["model"] = serde_json::json!("unfinished");
                    panic!("config edit interrupted");
                },
            );
        })
        .is_err());
        assert_eq!(
            super::read_opencode_config_from_path(&path).unwrap()["model"],
            "original"
        );
        super::edit_config(
            || Ok(path.clone()),
            |value| {
                value["model"] = serde_json::json!("recovered");
            },
        )
        .expect("write after panic");
        assert_eq!(
            super::read_opencode_config_from_path(&path).unwrap()["model"],
            "recovered"
        );
        assert!(!super::opencode_config_lock().is_poisoned());
    }
    use super::*;
    use crate::test_support::EnvVars;

    /// Restores the previous settings before the previous home comes back.
    struct TestHomeGuard {
        settings: crate::settings::AppSettings,
        _env: EnvVars,
    }
    impl TestHomeGuard {
        fn set(home: &std::path::Path) -> Self {
            let env = EnvVars::new().set("CC_SWITCH_TEST_HOME", home);
            let guard = Self {
                settings: crate::settings::get_settings(),
                _env: env,
            };
            crate::settings::update_settings(Default::default()).unwrap();
            // A cached directory override must never redirect test writes outside the fixture.
            assert_eq!(get_opencode_dir(), home.join(".config").join("opencode"));
            guard
        }
    }
    impl Drop for TestHomeGuard {
        fn drop(&mut self) {
            crate::settings::update_settings(self.settings.clone()).unwrap();
        }
    }

    fn write_config(home: &std::path::Path, content: &str) {
        let dir = home.join(".config").join("opencode");
        std::fs::create_dir_all(&dir).expect("create config dir");
        std::fs::write(dir.join("opencode.json"), content).expect("write config");
    }

    #[test]
    #[serial_test::serial]
    fn native_providers_take_precedence_independently_of_key_order() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let legacy = r#""provider":{"shared":{"npm":"@ai-sdk/anthropic"},"legacy":{"npm":"@ai-sdk/openai"}}"#;
        let native = r#""providers":{"shared":{"settings":{"baseURL":"https://native.example"}},"builtin":{"models":{"alias":{"modelID":"upstream"}}}}"#;
        for text in [
            format!("{{{legacy},{native}}}"),
            format!("{{{native},{legacy}}}"),
        ] {
            write_config(temp.path(), &text);
            let providers = get_providers_with_format().unwrap();
            assert_eq!(providers.len(), 3);
            assert_eq!(providers["legacy"].1, OpenCodeConfigFormat::V1);
            assert_eq!(providers["builtin"].1, OpenCodeConfigFormat::V2);
            assert_eq!(
                providers["shared"].0,
                json!({"settings":{"baseURL":"https://native.example"}})
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn native_provider_write_and_remove_preserve_other_declarations() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let original = json!({
            "model": "shared/model",
            "provider": {"shared": {"npm": "@ai-sdk/anthropic"}, "legacy": {"npm": "@ai-sdk/openai"}},
            "providers": {"shared": {}, "builtin": {"body": {"metadata": {"keep": true}}}},
            "mcp": {"servers": {"example": {"type": "remote", "url": "https://mcp.example"}}},
            "plugins": [{"package": "example", "options": {"keep": true}}]
        });
        write_config(temp.path(), &original.to_string());
        let native = json!({"models": {"model": {"variants": [
            {"id": "low", "settings": {"reasoningEffort": "low"}},
            {"id": "high", "body": {"reasoning": {"effort": "high"}}}
        ]}}});
        set_provider_with_format("shared", native.clone(), OpenCodeConfigFormat::V2).unwrap();
        let mut expected = original;
        expected["providers"]["shared"] = native;
        assert_eq!(read_opencode_config().unwrap(), expected);

        let before = std::fs::read(get_opencode_config_path().unwrap()).unwrap();
        assert!(set_provider("shared", json!({"npm": "@ai-sdk/anthropic"})).is_err());
        assert!(set_provider_with_format(
            "shared",
            json!({"settings": []}),
            OpenCodeConfigFormat::V2
        )
        .is_err());
        assert_eq!(
            std::fs::read(get_opencode_config_path().unwrap()).unwrap(),
            before
        );

        remove_provider("shared").unwrap();
        expected["providers"]
            .as_object_mut()
            .unwrap()
            .remove("shared");
        expected["provider"]
            .as_object_mut()
            .unwrap()
            .remove("shared");
        assert_eq!(read_opencode_config().unwrap(), expected);
        assert!(!get_providers().unwrap().contains_key("shared"));
    }

    #[test]
    #[serial_test::serial]
    fn malformed_native_provider_does_not_hide_legacy_or_rewrite_source() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let original = r#"{
            "provider": {"shared": {"npm": "@ai-sdk/openai"}},
            "providers": {"shared": {"package": false}, "valid": {}}
        }"#;
        write_config(temp.path(), original);
        let providers = get_providers_with_format().unwrap();
        assert_eq!(providers["shared"].1, OpenCodeConfigFormat::V1);
        assert_eq!(providers["valid"].1, OpenCodeConfigFormat::V2);
        assert_eq!(
            std::fs::read_to_string(get_opencode_config_path().unwrap()).unwrap(),
            original
        );
        let updated = json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "fake-new"}});
        set_provider_with_format("shared", updated.clone(), OpenCodeConfigFormat::V1).unwrap();
        let mut expected: Value = serde_json::from_str(original).unwrap();
        expected["provider"]["shared"] = updated;
        assert_eq!(read_opencode_config().unwrap(), expected);
    }

    #[test]
    #[serial_test::serial]
    fn malformed_native_nested_fields_fall_back_to_legacy() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let legacy = json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "fake-old"}});
        let mut invalid = vec![
            json!({"models": {"m": {"variants": {}}}}),
            json!({"settings": {"timeout": "1000"}}),
            json!({"settings": {"timeout": true}}),
            json!({"settings": {"timeout": null}}),
            json!({"settings": {"chunkTimeout": false}}),
            json!({"settings": {"compaction": {}}}),
            json!({"settings": {"compaction": {"type": "unknown"}}}),
            json!({"settings": {"transport": "sse"}}),
            json!({"headers": {"X-Tenant": 1}}),
            json!({"env": [1]}),
        ];
        for model in [
            json!(null),
            json!({"modelID": false}),
            json!({"family": []}),
            json!({"name": null}),
            json!({"package": {}}),
            json!({"disabled": "false"}),
            json!({"settings": null}),
            json!({"settings": {"compaction": "native"}}),
            json!({"headers": {"X-Tenant": false}}),
            json!({"body": []}),
            json!({"variants": [null]}),
            json!({"variants": [{}]}),
            json!({"variants": [{"id": 1}]}),
            json!({"variants": [{"id": "low", "settings": {"compaction": {"type": false}}}]}),
            json!({"variants": [{"id": "low", "headers": {"X-Tenant": null}}]}),
            json!({"variants": [{"id": "low", "body": []}]}),
            json!({"limit": []}),
            json!({"limit": {"context": "1000"}}),
            json!({"limit": {"input": 1.5}}),
            json!({"limit": {"output": null}}),
            json!({"limit": {"context": 9007199254740992_u64}}),
            json!({"capabilities": {"tools": true}}),
            json!({"capabilities": {"tools": "true", "input": [], "output": []}}),
            json!({"capabilities": {"tools": true, "input": "text", "output": []}}),
            json!({"capabilities": {"tools": true, "input": [], "output": [false]}}),
            json!({"compatibility": false}),
            json!({"compatibility": {"reasoningField": false}}),
            json!({"compatibility": {"maxTokensField": "tokens"}}),
            json!({"cost": {}}),
            json!({"cost": [{"input": 1}]}),
            json!({"cost": {"input": "1", "output": 2}}),
            json!({"cost": {"input": 1, "output": 2, "cache": {"read": false}}}),
            json!({"cost": {"input": 1, "output": 2, "cache": {"write": null}}}),
            json!({"cost": {"input": 1, "output": 2, "tier": {"type": "context"}}}),
            json!({"cost": {"input": 1, "output": 2, "tier": {"type": "other", "size": 10}}}),
            json!({"cost": {"input": 1, "output": 2, "tier": {"type": "context", "size": 1.5}}}),
        ] {
            invalid.push(json!({"models": {"m": model}}));
        }
        for key in [
            "requireReasoning",
            "requireFinishReason",
            "requireAssistantAfterTool",
            "supportsPromptCacheKey",
        ] {
            invalid.push(json!({"models": {"m": {"compatibility": {key: "true"}}}}));
        }
        for native in invalid {
            let original = json!({
                "provider": {"shared": legacy},
                "providers": {"shared": native, "native-only": native}
            });
            let source = original.to_string();
            write_config(temp.path(), &source);
            let providers = get_providers_with_format().unwrap();
            assert_eq!(providers.len(), 1, "{native}");
            assert_eq!(
                providers["shared"],
                (legacy.clone(), OpenCodeConfigFormat::V1),
                "{native}"
            );
            assert!(
                set_provider_with_format("shared", native.clone(), OpenCodeConfigFormat::V2)
                    .is_err(),
                "{native}"
            );
            assert_eq!(
                std::fs::read_to_string(get_opencode_config_path().unwrap()).unwrap(),
                source
            );
            let updated = json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "fake-new"}});
            set_provider_with_format("shared", updated.clone(), OpenCodeConfigFormat::V1).unwrap();
            let mut expected = original;
            expected["provider"]["shared"] = updated;
            assert_eq!(read_opencode_config().unwrap(), expected);
        }
    }

    #[test]
    #[serial_test::serial]
    fn native_nested_fields_and_unknown_extensions_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let native = json!({
            "name": "Native", "package": "@opencode/ai/providers/openai", "canonical": "openai",
            "env": ["TEST_API_KEY"], "extension": [null, {"keep": true}],
            "settings": {"timeout": false, "chunkTimeout": 1.5, "transport": "websocket",
                "compaction": {"type": "native", "extension": true}, "custom": {"keep": null}},
            "headers": {"X-Tenant": "example"}, "body": {"metadata": {"keep": true}},
            "models": {"m": {
                "modelID": "upstream", "family": "gpt", "name": "Model", "package": "custom",
                "disabled": false, "extension": {"keep": [1, 2]},
                "settings": {"compaction": {"type": "summary"}, "timeout": "package-specific"},
                "headers": {"X-Model": "example"}, "body": {"custom": [null]},
                "limit": {"context": 1000.0, "input": -1, "output": 0, "extension": true},
                "capabilities": {"tools": false, "input": ["text", "custom"], "output": [], "extension": []},
                "compatibility": {"reasoningField": "custom", "requireReasoning": true,
                    "maxTokensField": "max_tokens", "requireFinishReason": false,
                    "requireAssistantAfterTool": true, "supportsPromptCacheKey": false, "extension": null},
                "cost": [{"input": 1.5, "output": 2, "cache": {"read": 0.5, "extension": true},
                    "tier": {"type": "context", "size": 1000, "extension": null}, "extension": []}],
                "variants": [
                    {"id": "high", "settings": {"compaction": {"type": "native"}, "transport": "custom"},
                        "headers": {"X-Variant": "example"}, "body": {"custom": true}, "extension": null},
                    {"id": "low"}
                ]
            }}
        });
        for value in [
            native,
            json!({}),
            json!({"settings": {"timeout": 1000.5, "transport": "http"}}),
            json!({"models": {"m": {"cost": {"input": 0, "output": 0, "cache": {}}, "variants": []}}}),
            json!({"models": {"m": {"cost": [], "limit": {}, "compatibility": {"maxTokensField": "max_completion_tokens"}}}}),
        ] {
            let mut expected = json!({"provider": {"shared": {"npm": "@ai-sdk/openai"}}});
            write_config(temp.path(), &expected.to_string());
            set_provider_with_format("shared", value.clone(), OpenCodeConfigFormat::V2).unwrap();
            expected["providers"] = json!({"shared": value});
            assert_eq!(read_opencode_config().unwrap(), expected);
            assert_eq!(
                get_providers_with_format().unwrap()["shared"],
                (value, OpenCodeConfigFormat::V2)
            );
            assert!(set_provider_with_format(
                "shared",
                json!({"npm": "@ai-sdk/openai"}),
                OpenCodeConfigFormat::V1
            )
            .is_err());
            assert_eq!(read_opencode_config().unwrap(), expected);
        }
    }

    #[test]
    #[serial_test::serial]
    fn native_provider_with_v1_only_keys_still_takes_precedence() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        // OpenCode ignores keys the native schema does not know, V1-only ones included.
        let native = json!({"settings": {"apiKey": "native"}, "options": {}});
        let renamed = json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "k"}, "models": {"m": {"name": "M"}}});
        let source = json!({
            "provider": {"shared": {"npm": "@ai-sdk/openai", "options": {"apiKey": "legacy"}}},
            "providers": {"shared": native, "renamed": renamed}
        })
        .to_string();
        write_config(temp.path(), &source);

        let providers = get_providers_with_format().unwrap();
        assert_eq!(
            providers["shared"],
            (native.clone(), OpenCodeConfigFormat::V2)
        );
        assert_eq!(providers["renamed"], (renamed, OpenCodeConfigFormat::V2));
        assert!(set_provider_with_format(
            "shared",
            json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "edited"}}),
            OpenCodeConfigFormat::V1
        )
        .is_err());
        assert_eq!(
            std::fs::read_to_string(get_opencode_config_path().unwrap()).unwrap(),
            source
        );
        // Format inference still treats V1-only keys as legacy when the source is unknown.
        assert_eq!(provider_format(&native, None), OpenCodeConfigFormat::V1);
        set_provider_with_format("shared", native.clone(), OpenCodeConfigFormat::V2).unwrap();
        assert_eq!(
            read_opencode_config().unwrap()["providers"]["shared"],
            native
        );
    }

    #[test]
    fn native_provider_problem_names_the_invalid_field() {
        for (value, path) in [
            (json!(5), Some("")),
            (json!({}), None),
            (json!({"settings": {"timeout": "1"}}), Some("settings")),
            (json!({"headers": {"X": 1}}), Some("headers")),
            (json!({"models": []}), Some("models")),
            (json!({"models": {"m": null}}), Some("models.m")),
            (
                json!({"models": {"m": {"limit": {"input": "1"}}}}),
                Some("models.m.limit"),
            ),
            (
                json!({"models": {"m": {"variants": {}}}}),
                Some("models.m.variants"),
            ),
            (
                json!({"models": {"m": {"settings": {"compaction": {}}}}}),
                Some("models.m.settings"),
            ),
        ] {
            assert_eq!(native_provider_problem(&value).as_deref(), path, "{value}");
        }
        let err = validate_native_provider("p", &json!({"models": {"m": {"cost": {}}}}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("models.m.cost"), "{err}");
    }

    #[test]
    #[serial_test::serial]
    fn removing_a_legacy_provider_leaves_an_invalid_native_declaration() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        write_config(
            temp.path(),
            r#"{"provider":{"shared":{"npm":"@ai-sdk/openai"}},"providers":{"shared":{"package":false},"orphan":{"package":false}}}"#,
        );
        remove_provider("shared").unwrap();
        remove_provider("orphan").unwrap();
        assert_eq!(
            read_opencode_config().unwrap(),
            json!({"provider": {}, "providers": {"shared": {"package": false}}})
        );
    }

    #[test]
    fn provider_fragment_picks_from_a_full_config_like_the_reader() {
        let legacy = json!({"npm": "@ai-sdk/openai"});
        let full = |native: Value| json!({"provider": {"shared": legacy}, "providers": {"shared": native}});
        assert_eq!(
            provider_fragment("shared", &full(json!({"package": false})), None).unwrap(),
            (&legacy, OpenCodeConfigFormat::V1)
        );
        assert_eq!(
            provider_fragment("shared", &full(json!({})), None).unwrap(),
            (&json!({}), OpenCodeConfigFormat::V2)
        );
        // Without a legacy entry an invalid native one is still chosen, so that
        // validation reports its field instead of an unrelated fallback.
        assert_eq!(
            provider_fragment(
                "shared",
                &json!({"providers": {"shared": {"package": false}}}),
                None
            )
            .unwrap()
            .1,
            OpenCodeConfigFormat::V2
        );
        assert!(provider_fragment("other", &full(json!({})), None).is_err());
        assert_eq!(
            provider_fragment("shared", &json!({}), Some(OpenCodeConfigFormat::V2)).unwrap(),
            (&json!({}), OpenCodeConfigFormat::V2)
        );
    }

    #[test]
    #[serial_test::serial]
    fn read_rejects_non_object_root_instead_of_panicking_downstream() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        // 顶层数组/标量会让下游 `config["provider"] = …` 触发 serde_json panic。
        // 顶层 null 例外——serde_json 会把它自动升级成对象，本来就不炸。
        for malformed in ["[]", "[{\"a\":1}]", "42", "\"oops\""] {
            write_config(temp.path(), malformed);
            let result = read_opencode_config();
            assert!(
                result.is_err(),
                "non-object root must be rejected: {malformed}"
            );
        }

        write_config(temp.path(), "{\"model\": \"x\"}");
        assert!(
            read_opencode_config().is_ok(),
            "a normal object config must still load"
        );
    }

    #[test]
    #[serial_test::serial]
    fn set_mcp_server_normalizes_non_object_section() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        // `"mcp": []` 时旧代码的 as_object_mut 返回 None → 写入静默失效
        write_config(temp.path(), "{\"model\": \"keep-me\", \"mcp\": []}");

        set_mcp_server("echo", json!({"command": "npx"})).expect("set must succeed");

        let config = read_opencode_config().expect("reload");
        assert_eq!(
            config["mcp"]["echo"]["command"], "npx",
            "server must actually be written"
        );
        assert_eq!(
            config["model"], "keep-me",
            "unrelated user config must be preserved"
        );
    }

    #[test]
    #[serial_test::serial]
    fn mcp_servers_follow_v2_layout_when_present() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        write_config(
            temp.path(),
            r#"{
  // v2 layout
  "mcp": {
    "timeout": {"startup": 1000},
    "servers": {"native": {"type": "remote", "url": "https://native"}},
    "legacy": {"type": "local", "command": ["old"]},
    "dup": {"type": "local", "command": ["flat"]}
  }
}"#,
        );
        set_mcp_server(
            "dup",
            json!({"type": "local", "command": ["new"], "enabled": true}),
        )
        .unwrap();

        let servers = get_mcp_servers().unwrap();
        let mut names: Vec<_> = servers.keys().cloned().collect();
        names.sort();
        assert_eq!(
            names,
            ["dup", "legacy", "native"],
            "reserved keys are not servers"
        );
        assert_eq!(servers["dup"], json!({"type": "local", "command": ["new"]}));

        let config = read_opencode_config().unwrap();
        assert!(config["mcp"].get("dup").is_none(), "flat duplicate dropped");
        assert_eq!(config["mcp"]["timeout"], json!({"startup": 1000}));
        let source = std::fs::read_to_string(get_opencode_config_path().unwrap()).unwrap();
        assert!(source.contains("// v2 layout"), "comments preserved");

        remove_mcp_server("legacy").unwrap();
        remove_mcp_server("native").unwrap();
        remove_mcp_server("servers").unwrap();
        let config = read_opencode_config().unwrap();
        assert_eq!(
            config["mcp"],
            json!({"timeout": {"startup": 1000}, "servers": {"dup": {"type": "local", "command": ["new"]}}})
        );
    }

    #[test]
    #[serial_test::serial]
    fn mcp_remove_clears_both_layouts_and_flat_layout_stays_flat() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        write_config(
            temp.path(),
            r#"{"mcp": {"servers": {"x": {"type": "local", "command": ["a"]}}, "x": {"type": "local", "command": ["b"]}}}"#,
        );
        remove_mcp_server("x").unwrap();
        assert_eq!(
            read_opencode_config().unwrap()["mcp"],
            json!({"servers": {}})
        );

        // A legacy server literally named "servers" keeps the flat layout.
        write_config(
            temp.path(),
            r#"{"mcp": {"servers": {"type": "remote", "url": "https://s"}}}"#,
        );
        set_mcp_server(
            "y",
            json!({"type": "local", "command": ["y"], "enabled": true}),
        )
        .unwrap();
        let config = read_opencode_config().unwrap();
        assert_eq!(config["mcp"]["y"]["enabled"], true);
        assert!(get_mcp_servers().unwrap().contains_key("servers"));
        remove_mcp_server("servers").unwrap();
        assert!(read_opencode_config().unwrap()["mcp"]
            .get("servers")
            .is_none());
    }

    #[test]
    #[serial_test::serial]
    fn set_provider_falls_back_to_model_id_only_for_blank_names() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        for (key, format) in [
            ("provider", OpenCodeConfigFormat::V1),
            ("providers", OpenCodeConfigFormat::V2),
        ] {
            let mut expected = json!({
                "model": "custom/vendor/model",
                "theme": "dark",
                "provider": {
                    "unmanaged": {"models": {"leave-alone": {"name": ""}}}
                },
                "providers": {
                    "unmanaged": {"models": {"leave-alone": {"name": ""}}}
                }
            });
            write_config(temp.path(), &expected.to_string());
            let mut provider = json!({
                "name": "",
                "models": {
                    "vendor/model": {
                        "name": "",
                        "limit": {"context": 65536, "output": 4096},
                        "extension": {"name": ""}
                    },
                    "whitespace": {"name": " \t\r\n\u{3000}"},
                    "custom-name": {"name": "  自定义 Model  "},
                    "unnamed": {"extension": {"name": ""}}
                }
            });
            match format {
                OpenCodeConfigFormat::V1 => {
                    provider["npm"] = json!("@ai-sdk/openai-compatible");
                    provider["options"] =
                        json!({"baseURL": "https://example.com/v1", "setCacheKey": true});
                    provider["models"]["vendor/model"]["variants"] = json!({"fast": {"name": ""}});
                }
                OpenCodeConfigFormat::V2 => {
                    provider["package"] = json!("@opencode/ai/providers/openai-compatible");
                    provider["settings"] = json!({"baseURL": "https://example.com/v1"});
                    provider["models"]["vendor/model"]["modelID"] = json!("upstream/model");
                    provider["models"]["vendor/model"]["variants"] =
                        json!([{"id": "fast", "name": ""}]);
                }
            }

            set_provider_with_format("custom", provider.clone(), format).expect("write provider");

            expected[key]["custom"] = provider;
            expected[key]["custom"]["models"]["vendor/model"]["name"] = json!("vendor/model");
            expected[key]["custom"]["models"]["whitespace"]["name"] = json!("whitespace");
            assert_eq!(read_opencode_config().expect("reload"), expected);
            assert_eq!(
                get_providers_with_format().expect("import providers")["custom"],
                (expected[key]["custom"].clone(), format)
            );

            let path = get_opencode_config_path().unwrap();
            let contents = std::fs::read(&path).expect("read contents");
            set_provider_with_format("custom", expected[key]["custom"].clone(), format)
                .expect("rewrite provider");
            assert_eq!(std::fs::read(&path).expect("reread contents"), contents);
        }
    }

    #[test]
    #[serial_test::serial]
    fn legacy_provider_blank_names_remain_importable() {
        use crate::provider::OpenCodeProviderConfig;

        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let raw = json!({
            "npm": "@ai-sdk/openai-compatible",
            "models": {
                "deepseek/deepseek-v4-pro": {"name": ""},
                "z-ai/glm-5.3-flash": {"name": " \t"},
                "named": {"name": "Custom display name"}
            }
        });
        let provider: OpenCodeProviderConfig =
            serde_json::from_value(raw.clone()).expect("parse provider");
        let serialized = serde_json::to_value(&provider).unwrap();
        // The type now omits empty names. Keep that absence distinct from a raw
        // explicit empty name, as the live writer does after typed validation.
        assert!(serialized["models"]["deepseek/deepseek-v4-pro"]
            .get("name")
            .is_none());
        for (config, expected_name) in [(raw, Some("deepseek/deepseek-v4-pro")), (serialized, None)]
        {
            set_provider_with_format("custom", config, OpenCodeConfigFormat::V1)
                .expect("write provider");
            let providers = get_providers().expect("reload providers");
            assert_eq!(
                providers["custom"]["models"]["deepseek/deepseek-v4-pro"]
                    .get("name")
                    .and_then(Value::as_str),
                expected_name
            );
            let imported: OpenCodeProviderConfig =
                serde_json::from_value(providers["custom"].clone())
                    .expect("provider remains importable");
            assert_eq!(
                imported.models["deepseek/deepseek-v4-pro"].name,
                expected_name.unwrap_or_default()
            );
            assert_eq!(
                imported.models["z-ai/glm-5.3-flash"].name,
                "z-ai/glm-5.3-flash"
            );
            assert_eq!(imported.models["named"].name, "Custom display name");
        }
        assert_eq!(provider.models["deepseek/deepseek-v4-pro"].name, "");
    }

    #[test]
    #[serial_test::serial]
    fn set_provider_preserves_missing_or_non_string_model_names() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        for provider in [
            json!({}),
            json!({"models": null}),
            json!({"models": []}),
            json!({"models": "invalid"}),
            json!({"models": {
                "missing": {},
                "null-name": {"name": null},
                "number-name": {"name": 42},
                "object-name": {"name": {"name": ""}},
                "null-model": null,
                "array-model": [],
                "string-model": "invalid"
            }}),
        ] {
            set_provider_with_format("custom", provider.clone(), OpenCodeConfigFormat::V1)
                .expect("write raw provider");
            assert_eq!(
                read_opencode_config().expect("reload")["provider"]["custom"],
                provider
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn blank_model_names_preserve_jsonc_and_the_unselected_file() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let unselected = r#"{"model":"keep-this-file"}"#;
        write_config(temp.path(), unselected);
        let path = get_opencode_dir().join("opencode.jsonc");
        for (key, format) in [
            ("provider", OpenCodeConfigFormat::V1),
            ("providers", OpenCodeConfigFormat::V2),
        ] {
            let source = format!(
                r#"{{
    // 用户配置
    "theme": "dark",
    "{key}": {{
        "custom": {{"models": {{"alias": {{"name": "", /* keep */ "modelID": "upstream"}}}}}},
        "other": {{"models": {{"keep": {{"name": "Custom name"}}}}}},
    }},
}}
"#
            );
            std::fs::write(&path, &source).unwrap();
            let provider = get_providers_with_format().unwrap()["custom"].0.clone();
            set_provider_with_format("custom", provider, format).unwrap();
            let expected = source.replace("\"name\": \"\"", "\"name\": \"alias\"");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
            let imported = get_providers_with_format().unwrap()["custom"].clone();
            assert_eq!(imported.1, format);
            set_provider_with_format("custom", imported.0, imported.1).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
            assert_eq!(
                std::fs::read_to_string(get_opencode_dir().join("opencode.json")).unwrap(),
                unselected
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn blank_model_names_do_not_bypass_native_validation() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        let original = r#"{"providers":{"custom":{"models":{"old":{"name":""}}}}}"#;
        write_config(temp.path(), original);
        for provider in [
            json!({"models": {"blank": {"name": ""}, "invalid": {"name": null}}}),
            json!({"models": {"blank": {"name": ""}, "invalid": []}}),
            json!({"settings": {"timeout": "invalid"}, "models": {"blank": {"name": ""}}}),
        ] {
            assert!(
                set_provider_with_format("custom", provider, OpenCodeConfigFormat::V2).is_err()
            );
            assert_eq!(
                std::fs::read_to_string(get_opencode_config_path().unwrap()).unwrap(),
                original
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn set_default_model_only_touches_top_level_model() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        write_config(
            temp.path(),
            "{\n  // keep me\n  \"model\": \"old/a\",\n  \"small_model\": \"old/b\"\n}\n",
        );
        assert_eq!(get_default_model().unwrap().as_deref(), Some("old/a"));

        set_default_model("relay/vendor/model-x").expect("set must succeed");

        let path = get_opencode_config_path().unwrap();
        let source = std::fs::read_to_string(&path).unwrap();
        assert!(source.contains("// keep me"), "comments must survive");
        let config = read_opencode_config().unwrap();
        assert_eq!(config["model"], "relay/vendor/model-x");
        assert_eq!(config["small_model"], "old/b");

        for invalid in ["", "no-slash", "/model", "provider/"] {
            assert!(set_default_model(invalid).is_err(), "{invalid:?}");
        }
        assert_eq!(
            read_opencode_config().unwrap()["model"],
            "relay/vendor/model-x"
        );
    }

    #[test]
    #[serial_test::serial]
    fn unicode_line_comments_do_not_panic_or_poison_later_writes() {
        let temp = tempfile::tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        std::fs::create_dir_all(get_opencode_dir()).unwrap();
        let path = get_opencode_dir().join("opencode.jsonc");

        for suffix in [
            "// 中文",
            "// 😀",
            "/* 中文 */ // 尾",
            "// ab\u{2028}",
            "// 中文\u{2028}",
            "// ab\u{2029}",
            "// 中文\u{2029}",
        ] {
            let source = format!("{{\"provider\":{{}}}} {suffix}");
            std::fs::write(&path, &source).unwrap();

            // Startup import uses this read path without holding the write lock.
            let read = std::panic::catch_unwind(read_opencode_config)
                .expect("valid Unicode line comments must not panic during reads")
                .unwrap();
            assert_eq!(read, json!({"provider":{}}));
            assert_eq!(std::fs::read(&path).unwrap(), source.as_bytes());

            // These inputs used to unwind while holding opencode_config_lock.
            std::panic::catch_unwind(|| set_provider("first", json!({"name":"First"})))
                .expect("valid Unicode line comments must not panic during edits")
                .unwrap();
            assert!(!opencode_config_lock().is_poisoned());
            assert!(std::fs::read_to_string(&path).unwrap().ends_with(suffix));

            // Repeat the reported recovery scenario: replace the config with plain
            // JSON and verify all three writers still work in the same process.
            std::fs::write(&path, "{}").unwrap();
            set_provider("next", json!({"name":"Next"})).unwrap();
            set_mcp_server("tool", json!({"type":"local","command":["echo"]})).unwrap();
            add_plugin("oh-my-openagent@latest").unwrap();
            assert_eq!(
                read_opencode_config().unwrap(),
                json!({
                    "provider":{"next":{"name":"Next"}},
                    "mcp":{"tool":{"type":"local","command":["echo"]}},
                    "plugin":["oh-my-openagent@latest"]
                })
            );
        }
    }

    #[test]
    fn remove_missing_plugin_does_not_create_config_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("opencode.json");

        let result = edit_config(
            || Ok(path.clone()),
            |config| remove_plugins(config, &["oh-my-openagent"]),
        )
        .unwrap();

        assert!(!result);
        assert!(!path.exists());
    }

    #[test]
    fn remove_missing_plugin_preserves_existing_source() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("opencode.json");
        let original = r#"{
  // Keep formatting when the target plugin is absent.
  "plugin": ["unrelated-plugin"],
  "theme": "dark",
}"#;
        std::fs::write(&path, original).unwrap();

        let result = edit_config(
            || Ok(path.clone()),
            |config| remove_plugins(config, &["oh-my-openagent"]),
        )
        .unwrap();

        assert!(!result);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn add_existing_plugin_preserves_existing_source() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("opencode.json");
        let original = r#"{
  // Keep comments and formatting when the plugin is already configured.
  plugin: ['oh-my-openagent@latest'],
  theme: 'dark',
}"#;
        std::fs::write(&path, original).unwrap();

        edit_config(
            || Ok(path.clone()),
            |config| insert_plugin(config, "oh-my-openagent@latest"),
        )
        .unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    #[serial_test::serial]
    fn selection_and_crud_preserve_selected_file_and_leave_other_file_untouched() {
        for custom in [false, true] {
            for (has_json, has_jsonc) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let temp = tempfile::tempdir().unwrap();
                let _guard = TestHomeGuard::set(temp.path());
                let dir = if custom {
                    let dir = temp.path().join("custom");
                    crate::settings::update_settings(crate::settings::AppSettings {
                        opencode_config_dir: Some(dir.to_string_lossy().into_owned()),
                        ..Default::default()
                    })
                    .unwrap();
                    dir
                } else {
                    temp.path().join(".config/opencode")
                };
                std::fs::create_dir_all(&dir).unwrap();
                let json_path = dir.join("opencode.json");
                let jsonc_path = dir.join("opencode.jsonc");
                let original = "{\r\n\t/* 中文注释 */\r\n\t\"model\": \"keep\", // 模型\r\n\t\"provider\": {},\r\n\t\"mcp\": {},\r\n}\r\n";
                if has_json {
                    std::fs::write(&json_path, original).unwrap();
                }
                if has_jsonc {
                    std::fs::write(&jsonc_path, original).unwrap();
                }
                let selected = if has_jsonc { &jsonc_path } else { &json_path };
                assert_eq!(get_opencode_config_path().unwrap(), *selected);
                remove_provider("missing").unwrap();
                remove_mcp_server("missing").unwrap();
                assert_eq!(selected.exists(), has_json || has_jsonc);

                for value in ["first", "updated"] {
                    set_provider("escaped\"供应商", json!({"options":{"apiKey":value}})).unwrap();
                    set_mcp_server("tool", json!({"type":"local","command":[value]})).unwrap();
                    assert_eq!(
                        get_providers().unwrap()["escaped\"供应商"]["options"]["apiKey"],
                        value
                    );
                    assert_eq!(get_mcp_servers().unwrap()["tool"]["command"][0], value);
                    let before = std::fs::read(selected).unwrap();
                    let modified = std::fs::metadata(selected).unwrap().modified().unwrap();
                    set_provider("escaped\"供应商", json!({"options":{"apiKey":value}})).unwrap();
                    set_mcp_server("tool", json!({"type":"local","command":[value]})).unwrap();
                    assert_eq!(std::fs::read(selected).unwrap(), before);
                    assert_eq!(
                        std::fs::metadata(selected).unwrap().modified().unwrap(),
                        modified
                    );
                }
                add_plugin("unrelated").unwrap();
                add_plugin("oh-my-opencode@latest").unwrap();
                assert_eq!(
                    read_opencode_config().unwrap()["plugin"],
                    json!(["unrelated", "oh-my-openagent@latest"])
                );
                add_plugin("oh-my-opencode-slim@latest").unwrap();
                assert_eq!(
                    read_opencode_config().unwrap()["plugin"],
                    json!(["unrelated", "oh-my-opencode-slim@latest"])
                );
                assert!(remove_plugins_by_prefixes(&SLIM_OMO_PLUGIN_PREFIXES).unwrap());
                assert_eq!(
                    read_opencode_config().unwrap()["plugin"],
                    json!(["unrelated"])
                );
                remove_provider("escaped\"供应商").unwrap();
                remove_mcp_server("tool").unwrap();
                assert!(get_providers().unwrap().is_empty());
                assert!(get_mcp_servers().unwrap().is_empty());
                let saved = std::fs::read_to_string(selected).unwrap();
                if has_json || has_jsonc {
                    assert!(
                        saved.contains("\t/* 中文注释 */\r\n\t\"model\": \"keep\", // 模型\r\n")
                    );
                    assert!(!saved.replace("\r\n", "").contains('\n'));
                }
                if has_json && has_jsonc {
                    assert_eq!(std::fs::read_to_string(&json_path).unwrap(), original);
                }
                assert_eq!(jsonc_path.exists(), has_jsonc);
                assert_eq!(json_path.exists(), has_json || !has_jsonc);
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn invalid_selected_config_never_falls_back_or_overwrites_files() {
        let temp = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(temp.path());
        write_config(temp.path(), "{\"model\":\"fallback\"}");
        let path = get_opencode_dir().join("opencode.jsonc");
        for invalid in ["{broken", "[]", "null", "42", "\"text\""] {
            std::fs::write(&path, invalid).unwrap();
            assert!(read_opencode_config().is_err());
            assert!(set_provider("p", json!({})).is_err());
            assert!(remove_provider("p").is_err());
            assert!(set_mcp_server("m", json!({})).is_err());
            assert!(remove_mcp_server("m").is_err());
            assert!(add_plugin("oh-my-openagent").is_err());
            assert!(remove_plugins_by_prefixes(&STANDARD_OMO_PLUGIN_PREFIXES).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
        }
        assert_eq!(
            std::fs::read_to_string(get_opencode_dir().join("opencode.json")).unwrap(),
            "{\"model\":\"fallback\"}"
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(read_opencode_config().is_err());
        assert!(set_provider("p", json!({})).is_err());
    }

    #[test]
    fn edits_detect_external_changes_and_pin_the_selected_path() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.json");
        for original in [None, Some("{}")] {
            if let Some(original) = original {
                std::fs::write(&path, original).unwrap();
            }
            let error = edit_config(
                || resolve_config_path(temp.path()),
                |value| {
                    value["model"] = json!("ours");
                    std::fs::write(&path, "{\"model\":\"external\"}").unwrap();
                },
            )
            .unwrap_err();
            assert!(error.to_string().contains("changed on disk"));
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "{\"model\":\"external\"}"
            );
        }
        edit_config(
            || resolve_config_path(temp.path()),
            |value| {
                value["model"] = json!("ours");
                std::fs::write(temp.path().join("opencode.jsonc"), "{}").unwrap();
            },
        )
        .unwrap();
        assert_eq!(
            read_opencode_config_from_path(&path).unwrap()["model"],
            "ours"
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("opencode.jsonc")).unwrap(),
            "{}"
        );
        assert!(edit_config(
            || Ok(path.clone()),
            |value| {
                value["model"] = json!("next");
                std::fs::remove_file(&path).unwrap();
            }
        )
        .is_err());
        assert!(!path.exists());
    }

    #[test]
    fn path_lookup_propagates_access_errors() {
        let temp = tempfile::tempdir().unwrap();
        assert!(resolve_config_path(&temp.path().join("invalid\0directory")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn unreadable_selected_file_never_falls_back() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.jsonc");
        std::fs::write(&path, "{}").unwrap();
        std::fs::write(temp.path().join("opencode.json"), "{\"keep\":true}").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(edit_config(
            || resolve_config_path(temp.path()),
            |value| value["new"] = json!(true)
        )
        .is_err());
        drop(held);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        assert_eq!(
            std::fs::read_to_string(temp.path().join("opencode.json")).unwrap(),
            "{\"keep\":true}"
        );
    }

    #[test]
    fn invalid_output_never_overwrites_original_config() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opencode.jsonc");
        let original = "{/* keep */\"model\":\"original\"}";
        std::fs::write(&path, original).unwrap();
        for parseable in [false, true] {
            let _guard = opencode_config_lock().lock().unwrap();
            let mut document = OpenCodeDocument::load(&path).unwrap();
            document
                .document
                .apply(&json!({"model":"changed"}))
                .unwrap();
            document.document.corrupt_output_for_test(parseable);
            assert!(document.save().is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        }
    }

    #[test]
    fn reads_sanitized_sidecar_version_file() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(read_sidecar_version_file(temp.path()), None);
        std::fs::write(temp.path().join("opencode-cli.version"), " v2.6.4\n").unwrap();
        assert_eq!(
            read_sidecar_version_file(temp.path()),
            Some("2.6.4".to_string())
        );
        std::fs::write(temp.path().join("opencode-cli.version"), "not-a-version").unwrap();
        assert_eq!(read_sidecar_version_file(temp.path()), None);
    }

    #[test]
    fn linux_desktop_gui_detection_distinguishes_desktop_from_standalone_cli() {
        let temp = tempfile::tempdir().unwrap();

        // Standalone CLI at <prefix>/bin/opencode without desktop markers
        let standalone = temp.path().join("standalone/bin/opencode");
        std::fs::create_dir_all(standalone.parent().unwrap()).unwrap();
        std::fs::write(&standalone, b"").unwrap();
        assert!(!is_linux_desktop_gui_binary(&standalone));

        // Rune layout with share/opencode/opencode-cli
        let rune_cli = temp.path().join("rune-cli/bin/opencode");
        std::fs::create_dir_all(rune_cli.parent().unwrap()).unwrap();
        std::fs::create_dir_all(temp.path().join("rune-cli/share/opencode")).unwrap();
        std::fs::write(&rune_cli, b"").unwrap();
        std::fs::write(
            temp.path().join("rune-cli/share/opencode/opencode-cli"),
            b"",
        )
        .unwrap();
        assert!(is_linux_desktop_gui_binary(&rune_cli));

        // Rune layout with share/opencode/apparmor-profile
        let rune_aa = temp.path().join("rune-aa/bin/opencode");
        std::fs::create_dir_all(rune_aa.parent().unwrap()).unwrap();
        std::fs::create_dir_all(temp.path().join("rune-aa/share/opencode")).unwrap();
        std::fs::write(&rune_aa, b"").unwrap();
        std::fs::write(
            temp.path().join("rune-aa/share/opencode/apparmor-profile"),
            b"",
        )
        .unwrap();
        assert!(is_linux_desktop_gui_binary(&rune_aa));

        // Rune layout with share/applications/ai.opencode.desktop.desktop
        let rune_entry = temp.path().join("rune-entry/bin/opencode");
        std::fs::create_dir_all(rune_entry.parent().unwrap()).unwrap();
        std::fs::create_dir_all(temp.path().join("rune-entry/share/applications")).unwrap();
        std::fs::write(&rune_entry, b"").unwrap();
        std::fs::write(
            temp.path()
                .join("rune-entry/share/applications/ai.opencode.desktop.desktop"),
            format!("[Desktop Entry]\nExec={} %u\n", rune_entry.display()),
        )
        .unwrap();
        assert!(is_linux_desktop_gui_binary(&rune_entry));

        // Legacy Electron layout with resources/app.asar
        let legacy = temp.path().join("opt/OpenCode/ai.opencode");
        std::fs::create_dir_all(temp.path().join("opt/OpenCode/resources")).unwrap();
        std::fs::write(&legacy, b"").unwrap();
        std::fs::write(temp.path().join("opt/OpenCode/resources/app.asar"), b"").unwrap();
        assert!(is_linux_desktop_gui_binary(&legacy));

        // VS Code IDE layout with product.json is rejected
        let ide = temp.path().join("opt/IDE/opencode");
        std::fs::create_dir_all(temp.path().join("opt/IDE/resources/app")).unwrap();
        std::fs::write(&ide, b"").unwrap();
        std::fs::write(temp.path().join("opt/IDE/resources/app.asar"), b"").unwrap();
        std::fs::write(temp.path().join("opt/IDE/resources/app/product.json"), "{}").unwrap();
        assert!(!is_linux_desktop_gui_binary(&ide));
    }

    #[test]
    fn linux_standalone_cli_next_to_desktop_in_the_same_prefix_is_not_the_gui() {
        let temp = tempfile::tempdir().unwrap();
        let write = |path: &str, content: &str| {
            let path = temp.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            path
        };

        // Arch `opencode` + AUR `opencode-desktop-bin`: the shell is renamed
        let cli = write("arch/bin/opencode", "");
        let gui = write("arch/bin/opencode-desktop", "");
        write("arch/share/opencode/opencode-cli", "");
        write("arch/share/opencode/opencode-cli.version", "2.6.7\n");
        write("arch/share/opencode/apparmor-profile", "");
        let entry = write(
            "arch/share/applications/ai.opencode.desktop.desktop",
            "[Desktop Entry]\nExec=opencode-desktop %u\n",
        );
        assert!(!is_linux_desktop_gui_binary(&cli));
        assert!(is_linux_desktop_gui_binary(&gui));
        let candidates = [cli.clone(), gui.clone()];
        let expected = Some((gui, Some("2.6.7".to_string())));
        assert_eq!(detect_linux_desktop(&candidates, &[], &[]), expected);
        // The renamed shell is enough to tell them apart without the entry
        std::fs::remove_file(&entry).unwrap();
        assert!(!is_linux_desktop_gui_binary(&cli));
        assert_eq!(detect_linux_desktop(&candidates, &[], &[]), expected);
        // Desktop alone is still found after the CLI is uninstalled
        std::fs::remove_file(&cli).unwrap();
        assert_eq!(detect_linux_desktop(&candidates, &[], &[]), expected);

        // Electron deb (<= 2.5.1) + `npm -g` with the /usr prefix
        let cli = write("electron/usr/bin/opencode", "");
        let gui = write("electron/opt/OpenCode/ai.opencode", "");
        write("electron/opt/OpenCode/resources/app.asar", "");
        write(
            "electron/usr/share/applications/ai.opencode.desktop.desktop",
            &format!("[Desktop Entry]\nExec={} %U\n", gui.display()),
        );
        assert!(!is_linux_desktop_gui_binary(&cli));
        assert_eq!(
            detect_linux_desktop(&[cli], std::slice::from_ref(&gui), &[]),
            Some((gui, None))
        );

        // AppImage registered in ~/.local/share + CLI in ~/.local/bin
        let cli = write("home/.local/bin/opencode", "");
        let appimage = write("home/Apps/OpenCode.AppImage", "");
        let entry = write(
            "home/.local/share/applications/ai.opencode.desktop.desktop",
            &format!("[Desktop Entry]\nExec=\"{}\" %u\n", appimage.display()),
        );
        assert!(!is_linux_desktop_gui_binary(&cli));
        assert_eq!(
            detect_linux_desktop(
                std::slice::from_ref(&cli),
                &[],
                std::slice::from_ref(&entry)
            ),
            Some((appimage.clone(), None))
        );

        // The same entry rewritten by an AppImage manager
        std::fs::write(
            &entry,
            format!(
                "[Desktop Entry]\nExec=env DESKTOPINTEGRATION=1 {} %u\n",
                appimage.display()
            ),
        )
        .unwrap();
        assert!(!is_linux_desktop_gui_binary(&cli));
        assert_eq!(
            detect_linux_desktop(&[cli], &[], &[entry]),
            Some((appimage, None))
        );

        // An Exec that hides the program: fall back to the bundled files
        let gui = write("wrapped/bin/opencode", "");
        write("wrapped/share/opencode/opencode-cli", "");
        write(
            "wrapped/share/applications/ai.opencode.desktop.desktop",
            "[Desktop Entry]\nExec=sh -c opencode\n",
        );
        assert!(is_linux_desktop_gui_binary(&gui));
    }

    #[test]
    fn detect_linux_desktop_reads_rune_legacy_and_appimage_entries() {
        let temp = tempfile::tempdir().unwrap();

        // Rune layout with opencode-cli.version
        let rune_bin = temp.path().join("rune/bin/opencode");
        std::fs::create_dir_all(rune_bin.parent().unwrap()).unwrap();
        std::fs::create_dir_all(temp.path().join("rune/share/opencode")).unwrap();
        std::fs::write(&rune_bin, b"").unwrap();
        std::fs::write(temp.path().join("rune/share/opencode/opencode-cli"), b"").unwrap();
        std::fs::write(
            temp.path().join("rune/share/opencode/opencode-cli.version"),
            "2.6.4\n",
        )
        .unwrap();
        assert_eq!(
            detect_linux_desktop(std::slice::from_ref(&rune_bin), &[], &[]),
            Some((rune_bin, Some("2.6.4".to_string())))
        );

        // Legacy Electron layout with resources/app/package.json
        let legacy_bin = temp.path().join("legacy/ai.opencode");
        std::fs::create_dir_all(temp.path().join("legacy/resources/app")).unwrap();
        std::fs::write(&legacy_bin, b"").unwrap();
        std::fs::write(temp.path().join("legacy/resources/app.asar"), b"").unwrap();
        std::fs::write(
            temp.path().join("legacy/resources/app/package.json"),
            r#"{"version":"2.5.1"}"#,
        )
        .unwrap();
        assert_eq!(
            detect_linux_desktop(&[], std::slice::from_ref(&legacy_bin), &[]),
            Some((legacy_bin, Some("2.5.1".to_string())))
        );

        // Desktop entry pointing to an AppImage
        let appimage = temp.path().join("Apps/OpenCode.AppImage");
        std::fs::create_dir_all(appimage.parent().unwrap()).unwrap();
        std::fs::write(&appimage, b"").unwrap();
        let desktop_file = temp.path().join("ai.opencode.desktop.desktop");
        std::fs::write(
            &desktop_file,
            format!(
                "[Desktop Entry]\nName=OpenCode\nExec=\"{}\" %u\n",
                appimage.display()
            ),
        )
        .unwrap();
        assert_eq!(
            detect_linux_desktop(&[], &[], std::slice::from_ref(&desktop_file)),
            Some((appimage, None))
        );
    }

    #[test]
    fn is_windows_opencode_desktop_exe_distinguishes_desktop_from_winget_cli() {
        let temp = tempfile::tempdir().unwrap();

        // v2.6 Rune GUI exe
        let v26_dir = temp.path().join("ai.opencode.desktop");
        let v26_exe = v26_dir.join("opencode-desktop.exe");
        std::fs::create_dir_all(&v26_dir).unwrap();
        std::fs::write(&v26_exe, b"").unwrap();
        assert!(is_windows_opencode_desktop_exe(&v26_exe));

        // Legacy Electron OpenCode.exe with resources/app.asar
        let electron_dir = temp.path().join("@opencode-aidesktop");
        let electron_exe = electron_dir.join("OpenCode.exe");
        std::fs::create_dir_all(electron_dir.join("resources")).unwrap();
        std::fs::write(&electron_exe, b"").unwrap();
        std::fs::write(electron_dir.join("resources/app.asar"), b"").unwrap();
        assert!(is_windows_opencode_desktop_exe(&electron_exe));

        // Tauri OpenCode.exe with sidecar opencode-cli.exe
        let tauri_dir = temp.path().join("tauri");
        let tauri_exe = tauri_dir.join("OpenCode.exe");
        std::fs::create_dir_all(&tauri_dir).unwrap();
        std::fs::write(&tauri_exe, b"").unwrap();
        std::fs::write(tauri_dir.join("opencode-cli.exe"), b"").unwrap();
        assert!(is_windows_opencode_desktop_exe(&tauri_exe));

        // Standalone Winget opencode.exe without Desktop markers must be rejected
        let winget_dir = temp.path().join("winget");
        let winget_exe = winget_dir.join("opencode.exe");
        std::fs::create_dir_all(&winget_dir).unwrap();
        std::fs::write(&winget_exe, b"").unwrap();
        assert!(!is_windows_opencode_desktop_exe(&winget_exe));
    }
}
