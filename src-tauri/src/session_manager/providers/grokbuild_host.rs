//! Grok Build 2.x（agent-host）会话存储：`~/.grok/agent-host{,-daemon}/sessions/<id>/`。
//!
//! 与 1.x 的 `sessions/<enc-cwd>/<id>/{summary.json,chat_history.jsonl}` 并存：
//! - 元数据来自 `<会话目录>/meta.json`（空会话以空 blob hash 标记，归档会话按 Kimi 等来源的
//!   惯例不列出，Grok 自己也不显示空会话）
//! - 正文来自 `<会话目录>/session.sqlite`：`ItemTable` 的 `agentHost:sessionManifest`
//!   给出根 blob hash 与 `manifestVersion`，消息 blob 位于 `cursorDiskKV` 的
//!   `agentKv:blob:<sha256>`，内容为 JSON 消息记录。根 blob 有两种布局：
//!   - v1（CLI）：protobuf，field 1 为有序消息 blob hash 列表；压缩前的历史在
//!     `summary_archives`（tag 13）/旧版 `summary_archive`（tag 11）指向的归档 blob 中，
//!     排在活跃窗口之前
//!   - v2（桌面版，`manifestVersion: 2`）：4 字节小端 JSON 头长度 + JSON 头 + scalars，
//!     头的 `promptPrefix`、`summarySlot` 与 `body: [start, end)` 区间按顺序给出消息
//!     hash，区间内每一行是 `cursorDiskKV` 的 `agentHost:prompt:<12 位补零 seq>`，
//!     值为 32 字节原始 hash；`archives` 行指向的压缩历史同样排在活跃窗口之前
//! - `sourcePath` 形如 `grokbuild-sqlite:<db 路径>#<session_id>`，与 1.x 的文件路径区分开
//! - 删除：仅 2.x CLI（`agent-host`）可在 CC Switch 中删除，删除前检查 `active_sessions.json`
//!   与 `session-writers/<id>.lock`，并级联删除子代理会话目录；会话目录全部删除后再清理
//!   transcript、`session-leases` 与 `data.sqlite` 中的会话级记录；桌面版（`agent-host-daemon`）
//!   仍拒绝第三方删除，提示在 Grok Build 中删除
//! - 工具结果失败判定优先看消息级 `providerOptions.cursor.highLevelToolCallResult.isError`，
//!   同时兼容 tool-result part 上的 `isError`；压缩摘要 carrier（`isSummary`）与
//!   `<system_notification>` 等合成消息整条按注入内容保留，不从中提取 `<user_query>`
//!
//! 只读访问：WAL 数据库无 `-shm` 时只读打开会 `SQLITE_CANTOPEN` / `SQLITE_READONLY`，
//! 此时按 agy 的方式回退 `immutable=1`；存在非空 `-wal` 时拒绝回退，避免读到未 checkpoint 的旧状态。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use prost::Message as _;
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::Value;

use crate::session_manager::model::{ContentRef, SessionBlock, ToolStatus};
use crate::session_manager::{SessionMessage, SessionMeta};

use super::blocks::{
    assign_turn_ids, large_text_block, thinking_block, tool_call_block, tool_result_block,
    ToolSource,
};
use super::utils::{
    extract_text, parse_timestamp_to_ms, truncate_summary, ScanStatus, TITLE_MAX_CHARS,
};

const HOST_SOURCE_PREFIX: &str = "grokbuild-sqlite:";

/// 2.x 存储根目录类型：CLI 用 `agent-host`，桌面版用 `agent-host-daemon`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostRootKind {
    Cli,
    Desktop,
}

impl HostRootKind {
    /// 该根下的会话是否可以由 `grok --resume <id>` 恢复。
    fn resumable(self) -> bool {
        matches!(self, Self::Cli)
    }

    /// 该根下的会话是否允许在 CC Switch 中第三方删除。
    fn deletable(self) -> bool {
        matches!(self, Self::Cli)
    }
}

const HOST_STORAGE_ROOTS: [(&str, HostRootKind); 2] = [
    ("agent-host", HostRootKind::Cli),
    ("agent-host-daemon", HostRootKind::Desktop),
];
/// 删除父会话时递归收集子代理会话的最大深度，防止异常注册表形成环。
const MAX_SUBAGENT_DEPTH: usize = 32;
/// 空 blob 的 SHA-256：空会话的 `latestRootBlobIdHex`，Grok 自己的列表同样不显示。
const EMPTY_BLOB_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const MANIFEST_KEY: &str = "agentHost:sessionManifest";
const BLOB_KEY_PREFIX: &str = "agentKv:blob:";
const BLOB_ID_BYTES: usize = 32;
const SUBAGENT_CHILD_PREFIX: &str = "agentHostDaemon:subagentChild:";
const EXEC_CONFIG_KEY_PREFIX: &str = "agentHostDaemon:execConfig:";
const REQUEST_CONTEXT_CACHE_OPT_IN_KEY_PREFIX: &str = "agentHostDaemon:requestContextCacheOptIn:";
const ANNOUNCED_SKILLS_KEY_PREFIX: &str = "agentHostDaemon:announcedSkills:";
const REQUESTED_MODEL_KEY_PREFIX: &str = "agentHostDaemon:requestedModel:";
const BLOB_ENCRYPTION_KEY_KEY_PREFIX: &str = "agentHostDaemon:blobEncryptionKey:";
const INHERITED_READ_ONLY_KEY_PREFIX: &str = "agentHostDaemon:inheritedReadOnly:";
const PENDING_READ_ONLY_KEY_PREFIX: &str = "agentHostDaemon:pendingReadOnly:";
const MEMORY_ENABLED_KEY_PREFIX: &str = "agentHostDaemon:memoryEnabled:";
const MEMORY_PRESENTED_KEY_PREFIX: &str = "agentHostDaemon:memoryPresented:";
const SEEDED_HISTORY_KEY_PREFIX: &str = "agentHostDaemon:seededHistory:";
const SESSION_DELETE_PENDING_KEY_PREFIX: &str = "agentHostDaemon:sessionDeletePending:";
const SESSION_CREATE_OWNER_KEY_PREFIX: &str = "agentHostDaemon:sessionCreateOwner:";
const SESSION_HOST_KEY_PREFIX: &str = "agentHostDaemon:sessionHost:";
const ANSWERED_QUESTION_KEY_PREFIX: &str = "agentHostDaemon:answeredQuestion:";
const SUBAGENT_INVOCATION_KEY_PREFIX: &str = "agentHostDaemon:subagentInvocation:";
const DATA_SQLITE_BUSY_TIMEOUT_MS: u64 = 5_000;
const SESSION_ITEM_EXACT_KEY_PREFIXES: [&str; 10] = [
    EXEC_CONFIG_KEY_PREFIX,
    REQUEST_CONTEXT_CACHE_OPT_IN_KEY_PREFIX,
    BLOB_ENCRYPTION_KEY_KEY_PREFIX,
    INHERITED_READ_ONLY_KEY_PREFIX,
    PENDING_READ_ONLY_KEY_PREFIX,
    MEMORY_ENABLED_KEY_PREFIX,
    MEMORY_PRESENTED_KEY_PREFIX,
    ANNOUNCED_SKILLS_KEY_PREFIX,
    SEEDED_HISTORY_KEY_PREFIX,
    SESSION_DELETE_PENDING_KEY_PREFIX,
];
const SESSION_ITEM_TREE_KEY_PREFIXES: [&str; 3] = [
    SUBAGENT_CHILD_PREFIX,
    SESSION_CREATE_OWNER_KEY_PREFIX,
    SESSION_HOST_KEY_PREFIX,
];
/// 线性布局（桌面版）的 manifest 版本号。
const LINEAR_MANIFEST_VERSION: u64 = 2;
/// 线性布局根 blob：4 字节小端 JSON 头长度 + JSON 头 + scalars。
const ROOT_HEADER_LENGTH_BYTES: usize = 4;
const LINEAR_ROOT_VERSION: u32 = 1;
const PROMPT_ROW_PREFIX: &str = "agentHost:prompt:";
const ARCHIVES_ROW_PREFIX: &str = "agentHost:archives:";
/// 归档列表行固定部分：32 字节 archiveId + u16 LE slotCount + 4+4 字节 replaced 区间。
const ARCHIVE_ROW_FIXED_BYTES: usize = BLOB_ID_BYTES + 2 + 4 + 4;
/// 线性布局列表区间上限：防御损坏根头给出超大范围时逐行查询。
const MAX_LINEAR_LIST_ROWS: u32 = 1_000_000;

const USER_QUERY_OPEN: &str = "<user_query>";
const USER_QUERY_CLOSE: &str = "</user_query>";
/// 整条都是压缩摘要或合成通知的用户消息前缀：即使正文里出现 `<user_query>` 也不提取。
/// `providerOptions.cursor.isSummary` 为 true 的压缩摘要 carrier 同样整条注入。
const SYNTHETIC_USER_PREFIXES: [&str; 3] = [
    "[Previous conversation summary]",
    "<system_notification>",
    "<conversation_summary>",
];
/// 2.x 用户消息里的注入包装前缀：不含 `<user_query>` 时整条按注入内容保留、默认隐藏。
const INJECTED_USER_PREFIXES: [&str; 8] = [
    "<user_info>",
    "<system_reminder>",
    "<system-reminder>",
    "<attached_files>",
    "<agent_skills>",
    "[Previous conversation summary]",
    "<system_notification>",
    "<conversation_summary>",
];

/// 只解码需要的字段；其余字段按未知字段跳过，降低对 Grok 版本的耦合。
#[derive(Clone, PartialEq, prost::Message)]
struct ConversationRoot {
    #[prost(bytes = "vec", repeated, tag = "1")]
    message_blobs: Vec<Vec<u8>>,
    /// 旧版单归档字段，仅在 `summary_archives` 为空时兼容使用。
    #[prost(bytes = "vec", optional, tag = "11")]
    summary_archive: Option<Vec<u8>>,
    #[prost(bytes = "vec", repeated, tag = "13")]
    summary_archives: Vec<Vec<u8>>,
}

/// 上下文压缩归档：`summarized_messages` 是压缩前消息 blob hash 的有序列表。
#[derive(Clone, PartialEq, prost::Message)]
struct ConversationSummaryArchive {
    #[prost(bytes = "vec", repeated, tag = "1")]
    summarized_messages: Vec<Vec<u8>>,
}

/// 线性布局（`manifestVersion: 2`）的根 blob JSON 头；只取消息顺序相关的字段，
/// `turns`/`lastTurn` 是轮次状态，与消息展示无关。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinearRootHeader {
    version: u32,
    #[serde(default)]
    prompt_prefix: Vec<String>,
    #[serde(default)]
    summary_slot: Vec<String>,
    #[serde(default)]
    archives: [u32; 2],
    body: [u32; 2],
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostMeta {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    created_at_ms: Option<Value>,
    #[serde(default, rename = "createdAt")]
    created_at: Option<Value>,
    #[serde(default)]
    updated_at_ms: Option<Value>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    is_archived: Option<bool>,
    #[serde(default)]
    workspace_paths: Vec<String>,
    #[serde(default)]
    latest_root_blob_id_hex: Option<String>,
}

/// 2.x 会话根目录（`<grok config>/agent-host{,-daemon}/sessions`）。
/// 与 1.x 的 `session_roots()` 分开，避免 1.x 用量收集器扫到 2.x 目录。
fn host_session_roots() -> Vec<(PathBuf, HostRootKind)> {
    let config_dir = crate::grok_config::get_grok_config_dir();
    HOST_STORAGE_ROOTS
        .iter()
        .map(|(name, kind)| (config_dir.join(name).join("sessions"), *kind))
        .collect()
}

pub(crate) fn is_host_source(source: &str) -> bool {
    source.starts_with(HOST_SOURCE_PREFIX)
}

/// 拆 `grokbuild-sqlite:<db_path>#<session_id>`；`#` 分隔，路径可含冒号/空格/中文。
fn parse_host_source(source: &str) -> Option<(PathBuf, String)> {
    let rest = source.strip_prefix(HOST_SOURCE_PREFIX)?;
    let (db_path, session_id) = rest.rsplit_once('#')?;
    (!db_path.is_empty() && !session_id.is_empty())
        .then(|| (PathBuf::from(db_path), session_id.to_string()))
}

pub(crate) fn host_source(db: &Path, session_id: &str) -> String {
    format!("{HOST_SOURCE_PREFIX}{}#{session_id}", db.display())
}

/// 校验 2.x 会话源：必须是 `session.sqlite`，目录名等于会话 ID，`sessions` 目录位于
/// 某个 2.x 存储根内（规范化后比较，解析符号链接）。
pub(crate) fn validate_host_source(
    source: &str,
) -> Result<(PathBuf, String, HostRootKind), String> {
    let (db, session_id) = parse_host_source(source)
        .ok_or_else(|| format!("Invalid Grok Build 2.x session source: {source}"))?;
    let db = crate::session_manager::canonicalize_existing_path(&db, "session database")?;
    let invalid = |what: &str, path: &Path| -> String {
        format!("Unexpected Grok Build 2.x {what}: {}", path.display())
    };
    if db.file_name().and_then(|name| name.to_str()) != Some("session.sqlite") {
        return Err(invalid("session database", &db));
    }
    let session_dir = db
        .parent()
        .ok_or_else(|| invalid("session database", &db))?;
    if session_dir.file_name().and_then(|name| name.to_str()) != Some(session_id.as_str()) {
        return Err(format!(
            "Grok Build 2.x session directory does not match session ID: {}",
            session_dir.display()
        ));
    }
    let sessions_dir = session_dir
        .parent()
        .ok_or_else(|| invalid("session database", &db))?;
    if sessions_dir.file_name().and_then(|name| name.to_str()) != Some("sessions") {
        return Err(invalid("session location", sessions_dir));
    }
    let mut saw_existing_root = false;
    for (root, kind) in host_session_roots() {
        if !root.exists() {
            continue;
        }
        saw_existing_root = true;
        if root.canonicalize().ok().as_deref() == Some(sessions_dir) {
            return Ok((db, session_id, kind));
        }
    }
    if !saw_existing_root {
        return Err("Grok Build 2.x session root not found".to_string());
    }
    Err(format!(
        "Grok Build 2.x session source is outside the session roots: {}",
        db.display()
    ))
}

// ─── SQLite 打开 ──────────────────────────────────────────────────────────

fn wal_sibling_path(path: &Path) -> PathBuf {
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    PathBuf::from(wal)
}

fn has_nonempty_wal(path: &Path) -> bool {
    let wal_nonempty = |db: &Path| match fs::metadata(wal_sibling_path(db)) {
        Ok(meta) => meta.len() > 0,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    };
    wal_nonempty(path)
        || path
            .canonicalize()
            .ok()
            .filter(|canonical| canonical != path)
            .is_some_and(|canonical| wal_nonempty(&canonical))
}

fn probe_host_db(conn: Connection) -> rusqlite::Result<Connection> {
    let _ = conn.busy_timeout(Duration::from_millis(500));
    conn.prepare("SELECT 1 FROM sqlite_master LIMIT 1")?;
    Ok(conn)
}

/// 只读打开 2.x 会话数据库；无 `-shm` 的 WAL 库在只读打开失败且不存在非空 `-wal`
/// 时回退 `immutable=1`（模仿 `providers/agy.rs` 的 `open_db`）。
pub(crate) fn open_host_db(path: &Path) -> Result<Connection, String> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    match Connection::open_with_flags(path, flags).and_then(probe_host_db) {
        Ok(conn) => return Ok(conn),
        // 不同 SQLite 构建下分别报 CANTOPEN / READONLY：确认没有非空 `-wal`
        //（无未 checkpoint 数据）才允许 immutable 回退
        Err(rusqlite::Error::SqliteFailure(err, _))
            if matches!(
                err.code,
                rusqlite::ErrorCode::CannotOpen | rusqlite::ErrorCode::ReadOnly
            ) => {}
        Err(error) => return Err(format!("无法打开 Grok Build 2.x 会话数据库: {error}")),
    }
    if has_nonempty_wal(path) {
        return Err("Grok Build 2.x 会话正在写入，请稍后重试".to_string());
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(path)
    };
    let mut uri = url::Url::from_file_path(&abs).map_err(|_| "会话数据库路径无效".to_string())?;
    uri.set_query(Some("immutable=1"));
    Connection::open_with_flags(uri.as_str(), flags | OpenFlags::SQLITE_OPEN_URI)
        .and_then(probe_host_db)
        .map_err(|error| format!("无法打开 Grok Build 2.x 会话数据库: {error}"))
}

// ─── 列表扫描 ─────────────────────────────────────────────────────────────

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let mut sessions = Vec::new();
    for (root, kind) in host_session_roots() {
        let hidden = hidden_subagent_ids(&root);
        scan_root(&root, &hidden, kind, &mut sessions, status);
    }
    sessions
}

fn scan_root(
    root: &Path,
    hidden: &HashSet<String>,
    kind: HostRootKind,
    sessions: &mut Vec<SessionMeta>,
    status: &mut ScanStatus,
) {
    for entry in status.entries(root) {
        // `file_type()` 不跟随符号链接：symlink 目录直接跳过
        if !entry.file_type().map(|ty| ty.is_dir()).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        let Some(dir_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !hidden.contains(dir_name) {
            if let Some(meta) = parse_session_dir(&path, dir_name, kind, status) {
                sessions.push(meta);
            }
        }
    }
}

fn parse_session_dir(
    dir: &Path,
    dir_name: &str,
    kind: HostRootKind,
    status: &mut ScanStatus,
) -> Option<SessionMeta> {
    let meta_path = dir.join("meta.json");
    status.metadata(&meta_path)?;
    let text = status.record(fs::read_to_string(&meta_path))?;
    let meta: HostMeta = match serde_json::from_str(&text) {
        Ok(meta) => meta,
        Err(error) => {
            status.incomplete = true;
            log::debug!(
                "Grok Build 2.x 会话元数据解析失败 {}: {error}",
                meta_path.display()
            );
            return None;
        }
    };
    let session_id = meta
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(dir_name);
    if session_id != dir_name {
        log::debug!(
            "Grok Build 2.x 会话目录名与元数据不一致，跳过: {} != {}",
            dir_name,
            session_id
        );
        return None;
    }
    // 归档会话与空会话不列出（与 Kimi、MiniMax Code 的归档隐藏口径一致）
    if meta.is_archived == Some(true)
        || meta.latest_root_blob_id_hex.as_deref().map(str::trim) == Some(EMPTY_BLOB_SHA256)
    {
        return None;
    }
    let db_path = dir.join("session.sqlite");
    status.metadata(&db_path)?;

    let title = meta
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string)
        .or_else(|| {
            fs::read_to_string(dir.join("grok-manual-title"))
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|title| !title.is_empty())
        })
        .map(|title| truncate_summary(&title, TITLE_MAX_CHARS));
    let project_dir = meta
        .workspace_paths
        .iter()
        .map(|path| path.trim())
        .find(|path| !path.is_empty())
        .map(str::to_string);
    let created_at = meta
        .created_at_ms
        .as_ref()
        .or(meta.created_at.as_ref())
        .and_then(parse_timestamp_to_ms);
    let updated_at = meta.updated_at_ms.as_ref().and_then(parse_timestamp_to_ms);
    let mark_active = fs::read_to_string(dir.join("grok-last-active-at"))
        .ok()
        .and_then(|text| parse_timestamp_to_ms(&Value::String(text.trim().to_string())));
    let file_modified = fs::metadata(&meta_path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64);
    let last_active_at = updated_at
        .into_iter()
        .chain(mark_active)
        .max()
        .or(file_modified)
        .or(created_at);

    Some(SessionMeta {
        provider_id: "grokbuild".to_string(),
        session_id: session_id.to_string(),
        title,
        summary: None,
        project_dir,
        created_at,
        last_active_at,
        source_path: Some(host_source(&db_path, session_id)),
        resume_command: kind
            .resumable()
            .then(|| format!("grok --resume {session_id}")),
    })
}

/// 子代理会话也有独立的 `sessions/<child-id>/` 目录：从同级 `data.sqlite` 的
/// `agentHostDaemon:subagentChild:<parent>:<call>` 键收集，读取失败时用
/// `projects/*/agent-transcripts/*/subagents/<child>.jsonl` 文件名兜底。
fn hidden_subagent_ids(sessions_root: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();
    let Some(storage) = sessions_root.parent() else {
        return ids;
    };
    let data = storage.join("data.sqlite");
    if data.is_file() {
        match open_host_db(&data) {
            Ok(conn) => {
                let query = format!(
                    "SELECT value FROM ItemTable WHERE key LIKE '{SUBAGENT_CHILD_PREFIX}%'"
                );
                let rows = conn
                    .prepare(&query)
                    .and_then(|mut stmt| {
                        stmt.query_map([], |row| row.get::<_, SqlValue>(0))?
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })
                    .unwrap_or_default();
                ids.extend(rows.into_iter().filter_map(|value| {
                    let text = sql_value_text(value)?;
                    match serde_json::from_str::<Value>(text.trim()).ok()? {
                        Value::String(id) if !id.is_empty() => Some(id),
                        _ => None,
                    }
                }));
            }
            Err(error) => {
                log::debug!("读取 Grok Build 2.x 子代理注册表失败，改用 transcript 兜底: {error}");
            }
        }
    }
    collect_subagent_transcripts(&storage.join("projects"), &mut ids, 0);
    ids
}

fn collect_subagent_transcripts(dir: &Path, ids: &mut HashSet<String>, depth: usize) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().map(|ty| ty.is_dir()).unwrap_or(false) {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) != Some("subagents") {
            collect_subagent_transcripts(&path, ids, depth + 1);
            continue;
        }
        if let Ok(files) = fs::read_dir(&path) {
            ids.extend(files.flatten().filter_map(|file| {
                let path = file.path();
                (path.extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
                    .then(|| path.file_stem().and_then(|stem| stem.to_str()))
                    .flatten()
                    .filter(|stem| !stem.is_empty())
                    .map(str::to_string)
            }));
        }
    }
}

// ─── 删除 ─────────────────────────────────────────────────────────────────

/// 删除 2.x CLI（`agent-host`）会话目录，并级联删除关联子代理会话目录。
/// 桌面版（`agent-host-daemon`）仍拒绝第三方删除，提示在 Grok Build 中删除。
///
/// 删除任何文件前完成全部预检：meta 会话 ID、`active_sessions.json`、
/// `session-writers/<id>.lock` 非阻塞锁探活、子代理注册表与路径安全校验。
pub(crate) fn delete_session(session_id: &str, source: &str) -> Result<bool, String> {
    let (db, ref_session_id, kind) = validate_host_source(source)?;
    if ref_session_id != session_id {
        return Err(format!(
            "Grok Build 2.x session ID mismatch: expected {session_id}, found {ref_session_id}"
        ));
    }
    if !kind.deletable() {
        return Err(
            "Delete this session in Grok Build so its database and subagent records stay consistent"
                .into(),
        );
    }
    let session_dir = db
        .parent()
        .ok_or_else(|| format!("Invalid Grok Build 2.x session database: {}", db.display()))?;
    let sessions_dir = session_dir
        .parent()
        .ok_or_else(|| format!("Invalid Grok Build 2.x session location: {}", db.display()))?;
    let storage = sessions_dir
        .parent()
        .ok_or_else(|| format!("Invalid Grok Build 2.x session storage: {}", db.display()))?;

    validate_host_meta_session_id(session_dir, session_id)?;

    // 收集父会话及所有后代子代理会话目录（BFS 按层展开，删除时逆序先删后代）。
    let mut targets: Vec<(String, PathBuf, usize)> =
        vec![(session_id.to_string(), session_dir.to_path_buf(), 0)];
    let mut seen: HashSet<String> = HashSet::from([session_id.to_string()]);
    let mut cursor = 0;
    while cursor < targets.len() {
        let (parent_id, _, depth) = targets[cursor].clone();
        cursor += 1;
        if depth >= MAX_SUBAGENT_DEPTH {
            let children = subagent_entry_ids(storage, &parent_id)?;
            if !children.is_empty() {
                return Err(
                    "Grok Build 2.x subagent session chain is too deep to delete safely".into(),
                );
            }
            continue;
        }
        let children = subagent_entry_ids(storage, &parent_id)?;
        for child_id in children {
            if !is_safe_session_id(&child_id) {
                return Err(format!(
                    "Refusing to delete Grok Build 2.x subagent session with invalid ID: {child_id}"
                ));
            }
            if !seen.insert(child_id.clone()) {
                continue;
            }
            let child_dir = sessions_dir.join(&child_id);
            let metadata = match fs::symlink_metadata(&child_dir) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(format!(
                        "Cannot inspect Grok Build 2.x subagent session {}: {error}",
                        child_dir.display()
                    ));
                }
            };
            // 符号链接不跟随、不删除；它不是本模块管理的会话目录。
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                log::warn!(
                    "Skipping Grok Build 2.x subagent session path that is not a regular directory: {}",
                    child_dir.display()
                );
                continue;
            }
            targets.push((child_id, child_dir, depth + 1));
        }
    }

    // 活跃会话与 writer 锁必须在删除前全部检查；锁句柄保留到目录删除完成。
    let mut writer_locks = Vec::new();
    for (id, dir, _) in &targets {
        if active_sessions_contains(dir, id)? {
            return Err(
                "This session is open in Grok Build. Close it there before deleting".into(),
            );
        }
        if let Some(lock) = lock_session_writer(storage, id)? {
            writer_locks.push(lock);
        }
    }

    // 目录删除后仍需用 execConfig 定位 transcript；先读取并容忍单条记录损坏。
    let target_ids: Vec<String> = targets.iter().map(|(id, _, _)| id.clone()).collect();
    let exec_configs = read_session_exec_configs(storage, &target_ids);

    for (id, dir, _) in targets.iter().rev() {
        match fs::remove_dir_all(dir) {
            Ok(()) => log::debug!(
                "Deleted Grok Build 2.x session directory {id}: {}",
                dir.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                log::debug!(
                    "Grok Build 2.x session directory {id} was already removed: {}",
                    dir.display()
                );
            }
            Err(error) => {
                return Err(format!(
                    "Failed to delete Grok Build 2.x session directory {}: {error}",
                    dir.display()
                ));
            }
        }
    }

    let mut files_clean = true;
    for id in &target_ids {
        let lease_path = session_lease_path(storage, id);
        if let Err(error) = remove_file_if_exists(&lease_path) {
            files_clean = false;
            log::warn!(
                "Failed to remove Grok Build 2.x session lease {}: {error}",
                lease_path.display()
            );
        }
    }
    if !cleanup_session_transcripts(storage, &target_ids, &exec_configs) {
        files_clean = false;
    }

    // writer 锁句柄一直保留到 lease 与 transcript 清理完成，避免 Grok 在清理中途重新打开会话。
    drop(writer_locks);
    for (id, _, _) in &targets {
        let lock_path = session_writer_lock_path(storage, id);
        if let Err(error) = remove_file_if_exists(&lock_path) {
            files_clean = false;
            log::warn!(
                "Failed to remove Grok Build 2.x session writer lock {}: {error}",
                lock_path.display()
            );
        }
    }

    // data.sqlite 记录最后清理：会话目录、锁、lease、transcript 都处理完后再删除，
    // 避免元数据先消失导致残留文件失去定位信息。
    let data_db = storage.join("data.sqlite");
    if files_clean && data_db.is_file() {
        if let Err(error) = cleanup_data_sqlite_records(&data_db, &target_ids) {
            log::warn!(
                "Failed to clean Grok Build 2.x session records in {}: {error}",
                data_db.display()
            );
        }
    } else if !files_clean {
        log::warn!(
            "Skipping Grok Build 2.x data.sqlite record cleanup because session file cleanup was incomplete"
        );
    }
    Ok(true)
}

#[derive(Clone, Debug)]
struct SessionExecLocation {
    project_dir: PathBuf,
    root_session_id: Option<String>,
}

/// 删除前读取各目标的 execConfig，用于定位 transcript；记录缺失或损坏时返回空并继续。
fn read_session_exec_configs(
    storage: &Path,
    target_ids: &[String],
) -> HashMap<String, SessionExecLocation> {
    let mut locations = HashMap::new();
    let data_db = storage.join("data.sqlite");
    if !data_db.is_file() {
        return locations;
    }
    let conn = match open_host_db(&data_db) {
        Ok(conn) => conn,
        Err(error) => {
            log::debug!(
                "Cannot read Grok Build 2.x execConfig from {}: {error}",
                data_db.display()
            );
            return locations;
        }
    };
    for id in target_ids {
        let key = format!("{EXEC_CONFIG_KEY_PREFIX}{id}");
        match query_cell(&conn, "ItemTable", &key) {
            Ok(Some(value)) => {
                let Some(text) = sql_value_text(value) else {
                    log::debug!("Invalid Grok Build 2.x execConfig value for {id}");
                    continue;
                };
                match parse_session_exec_location(&text) {
                    Some(location) => {
                        locations.insert(id.clone(), location);
                    }
                    None => log::debug!("Invalid Grok Build 2.x execConfig JSON for {id}"),
                }
            }
            Ok(None) => {}
            Err(error) => {
                log::debug!("Cannot read Grok Build 2.x execConfig for {id}: {error}");
                return locations;
            }
        }
    }
    locations
}

fn parse_session_exec_location(raw: &str) -> Option<SessionExecLocation> {
    let value: Value = serde_json::from_str(raw.trim()).ok()?;
    let project_dir = value
        .get("projectDir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())?;
    let root_session_id = value.get("parent").and_then(|parent| {
        ["rootSessionId", "parentSessionId"].iter().find_map(|key| {
            parent
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
        })
    });
    Some(SessionExecLocation {
        project_dir: PathBuf::from(project_dir),
        root_session_id,
    })
}

fn session_lease_path(storage: &Path, session_id: &str) -> PathBuf {
    storage
        .join("session-leases")
        .join(format!("{session_id}.lock"))
}

fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// transcript 必须位于 `<storage>/projects/<单级项目目录>` 下，解析符号链接后仍满足。
fn canonical_transcript_project_dir(storage: &Path, project_dir: &Path) -> Option<PathBuf> {
    let projects = storage.join("projects");
    let canonical_projects = projects.canonicalize().ok()?;
    let canonical = project_dir.canonicalize().ok()?;
    if canonical.parent() != Some(canonical_projects.as_path()) {
        log::warn!(
            "Skipping Grok Build 2.x transcript project outside {}: {}",
            canonical_projects.display(),
            project_dir.display()
        );
        return None;
    }
    Some(canonical)
}

fn remove_transcript_path(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => {
            log::warn!(
                "Cannot inspect Grok Build 2.x transcript path {}: {error}",
                path.display()
            );
            false
        }
        Ok(metadata) if metadata.file_type().is_symlink() => {
            log::warn!(
                "Skipping Grok Build 2.x transcript path that is a symlink: {}",
                path.display()
            );
            true
        }
        Ok(metadata) if metadata.is_dir() => match fs::remove_dir_all(path) {
            Ok(()) => true,
            Err(error) => {
                log::warn!(
                    "Failed to remove Grok Build 2.x transcript directory {}: {error}",
                    path.display()
                );
                false
            }
        },
        Ok(_) => match fs::remove_file(path) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => {
                log::warn!(
                    "Failed to remove Grok Build 2.x transcript file {}: {error}",
                    path.display()
                );
                false
            }
        },
    }
}

fn cleanup_primary_transcript(transcripts: &Path, session_id: &str, clean: &mut bool) {
    if !remove_transcript_path(&transcripts.join(session_id)) {
        *clean = false;
    }
    for ext in ["jsonl", "txt"] {
        if !remove_transcript_path(&transcripts.join(format!("{session_id}.{ext}"))) {
            *clean = false;
        }
    }
}

fn cleanup_subagent_transcript(
    transcripts: &Path,
    root_id: &str,
    child_id: &str,
    clean: &mut bool,
) {
    let root_dir = transcripts.join(root_id);
    match fs::symlink_metadata(&root_dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            log::warn!(
                "Cannot inspect Grok Build 2.x transcript directory {}: {error}",
                root_dir.display()
            );
            *clean = false;
            return;
        }
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            log::warn!(
                "Skipping Grok Build 2.x transcript directory that is not a regular directory: {}",
                root_dir.display()
            );
            return;
        }
        Ok(_) => {}
    }
    let subagents = root_dir.join("subagents");
    match fs::symlink_metadata(&subagents) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            log::warn!(
                "Cannot inspect Grok Build 2.x subagent transcript directory {}: {error}",
                subagents.display()
            );
            *clean = false;
            return;
        }
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            log::warn!(
                "Skipping Grok Build 2.x subagent transcript directory that is not a regular directory: {}",
                subagents.display()
            );
            return;
        }
        Ok(_) => {}
    }
    if !remove_transcript_path(&subagents.join(child_id)) {
        *clean = false;
    }
    for ext in ["jsonl", "txt"] {
        if !remove_transcript_path(&subagents.join(format!("{child_id}.{ext}"))) {
            *clean = false;
        }
    }
}

/// execConfig 缺失时按会话 ID 在所有项目的 transcript 目录中做精确匹配；
/// 所有遍历都不跟随符号链接。
fn scan_project_transcripts_for_target(storage: &Path, target_id: &str, clean: &mut bool) {
    let Ok(entries) = fs::read_dir(storage.join("projects")) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let transcripts_dir = entry.path().join("agent-transcripts");
        match fs::symlink_metadata(&transcripts_dir) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            _ => continue,
        }
        cleanup_primary_transcript(&transcripts_dir, target_id, clean);
        let Ok(roots) = fs::read_dir(&transcripts_dir) else {
            continue;
        };
        for root in roots.flatten() {
            let Ok(root_type) = root.file_type() else {
                continue;
            };
            if !root_type.is_dir() {
                continue;
            }
            cleanup_subagent_transcript(
                &transcripts_dir,
                &root.file_name().to_string_lossy(),
                target_id,
                clean,
            );
        }
    }
}

fn cleanup_session_transcripts(
    storage: &Path,
    target_ids: &[String],
    exec_configs: &HashMap<String, SessionExecLocation>,
) -> bool {
    let mut clean = true;
    for id in target_ids {
        if !is_safe_session_id(id) {
            log::warn!("Skipping Grok Build 2.x transcript cleanup for unsafe session ID: {id}");
            continue;
        }
        let Some(location) = exec_configs.get(id) else {
            scan_project_transcripts_for_target(storage, id, &mut clean);
            continue;
        };
        let Some(project_dir) = canonical_transcript_project_dir(storage, &location.project_dir)
        else {
            continue;
        };
        let transcripts = project_dir.join("agent-transcripts");
        match fs::symlink_metadata(&transcripts) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                log::warn!(
                    "Skipping Grok Build 2.x transcript root that is not a regular directory: {}",
                    transcripts.display()
                );
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                log::warn!(
                    "Cannot inspect Grok Build 2.x transcript root {}: {error}",
                    transcripts.display()
                );
                clean = false;
                continue;
            }
        }
        let root = location.root_session_id.as_deref();
        let is_subagent = root.is_some_and(|root| root != id);
        if is_subagent {
            let Some(root) = root.filter(|root| is_safe_session_id(root)) else {
                log::warn!(
                    "Skipping Grok Build 2.x subagent transcript cleanup for {id}: invalid root session ID"
                );
                continue;
            };
            cleanup_subagent_transcript(&transcripts, root, id, &mut clean);
        } else {
            cleanup_primary_transcript(&transcripts, id, &mut clean);
        }
    }
    clean
}

#[derive(Clone, PartialEq, prost::Message)]
struct DurableSubagentInvocationRecord {
    #[prost(string, tag = "1")]
    parent_session_id: String,
    #[prost(string, tag = "2")]
    root_session_id: String,
    #[prost(string, tag = "3")]
    parent_tool_call_id: String,
    #[prost(string, tag = "4")]
    child_session_id: String,
}

fn sql_value_bytes(value: SqlValue) -> Option<Vec<u8>> {
    match value {
        SqlValue::Blob(bytes) => Some(bytes),
        SqlValue::Text(text) => Some(text.into_bytes()),
        _ => None,
    }
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
        [table],
        |_| Ok(()),
    )
    .optional()
    .map(|row| row.is_some())
    .map_err(|error| format!("Cannot inspect Grok Build 2.x data.sqlite: {error}"))
}

fn delete_exact_data_key(conn: &Connection, table: &str, key: &str) -> rusqlite::Result<()> {
    conn.execute(&format!("DELETE FROM {table} WHERE key = ?1"), [key])?;
    Ok(())
}

/// 候选 key 的查询范围上界：前缀都以 ASCII `:` 结尾，递增末字节即可得到开区间上界。
fn prefix_upper_bound(prefix: &str) -> String {
    let mut bytes = prefix.as_bytes().to_vec();
    if let Some(last) = bytes.last_mut() {
        if *last < u8::MAX {
            *last += 1;
            if let Ok(bound) = String::from_utf8(bytes) {
                return bound;
            }
        }
    }
    format!("{prefix}\u{10ffff}")
}

/// 先按前缀查出候选 key，再逐个用 `key = ?` 等值删除，避免用范围条件直接删除。
fn delete_data_keys_with_prefix(
    conn: &Connection,
    table: &str,
    prefix: &str,
) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(&format!(
        "SELECT key FROM {table} WHERE key >= ?1 AND key < ?2"
    ))?;
    let keys = stmt
        .query_map(
            rusqlite::params![prefix, prefix_upper_bound(prefix)],
            |row| row.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for key in keys {
        delete_exact_data_key(conn, table, &key)?;
    }
    Ok(())
}

fn cleanup_subagent_invocation_rows(
    conn: &Connection,
    target_ids: &HashSet<&str>,
) -> rusqlite::Result<()> {
    let mut stmt =
        conn.prepare("SELECT key, value FROM cursorDiskKV WHERE substr(key, 1, length(?1)) = ?1")?;
    let rows = stmt
        .query_map([SUBAGENT_INVOCATION_KEY_PREFIX], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, SqlValue>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for (key, value) in rows {
        let rest = key
            .strip_prefix(SUBAGENT_INVOCATION_KEY_PREFIX)
            .unwrap_or_default();
        let mut parts = rest.splitn(3, ':');
        let parent = parts.next().unwrap_or_default();
        let root = parts.next().unwrap_or_default();
        let tool = parts.next().unwrap_or_default();
        let key_matches = !parent.is_empty()
            && !root.is_empty()
            && !tool.is_empty()
            && (target_ids.contains(parent) || target_ids.contains(root));
        let value_matches = sql_value_bytes(value)
            .and_then(|bytes| DurableSubagentInvocationRecord::decode(bytes.as_slice()).ok())
            .is_some_and(|record| target_ids.contains(record.child_session_id.as_str()));
        if key_matches || value_matches {
            delete_exact_data_key(conn, "cursorDiskKV", &key)?;
        }
    }
    Ok(())
}

/// 仅在会话目录、writer 锁、lease、transcript 均处理完成后清理 `data.sqlite`。
/// 使用短 `BEGIN IMMEDIATE` 事务 + busy_timeout；所有删除均为 `key = ?` 等值删除，
/// 与 Grok 自身 `finishSessionDeleteRecords` 清理的会话级键保持一致；不修改 journal mode、
/// 不 checkpoint 也不触碰 `-wal/-shm`；失败时回滚并保留记录，不影响已完成文件删除。
fn cleanup_data_sqlite_records(data_db: &Path, target_ids: &[String]) -> Result<(), String> {
    if target_ids.is_empty() {
        return Ok(());
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut conn = Connection::open_with_flags(data_db, flags)
        .map_err(|error| format!("Cannot open {}: {error}", data_db.display()))?;
    conn.busy_timeout(Duration::from_millis(DATA_SQLITE_BUSY_TIMEOUT_MS))
        .map_err(|error| format!("Cannot set busy timeout for {}: {error}", data_db.display()))?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| {
            format!(
                "Cannot start cleanup transaction in {}: {error}",
                data_db.display()
            )
        })?;
    let has_items = table_exists(&tx, "ItemTable")?;
    let has_kv = table_exists(&tx, "cursorDiskKV")?;

    if has_items {
        for id in target_ids {
            for prefix in SESSION_ITEM_EXACT_KEY_PREFIXES {
                delete_exact_data_key(&tx, "ItemTable", &format!("{prefix}{id}"))
                    .map_err(|error| format!("Cannot clean ItemTable for {id}: {error}"))?;
            }
            for prefix in SESSION_ITEM_TREE_KEY_PREFIXES {
                delete_data_keys_with_prefix(&tx, "ItemTable", &format!("{prefix}{id}:"))
                    .map_err(|error| format!("Cannot clean ItemTable for {id}: {error}"))?;
            }
        }
    }
    if has_kv {
        let target_set: HashSet<&str> = target_ids.iter().map(String::as_str).collect();
        for id in target_ids {
            delete_exact_data_key(
                &tx,
                "cursorDiskKV",
                &format!("{REQUESTED_MODEL_KEY_PREFIX}{id}"),
            )
            .map_err(|error| format!("Cannot clean cursorDiskKV for {id}: {error}"))?;
            delete_data_keys_with_prefix(
                &tx,
                "cursorDiskKV",
                &format!("{ANSWERED_QUESTION_KEY_PREFIX}{id}:"),
            )
            .map_err(|error| format!("Cannot clean cursorDiskKV for {id}: {error}"))?;
        }
        cleanup_subagent_invocation_rows(&tx, &target_set)
            .map_err(|error| format!("Cannot clean subagent invocation records: {error}"))?;
    }
    tx.commit().map_err(|error| {
        format!(
            "Cannot commit cleanup transaction in {}: {error}",
            data_db.display()
        )
    })
}

fn validate_host_meta_session_id(session_dir: &Path, session_id: &str) -> Result<(), String> {
    let meta_path = session_dir.join("meta.json");
    if !meta_path.is_file() {
        return Ok(());
    }
    let raw = fs::read_to_string(&meta_path).map_err(|error| {
        format!(
            "Failed to read Grok Build 2.x session metadata {}: {error}",
            meta_path.display()
        )
    })?;
    let meta: HostMeta = serde_json::from_str(&raw).map_err(|error| {
        format!(
            "Failed to parse Grok Build 2.x session metadata {}: {error}",
            meta_path.display()
        )
    })?;
    if let Some(recorded) = meta
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        if recorded != session_id {
            return Err(format!(
                "Grok Build 2.x session ID mismatch: expected {session_id}, found {recorded}"
            ));
        }
    }
    Ok(())
}

fn is_safe_session_id(session_id: &str) -> bool {
    if session_id.is_empty() || session_id.contains(['/', '\\', '\0']) {
        return false;
    }
    let mut components = Path::new(session_id).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

/// 读取 `<storage>/data.sqlite` 中指向自子代理会话的 ID；数据库不存在时回退
/// `projects/*/agent-transcripts/<parent>/subagents/*.jsonl` 文件名。
fn subagent_entry_ids(storage: &Path, parent_id: &str) -> Result<Vec<String>, String> {
    let data = storage.join("data.sqlite");
    let mut ids = Vec::new();
    if data.is_file() {
        let conn = open_host_db(&data).map_err(|error| {
            format!(
                "Cannot verify Grok Build 2.x subagent sessions via {}: {error}",
                data.display()
            )
        })?;
        let prefix = format!("{SUBAGENT_CHILD_PREFIX}{parent_id}:");
        let rows = conn
            .prepare("SELECT key, value FROM ItemTable WHERE key LIKE ?1")
            .and_then(|mut stmt| {
                stmt.query_map([format!("{SUBAGENT_CHILD_PREFIX}%")], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, SqlValue>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|error| {
                format!(
                    "Cannot read Grok Build 2.x subagent registry {}: {error}",
                    data.display()
                )
            })?;
        for (key, value) in rows {
            if !key.starts_with(&prefix) {
                continue;
            }
            let text = sql_value_text(value).ok_or_else(|| {
                format!("Invalid Grok Build 2.x subagent registry value for {key}")
            })?;
            let value: Value = serde_json::from_str(text.trim()).map_err(|error| {
                format!("Invalid Grok Build 2.x subagent registry JSON for {key}: {error}")
            })?;
            let child = value.as_str().ok_or_else(|| {
                format!("Invalid Grok Build 2.x subagent registry entry for {key}")
            })?;
            if !child.is_empty() && !ids.iter().any(|id| id == child) {
                ids.push(child.to_string());
            }
        }
        return Ok(ids);
    }
    collect_subagent_transcript_ids(&storage.join("projects"), parent_id, &mut ids, 0);
    ids.sort();
    ids.dedup();
    Ok(ids)
}

fn collect_subagent_transcript_ids(
    dir: &Path,
    parent_id: &str,
    ids: &mut Vec<String>,
    depth: usize,
) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().map(|ty| ty.is_dir()).unwrap_or(false) {
            continue;
        }
        let is_parent_subagents = path.file_name().and_then(|name| name.to_str())
            == Some("subagents")
            && path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str())
                == Some(parent_id);
        if is_parent_subagents {
            if let Ok(files) = fs::read_dir(&path) {
                ids.extend(files.flatten().filter_map(|file| {
                    let path = file.path();
                    (path.extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
                        .then(|| path.file_stem().and_then(|stem| stem.to_str()))
                        .flatten()
                        .filter(|stem| !stem.is_empty())
                        .map(str::to_string)
                }));
            }
        } else {
            collect_subagent_transcript_ids(&path, parent_id, ids, depth + 1);
        }
    }
}

fn session_writer_lock_path(storage: &Path, session_id: &str) -> PathBuf {
    storage
        .join("session-writers")
        .join(format!("{session_id}.lock"))
}

/// 非阻塞探活 `session-writers/<session_id>.lock`：锁文件不存在时视为未占用；
/// 文件锁被 Grok Build 持有时返回错误；成功锁住时返回句柄，调用方需保留到删除完成。
#[allow(clippy::incompatible_msrv)]
fn lock_session_writer(storage: &Path, session_id: &str) -> Result<Option<fs::File>, String> {
    let path = session_writer_lock_path(storage, session_id);
    let file = match fs::OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Cannot check whether Grok Build is using this session: {error}"
            ));
        }
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => {
            Err("This session is open in Grok Build. Close it there before deleting".into())
        }
        Err(fs::TryLockError::Error(error)) => Err(format!(
            "Cannot check whether Grok Build is using this session: {error}"
        )),
    }
}

fn active_sessions_contains(session_dir: &Path, session_id: &str) -> Result<bool, String> {
    let config_path = crate::grok_config::get_grok_config_dir().join("active_sessions.json");
    let storage_path = session_dir
        .parent()
        .and_then(Path::parent)
        .map(|storage| storage.join("active_sessions.json"));
    for path in storage_path.into_iter().chain(std::iter::once(config_path)) {
        if active_sessions_file_contains(&path, session_id)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn active_sessions_file_contains(path: &Path, session_id: &str) -> Result<bool, String> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "Cannot check whether Grok Build is using this session ({}): {error}",
                path.display()
            ));
        }
    };
    let value: Value = serde_json::from_str(&raw).map_err(|error| {
        format!(
            "Cannot check whether Grok Build is using this session ({}): {error}",
            path.display()
        )
    })?;
    let Value::Array(entries) = value else {
        return Err(format!(
            "Cannot check whether Grok Build is using this session ({}): expected a JSON array",
            path.display()
        ));
    };
    Ok(entries.iter().any(|entry| match entry {
        Value::String(id) => id == session_id,
        Value::Object(map) => map
            .get("session_id")
            .or_else(|| map.get("sessionId"))
            .and_then(Value::as_str)
            .is_some_and(|id| id == session_id),
        _ => false,
    }))
}

// ─── 正文解析 ─────────────────────────────────────────────────────────────

pub(crate) fn load_messages(source: &str) -> Result<Vec<SessionMessage>, String> {
    let (db, _, _) = validate_host_source(source)?;
    let conn = open_host_db(&db)?;
    load_messages_from_conn(&conn)
}

fn load_messages_from_conn(conn: &Connection) -> Result<Vec<SessionMessage>, String> {
    let Some(manifest) = read_manifest(conn)? else {
        return Ok(Vec::new());
    };
    let manifest_version = match manifest.get("manifestVersion") {
        None | Some(Value::Null) => 1,
        Some(value) => value
            .as_u64()
            .ok_or_else(|| format!("Invalid Grok Build 2.x session manifest version: {value}"))?,
    };
    let Some(root_hex) = manifest_root_hex(&manifest) else {
        return Ok(Vec::new());
    };
    if root_hex == EMPTY_BLOB_SHA256 {
        return Ok(Vec::new());
    }
    if !is_valid_blob_hex(&root_hex) {
        return Err(format!("Invalid Grok Build 2.x root blob id: {root_hex}"));
    }
    let root_bytes = read_blob(conn, &root_hex)?
        .ok_or_else(|| "Grok Build 2.x 会话根 blob 不存在".to_string())?;

    let mut messages = Vec::new();
    let message_hexes = match manifest_version {
        1 => {
            let root = ConversationRoot::decode(root_bytes.as_slice()).map_err(|error| {
                format!("Failed to parse Grok Build 2.x session root blob: {error}")
            })?;
            let ConversationRoot {
                message_blobs,
                summary_archive,
                summary_archives,
            } = root;
            let mut hexes = Vec::new();
            let archive_refs = if summary_archives.is_empty() {
                summary_archive.into_iter().collect::<Vec<_>>()
            } else {
                summary_archives
            };
            for archive_ref in archive_refs {
                push_summary_archive_hexes(conn, &archive_ref, &mut hexes)?;
            }
            hexes.extend(
                message_blobs
                    .into_iter()
                    .filter(|hash| hash.len() == BLOB_ID_BYTES)
                    .map(|hash| hex_encode(&hash)),
            );
            hexes
        }
        LINEAR_MANIFEST_VERSION => {
            let header = parse_linear_root(&root_bytes)?;
            let mut hexes = Vec::new();
            let push_prompt_hexes =
                |hexes: &mut Vec<String>, list: &[String]| -> Result<(), String> {
                    for hex in list {
                        let hex = hex.trim().to_ascii_lowercase();
                        if !is_valid_blob_hex(&hex) {
                            return Err(format!(
                                "Invalid Grok Build 2.x linear root prompt blob id: {hex}"
                            ));
                        }
                        hexes.push(hex);
                    }
                    Ok(())
                };
            // 与上游 forEachHydratedMessage 一致：压缩归档消息在整个活跃窗口之前。
            for archive_id in linear_archive_ids(conn, header.archives)? {
                push_summary_archive_hexes(conn, &archive_id, &mut hexes)?;
            }
            push_prompt_hexes(&mut hexes, &header.prompt_prefix)?;
            push_prompt_hexes(&mut hexes, &header.summary_slot)?;
            hexes.extend(linear_body_hexes(conn, header.body)?);
            hexes
        }
        other => {
            return Err(format!(
                "Unsupported Grok Build 2.x session manifest version: {other}"
            ));
        }
    };

    for hex in &message_hexes {
        let Some(bytes) = read_blob(conn, hex)? else {
            log::debug!("Grok Build 2.x 会话缺少消息 blob: {hex}");
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            log::debug!("Grok Build 2.x 消息 blob 不是有效 JSON: {hex}");
            continue;
        };
        messages.extend(message_from_blob(&value, hex));
    }
    assign_turn_ids(&mut messages);
    Ok(messages)
}

/// 线性布局（`manifestVersion: 2`）的根 blob：`4 字节小端 JSON 头长度 + JSON 头 + scalars`。
/// 只解析 JSON 头，头部之后的 scalars 不参与消息顺序。
fn parse_linear_root(bytes: &[u8]) -> Result<LinearRootHeader, String> {
    if bytes.len() < ROOT_HEADER_LENGTH_BYTES {
        return Err("Grok Build 2.x session root blob is too short to hold a header".to_string());
    }
    let header_len = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let header_end = ROOT_HEADER_LENGTH_BYTES
        .checked_add(header_len)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| "Grok Build 2.x session root header overruns the blob".to_string())?;
    let header: LinearRootHeader =
        serde_json::from_slice(&bytes[ROOT_HEADER_LENGTH_BYTES..header_end])
            .map_err(|error| format!("Grok Build 2.x session root header is invalid: {error}"))?;
    if header.version != LINEAR_ROOT_VERSION {
        return Err(format!(
            "Unsupported Grok Build 2.x session root version: {}",
            header.version
        ));
    }
    if header.body[0] > header.body[1] {
        return Err(format!(
            "Invalid Grok Build 2.x session root body range: [{}, {})",
            header.body[0], header.body[1]
        ));
    }
    if header.archives[0] > header.archives[1] {
        return Err(format!(
            "Invalid Grok Build 2.x session root archives range: [{}, {})",
            header.archives[0], header.archives[1]
        ));
    }
    Ok(header)
}

fn linear_range_within_limit(range: [u32; 2], label: &str) -> Result<(), String> {
    if range[1].saturating_sub(range[0]) > MAX_LINEAR_LIST_ROWS {
        return Err(format!(
            "Invalid Grok Build 2.x session root {label} range: [{}, {})",
            range[0], range[1]
        ));
    }
    Ok(())
}

/// 线性布局 body 区间 `[start, end)`：每行 `agentHost:prompt:<12 位补零 seq>` 指向一个
/// 消息 blob hash。区间外的 prompt 行（旧分支残留）不读取。
fn linear_body_hexes(conn: &Connection, body: [u32; 2]) -> Result<Vec<String>, String> {
    linear_range_within_limit(body, "body")?;
    let mut hexes = Vec::with_capacity((body[1] - body[0]) as usize);
    for seq in body[0]..body[1] {
        let key = format!("{PROMPT_ROW_PREFIX}{seq:012}");
        let Some(value) = query_cell(conn, "cursorDiskKV", &key)? else {
            log::debug!("Grok Build 2.x 线性会话缺少消息行: {key}");
            continue;
        };
        match blob_id_hex(value) {
            Some(hex) => hexes.push(hex),
            None => log::debug!("Grok Build 2.x 线性会话消息行不是 32 字节 blob id: {key}"),
        }
    }
    Ok(hexes)
}

/// 线性布局 archives 区间 `[start, end)`：每行 `agentHost:archives:<12 位补零 seq>`
/// 是固定最小 42 字节的归档列表行，前 32 字节为 `ConversationSummaryArchive` 的 blob id。
fn linear_archive_ids(conn: &Connection, archives: [u32; 2]) -> Result<Vec<Vec<u8>>, String> {
    linear_range_within_limit(archives, "archives")?;
    let mut ids = Vec::with_capacity((archives[1] - archives[0]) as usize);
    for seq in archives[0]..archives[1] {
        let key = format!("{ARCHIVES_ROW_PREFIX}{seq:012}");
        let Some(value) = query_cell(conn, "cursorDiskKV", &key)? else {
            log::debug!("Grok Build 2.x 线性会话缺少归档行: {key}");
            continue;
        };
        match archive_id_from_row(value) {
            Some(id) => ids.push(id),
            None => log::debug!("Grok Build 2.x 线性会话归档行格式无效: {key}"),
        }
    }
    Ok(ids)
}

fn archive_id_from_row(value: SqlValue) -> Option<Vec<u8>> {
    let bytes = match value {
        SqlValue::Blob(bytes) => bytes,
        SqlValue::Text(text) => text.into_bytes(),
        _ => return None,
    };
    if bytes.len() < ARCHIVE_ROW_FIXED_BYTES {
        return None;
    }
    let slot_count = u16::from_le_bytes([bytes[BLOB_ID_BYTES], bytes[BLOB_ID_BYTES + 1]]) as usize;
    let expected = ARCHIVE_ROW_FIXED_BYTES + slot_count * BLOB_ID_BYTES;
    if bytes.len() != expected {
        return None;
    }
    let replaced_offset = BLOB_ID_BYTES + 2 + slot_count * BLOB_ID_BYTES;
    let replaced_start = u32::from_le_bytes(
        bytes[replaced_offset..replaced_offset + 4]
            .try_into()
            .ok()?,
    );
    let replaced_end = u32::from_le_bytes(
        bytes[replaced_offset + 4..replaced_offset + 8]
            .try_into()
            .ok()?,
    );
    if replaced_end < replaced_start {
        return None;
    }
    Some(bytes[..BLOB_ID_BYTES].to_vec())
}

fn push_summary_archive_hexes(
    conn: &Connection,
    archive_ref: &[u8],
    out: &mut Vec<String>,
) -> Result<(), String> {
    if archive_ref.len() != BLOB_ID_BYTES {
        log::debug!(
            "Grok Build 2.x 会话归档引用不是 32 字节 blob id: {} bytes",
            archive_ref.len()
        );
        return Ok(());
    }
    let archive_hex = hex_encode(archive_ref);
    let Some(bytes) = read_blob(conn, &archive_hex)? else {
        log::debug!("Grok Build 2.x 会话缺少归档 blob: {archive_hex}");
        return Ok(());
    };
    let Ok(archive) = ConversationSummaryArchive::decode(bytes.as_slice()) else {
        log::debug!("Grok Build 2.x 会话归档 blob 解码失败: {archive_hex}");
        return Ok(());
    };
    out.extend(
        archive
            .summarized_messages
            .into_iter()
            .filter(|hash| hash.len() == BLOB_ID_BYTES)
            .map(|hash| hex_encode(&hash)),
    );
    Ok(())
}

fn blob_id_hex(value: SqlValue) -> Option<String> {
    match value {
        SqlValue::Blob(bytes) if bytes.len() == 32 => Some(hex_encode(&bytes)),
        SqlValue::Text(text) => {
            let hex = text.trim().to_ascii_lowercase();
            is_valid_blob_hex(&hex).then_some(hex)
        }
        _ => None,
    }
}

fn manifest_root_hex(manifest: &Value) -> Option<String> {
    manifest
        .get("latestRootBlobIdHex")
        .and_then(Value::as_str)
        .map(|hex| hex.trim().to_ascii_lowercase())
        .filter(|hex| !hex.is_empty())
}

fn sql_value_text(value: SqlValue) -> Option<String> {
    match value {
        SqlValue::Text(text) => Some(text),
        SqlValue::Blob(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        _ => None,
    }
}

fn query_cell(conn: &Connection, table: &str, key: &str) -> Result<Option<SqlValue>, String> {
    // `table` 只来自本模块的固定常量
    let value: Option<SqlValue> = conn
        .query_row(
            &format!("SELECT value FROM {table} WHERE key = ?1"),
            [key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("Failed to read Grok Build 2.x session database: {error}"))?;
    Ok(value)
}

fn read_manifest(conn: &Connection) -> Result<Option<Value>, String> {
    let Some(text) = query_cell(conn, "ItemTable", MANIFEST_KEY)?.and_then(sql_value_text) else {
        return Ok(None);
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| format!("Failed to parse Grok Build 2.x session manifest: {error}"))
}

fn read_blob(conn: &Connection, hex: &str) -> Result<Option<Vec<u8>>, String> {
    let key = format!("{BLOB_KEY_PREFIX}{hex}");
    Ok(
        query_cell(conn, "cursorDiskKV", &key)?.and_then(|value| match value {
            SqlValue::Text(text) => Some(text.into_bytes()),
            SqlValue::Blob(bytes) => Some(bytes),
            _ => None,
        }),
    )
}

fn is_valid_blob_hex(hex: &str) -> bool {
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// `ContentRef::Sqlite` 的 blob key 校验：仅接受 `agentKv:blob:<64 位小写 hex>`。
pub(crate) fn valid_blob_key(key: &str) -> bool {
    key.strip_prefix(BLOB_KEY_PREFIX)
        .is_some_and(is_valid_blob_hex)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn blob_ref(blob_hex: &str, pointer: impl Into<String>) -> ContentRef {
    ContentRef::Sqlite {
        table: "cursorDiskKV".to_string(),
        id: format!("{BLOB_KEY_PREFIX}{blob_hex}"),
        column: "value".to_string(),
        pointer: pointer.into(),
    }
}

fn build_message(
    role: &str,
    id: Option<String>,
    blocks: Vec<SessionBlock>,
    injected: bool,
) -> Option<SessionMessage> {
    if blocks.is_empty() {
        return None;
    }
    let mut message = SessionMessage::from_blocks(role, None, blocks);
    message.id = id;
    message.injected = injected;
    Some(message)
}

fn message_from_blob(value: &Value, blob_hex: &str) -> Option<SessionMessage> {
    let role = value.get("role").and_then(Value::as_str)?;
    let id = value.get("id").and_then(Value::as_str).map(str::to_string);
    let content = value.get("content");
    match role {
        "system" => system_message(content, id, blob_hex),
        "user" => {
            let is_summary = cursor_provider_flag(value, "isSummary");
            user_message(content, id, blob_hex, is_summary)
        }
        "assistant" => assistant_message(content, id, blob_hex),
        "tool" => {
            // 真实 Grok Build 2.x 把失败标记放在消息级 highLevelToolCallResult.isError；
            // tool-result part 级 isError 作为兼容路径一并读取。
            let message_error = tool_message_is_error(value);
            tool_message(content, id, blob_hex, message_error)
        }
        _ => None,
    }
}

/// 读取 `providerOptions.cursor.<key>` 布尔标记。
fn cursor_provider_flag(value: &Value, key: &str) -> bool {
    value
        .get("providerOptions")
        .and_then(|options| options.get("cursor"))
        .and_then(|cursor| cursor.get(key))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// 消息级工具失败标记：`providerOptions.cursor.highLevelToolCallResult.isError`。
fn tool_message_is_error(value: &Value) -> bool {
    value
        .get("providerOptions")
        .and_then(|options| options.get("cursor"))
        .and_then(|cursor| cursor.get("highLevelToolCallResult"))
        .and_then(|result| result.get("isError"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn joined_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| match part {
                Value::String(text) => Some(text.as_str()),
                Value::Object(map)
                    if matches!(map.get("type").and_then(Value::as_str), None | Some("text")) =>
                {
                    map.get("text").and_then(Value::as_str)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(value) => extract_text(value),
        None => String::new(),
    }
}

fn system_message(
    content: Option<&Value>,
    id: Option<String>,
    blob_hex: &str,
) -> Option<SessionMessage> {
    let text = joined_text(content);
    if text.trim().is_empty() {
        return None;
    }
    let block = large_text_block(text, || Some(blob_ref(blob_hex, "/content")));
    build_message("system", id, vec![block], true)
}

/// 用户真正的输入：`<user_query>…</user_query>` 取最后一段（与 WorkBuddy 规则一致）；
/// 压缩摘要 carrier（`isSummary`）、`<system_notification>` 等合成消息整条标注入，
/// 不提取其中的 `<user_query>`；没有 query 且整段是注入包装时整条标注入；其余按普通用户文本。
fn extract_user_query(text: &str) -> Option<String> {
    let start = text.rfind(USER_QUERY_OPEN)?;
    let rest = &text[start + USER_QUERY_OPEN.len()..];
    let end = rest.find(USER_QUERY_CLOSE).unwrap_or(rest.len());
    Some(rest[..end].trim().to_string())
}

fn user_message(
    content: Option<&Value>,
    id: Option<String>,
    blob_hex: &str,
    is_summary: bool,
) -> Option<SessionMessage> {
    let text = joined_text(content);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let is_synthetic = is_summary
        || SYNTHETIC_USER_PREFIXES
            .iter()
            .any(|prefix| trimmed.starts_with(prefix));
    if is_synthetic {
        let block = large_text_block(trimmed.to_string(), || Some(blob_ref(blob_hex, "/content")));
        return build_message("user", id, vec![block], true);
    }
    if let Some(query) = extract_user_query(trimmed) {
        if query.is_empty() {
            return None;
        }
        return build_message("user", id, vec![SessionBlock::text(query)], false);
    }
    if INJECTED_USER_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
    {
        let block = large_text_block(trimmed.to_string(), || Some(blob_ref(blob_hex, "/content")));
        return build_message("user", id, vec![block], true);
    }
    build_message("user", id, vec![SessionBlock::text(trimmed)], false)
}

fn assistant_message(
    content: Option<&Value>,
    id: Option<String>,
    blob_hex: &str,
) -> Option<SessionMessage> {
    let mut blocks = Vec::new();
    match content {
        Some(Value::String(text)) if !text.trim().is_empty() => {
            blocks.push(SessionBlock::text(text.as_str()));
        }
        Some(Value::Array(parts)) => {
            for (index, part) in parts.iter().enumerate() {
                match part.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(text) = part
                            .get("text")
                            .and_then(Value::as_str)
                            .filter(|text| !text.trim().is_empty())
                        {
                            blocks.push(SessionBlock::text(text));
                        }
                    }
                    Some("reasoning") => {
                        let text = part.get("text").and_then(Value::as_str).unwrap_or_default();
                        if !text.trim().is_empty() {
                            blocks.push(thinking_block(text, None, None, || {
                                Some(blob_ref(blob_hex, format!("/content/{index}/text")))
                            }));
                        }
                    }
                    Some("tool-call") => {
                        let call_id = part
                            .get("toolCallId")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let name = part
                            .get("toolName")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown");
                        let args = part.get("args").cloned().unwrap_or(Value::Null);
                        blocks.push(tool_call_block(
                            ToolSource::GrokHost,
                            call_id,
                            name,
                            &args,
                            || Some(blob_ref(blob_hex, format!("/content/{index}/args"))),
                        ));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    build_message("assistant", id, blocks, false)
}

fn tool_message(
    content: Option<&Value>,
    id: Option<String>,
    blob_hex: &str,
    message_error: bool,
) -> Option<SessionMessage> {
    let Some(Value::Array(parts)) = content else {
        return None;
    };
    let blocks: Vec<SessionBlock> = parts
        .iter()
        .enumerate()
        .filter(|(_, part)| part.get("type").and_then(Value::as_str) == Some("tool-result"))
        .map(|(index, part)| {
            let call_id = part
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let text = match part.get("result") {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => other.to_string(),
            };
            let part_error = part.get("isError").and_then(Value::as_bool) == Some(true);
            let is_error = part_error || message_error;
            let (status, exit_code) = result_status(&text, is_error);
            let mut block = tool_result_block(call_id, status, &text, || {
                Some(blob_ref(blob_hex, format!("/content/{index}/result")))
            });
            if let SessionBlock::ToolResult {
                exit_code: code, ..
            } = &mut block
            {
                *code = exit_code;
            }
            block
        })
        .collect();
    build_message("tool", id, blocks, false)
}

/// 结果首行的 `exit: <N>`（可跟空格与截断说明）。没有该前缀返回 `None`。
fn parse_exit_code(text: &str) -> Option<i32> {
    let rest = text
        .lines()
        .next()?
        .trim()
        .strip_prefix("exit:")?
        .trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '-'))
        .unwrap_or(rest.len());
    if let Some(next) = rest[end..].chars().next() {
        if !next.is_whitespace() {
            return None;
        }
    }
    rest[..end].parse::<i32>().ok()
}

/// `isError` 标记失败时按失败处理；否则退出码 0 → 成功、非 0 → 失败；
/// 没有 exit 前缀时：有内容按成功、空输出按未知。
fn result_status(text: &str, is_error: bool) -> (ToolStatus, Option<i32>) {
    let exit_code = parse_exit_code(text);
    if is_error {
        return (ToolStatus::Error, exit_code.filter(|&code| code != 0));
    }
    match exit_code {
        Some(0) => (ToolStatus::Success, Some(0)),
        Some(code) => (ToolStatus::Error, Some(code)),
        None if text.trim().is_empty() => (ToolStatus::Unknown, None),
        None => (ToolStatus::Success, None),
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use sha2::{Digest, Sha256};

    /// 写入一个 2.x 会话目录：meta.json + session.sqlite（manifest、消息 blob、protobuf root）。
    /// `storage` 例如 `<home>/.grok/agent-host`。返回 `session.sqlite` 的路径。
    pub(crate) fn write_host_session(
        storage: &Path,
        session_id: &str,
        meta: &Value,
        message_blobs: &[Value],
    ) -> PathBuf {
        write_host_session_inner(storage, session_id, meta, message_blobs, &[], false)
    }

    /// 写入带多个上下文压缩归档（`summary_archives`）的 v1 会话。
    pub(crate) fn write_host_session_with_archives(
        storage: &Path,
        session_id: &str,
        meta: &Value,
        message_blobs: &[Value],
        archive_sets: &[&[Value]],
    ) -> PathBuf {
        write_host_session_inner(
            storage,
            session_id,
            meta,
            message_blobs,
            archive_sets,
            false,
        )
    }

    /// 写入只带旧版单归档字段（`summary_archive`，tag 11）的 v1 会话。
    pub(crate) fn write_host_session_with_single_archive(
        storage: &Path,
        session_id: &str,
        meta: &Value,
        message_blobs: &[Value],
        archived_blobs: &[Value],
    ) -> PathBuf {
        write_host_session_inner(
            storage,
            session_id,
            meta,
            message_blobs,
            &[archived_blobs],
            true,
        )
    }

    fn write_host_session_inner(
        storage: &Path,
        session_id: &str,
        meta: &Value,
        message_blobs: &[Value],
        archive_sets: &[&[Value]],
        single_archive: bool,
    ) -> PathBuf {
        let dir = storage.join("sessions").join(session_id);
        fs::create_dir_all(&dir).expect("create host session dir");
        fs::write(
            dir.join("meta.json"),
            serde_json::to_string(meta).expect("serialize meta"),
        )
        .expect("write meta.json");
        let db_path = dir.join("session.sqlite");
        let conn = Connection::open(&db_path).expect("open fixture db");
        conn.execute_batch(
            "CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);
             CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);",
        )
        .expect("create tables");
        let insert_blob = |blob: &Value| -> Vec<u8> {
            let bytes = serde_json::to_vec(blob).expect("serialize blob");
            let digest = Sha256::digest(&bytes).to_vec();
            let key = format!("{BLOB_KEY_PREFIX}{}", hex_encode(&digest));
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![key, bytes],
            )
            .expect("insert message blob");
            digest
        };
        let digests: Vec<Vec<u8>> = message_blobs.iter().map(&insert_blob).collect();
        let archive_digests: Vec<Vec<u8>> = archive_sets
            .iter()
            .map(|archived_blobs| {
                let summarized_messages: Vec<Vec<u8>> =
                    archived_blobs.iter().map(&insert_blob).collect();
                let archive = ConversationSummaryArchive {
                    summarized_messages,
                }
                .encode_to_vec();
                let digest = Sha256::digest(&archive).to_vec();
                let key = format!("{BLOB_KEY_PREFIX}{}", hex_encode(&digest));
                conn.execute(
                    "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                    rusqlite::params![key, archive],
                )
                .expect("insert summary archive blob");
                digest
            })
            .collect();
        let root = ConversationRoot {
            message_blobs: digests,
            summary_archive: if single_archive {
                archive_digests.first().cloned()
            } else {
                None
            },
            summary_archives: if single_archive {
                Vec::new()
            } else {
                archive_digests
            },
        }
        .encode_to_vec();
        let root_key = format!("{BLOB_KEY_PREFIX}{}", hex_encode(&Sha256::digest(&root)));
        conn.execute(
            "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
            rusqlite::params![root_key, root],
        )
        .expect("insert root blob");
        let manifest = serde_json::json!({
            "sessionId": session_id,
            "origin": "host-native",
            "createdAtMs": 1_790_000_000_000i64,
            "latestRootBlobIdHex": root_key
                .strip_prefix(BLOB_KEY_PREFIX)
                .expect("blob key prefix"),
            "manifestVersion": 1,
        });
        conn.execute(
            "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
            rusqlite::params![MANIFEST_KEY, manifest.to_string()],
        )
        .expect("insert manifest");
        db_path
    }

    pub(crate) fn meta(
        session_id: &str,
        title: Option<&str>,
        workspace: &str,
        created_at_ms: i64,
        updated_at_ms: Option<i64>,
        is_archived: bool,
    ) -> Value {
        let mut meta = serde_json::json!({
            "schemaVersion": 1,
            "sessionId": session_id,
            "origin": "host-native",
            "createdAtMs": created_at_ms,
            "isArchived": is_archived,
            "workspacePaths": [workspace],
        });
        if let Some(title) = title {
            meta["title"] = Value::String(title.to_string());
        }
        if let Some(updated) = updated_at_ms {
            meta["updatedAtMs"] = Value::from(updated);
        }
        meta
    }

    pub(crate) fn simple_meta(session_id: &str) -> Value {
        meta(session_id, None, "/work", 1, None, false)
    }

    /// 写入一个桌面版线性布局（`manifestVersion: 2`）会话：分帧根 blob（4 字节头长度 +
    /// JSON 头 + 空 scalars）、`agentHost:prompt:*` 行（32 字节 BLOB hash）。
    /// `stale_blobs` 写到 body 区间之前（模拟旧分支残留、不应展示），`body_blobs` 是区间内容。
    /// 返回 `session.sqlite` 的路径。
    pub(crate) fn write_linear_host_session(
        storage: &Path,
        session_id: &str,
        meta: &Value,
        prompt_prefix: &[Value],
        stale_blobs: &[Value],
        body_blobs: &[Value],
    ) -> PathBuf {
        write_linear_host_session_with_archives(
            storage,
            session_id,
            meta,
            prompt_prefix,
            stale_blobs,
            body_blobs,
            &[],
        )
    }

    /// 写入带上下文压缩归档（`agentHost:archives:*` 行）的线性布局会话。
    pub(crate) fn write_linear_host_session_with_archives(
        storage: &Path,
        session_id: &str,
        meta: &Value,
        prompt_prefix: &[Value],
        stale_blobs: &[Value],
        body_blobs: &[Value],
        archive_sets: &[&[Value]],
    ) -> PathBuf {
        let dir = storage.join("sessions").join(session_id);
        fs::create_dir_all(&dir).expect("create linear host session dir");
        fs::write(
            dir.join("meta.json"),
            serde_json::to_string(meta).expect("serialize meta"),
        )
        .expect("write meta.json");
        let db_path = dir.join("session.sqlite");
        let conn = Connection::open(&db_path).expect("open fixture db");
        conn.execute_batch(
            "CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);
             CREATE TABLE cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);",
        )
        .expect("create tables");
        let insert_blob = |blob: &Value| -> Vec<u8> {
            let bytes = serde_json::to_vec(blob).expect("serialize blob");
            let digest = Sha256::digest(&bytes).to_vec();
            let key = format!("{BLOB_KEY_PREFIX}{}", hex_encode(&digest));
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![key, bytes],
            )
            .expect("insert message blob");
            digest
        };
        let prefix_digests: Vec<Vec<u8>> = prompt_prefix.iter().map(&insert_blob).collect();
        let stale_digests: Vec<Vec<u8>> = stale_blobs.iter().map(&insert_blob).collect();
        let body_digests: Vec<Vec<u8>> = body_blobs.iter().map(&insert_blob).collect();
        let insert_kv = |key: String, value: Vec<u8>| {
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![key, value],
            )
            .expect("insert linear list row");
        };
        for (seq, digest) in stale_digests.iter().enumerate() {
            insert_kv(format!("{PROMPT_ROW_PREFIX}{seq:012}"), digest.clone());
        }
        let body_start = stale_digests.len();
        for (offset, digest) in body_digests.iter().enumerate() {
            insert_kv(
                format!("{PROMPT_ROW_PREFIX}{:012}", body_start + offset),
                digest.clone(),
            );
        }
        let body_end = body_start + body_digests.len();
        let mut archive_rows = Vec::new();
        for archived_blobs in archive_sets {
            let summarized_messages: Vec<Vec<u8>> =
                archived_blobs.iter().map(&insert_blob).collect();
            let archive = ConversationSummaryArchive {
                summarized_messages,
            }
            .encode_to_vec();
            let archive_id = Sha256::digest(&archive).to_vec();
            insert_kv(
                format!("{BLOB_KEY_PREFIX}{}", hex_encode(&archive_id)),
                archive,
            );
            let mut row = Vec::with_capacity(ARCHIVE_ROW_FIXED_BYTES);
            row.extend_from_slice(&archive_id);
            row.extend_from_slice(&0u16.to_le_bytes());
            row.extend_from_slice(&0u32.to_le_bytes());
            row.extend_from_slice(&0u32.to_le_bytes());
            archive_rows.push(row);
        }
        for (seq, row) in archive_rows.iter().enumerate() {
            insert_kv(format!("{ARCHIVES_ROW_PREFIX}{seq:012}"), row.clone());
        }
        let archives_end = archive_rows.len();
        let header = serde_json::json!({
            "version": LINEAR_ROOT_VERSION,
            "promptPrefix": prefix_digests.iter().map(|d| hex_encode(d)).collect::<Vec<_>>(),
            "summarySlot": [],
            "body": [body_start, body_end],
            "turns": [0, 0],
            "archives": [0, archives_end],
            "structureId": "0".repeat(64),
        });
        let header_bytes = serde_json::to_vec(&header).expect("serialize root header");
        let mut root = Vec::with_capacity(ROOT_HEADER_LENGTH_BYTES + header_bytes.len());
        root.extend_from_slice(&(header_bytes.len() as u32).to_le_bytes());
        root.extend_from_slice(&header_bytes);
        let root_hex = hex_encode(&Sha256::digest(&root));
        let root_key = format!("{BLOB_KEY_PREFIX}{root_hex}");
        conn.execute(
            "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
            rusqlite::params![root_key, root],
        )
        .expect("insert linear root blob");
        let manifest = serde_json::json!({
            "manifestVersion": LINEAR_MANIFEST_VERSION,
            "sessionId": session_id,
            "origin": "host-native",
            "createdAtMs": 1_790_000_000_000i64,
            "latestRootBlobIdHex": root_hex,
            "listHeads": {
                "turns": 0,
                "prompt": body_end,
                "archives": archives_end,
            },
            "latestStructureIdHex": "0".repeat(64),
        });
        conn.execute(
            "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
            rusqlite::params![MANIFEST_KEY, manifest.to_string()],
        )
        .expect("insert linear manifest");
        db_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use tempfile::tempdir;

    fn user_text(role: &str, text: &str) -> Value {
        json!({ "role": role, "content": text })
    }

    fn host_storage() -> Option<(crate::test_support::TestHome, PathBuf)> {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return None;
        }
        let home = crate::test_support::TestHome::new();
        let storage = crate::grok_config::get_grok_config_dir().join("agent-host");
        Some((home, storage))
    }

    fn default_session(storage: &Path, session_id: &str) -> PathBuf {
        test_support::write_host_session(
            storage,
            session_id,
            &test_support::simple_meta(session_id),
            &[user_text("user", "<user_query>hi</user_query>")],
        )
    }

    #[test]
    fn extract_user_query_takes_last_query() {
        assert_eq!(
            extract_user_query("<user_info>x</user_info>\n<user_query>\nhello\n</user_query>"),
            Some("hello".to_string())
        );
        assert_eq!(
            extract_user_query("<user_query>first</user_query>\n<user_query> second </user_query>"),
            Some("second".to_string())
        );
        assert_eq!(
            extract_user_query("<user_query>unclosed"),
            Some("unclosed".to_string())
        );
        assert_eq!(extract_user_query("plain question"), None);
    }

    #[test]
    fn exit_prefix_drives_status_and_exit_code() {
        assert_eq!(parse_exit_code("exit: 0\nok"), Some(0));
        assert_eq!(parse_exit_code("exit: 1 [truncated: x]"), Some(1));
        assert_eq!(parse_exit_code("exit: 128\n"), Some(128));
        assert_eq!(parse_exit_code("exit:abc"), None);
        assert_eq!(parse_exit_code("exit:0x"), None);
        assert_eq!(parse_exit_code("workspace result"), None);
        assert_eq!(
            result_status("exit: 0\nok", false),
            (ToolStatus::Success, Some(0))
        );
        assert_eq!(
            result_status("exit: 2\nerr", false),
            (ToolStatus::Error, Some(2))
        );
        assert_eq!(
            result_status("workspace result", false),
            (ToolStatus::Success, None)
        );
        assert_eq!(result_status("  ", false), (ToolStatus::Unknown, None));
        assert_eq!(
            result_status("Error: Read failed", true),
            (ToolStatus::Error, None)
        );
        assert_eq!(
            result_status("exit: 2\nerr", true),
            (ToolStatus::Error, Some(2))
        );
        assert_eq!(
            result_status("exit: 0\nok", true),
            (ToolStatus::Error, None)
        );
        assert_eq!(result_status("  ", true), (ToolStatus::Error, None));
    }

    #[test]
    fn valid_blob_key_requires_sha256_hex() {
        assert!(valid_blob_key(&format!(
            "{BLOB_KEY_PREFIX}{}",
            "a".repeat(64)
        )));
        assert!(!valid_blob_key(&format!(
            "{BLOB_KEY_PREFIX}{}",
            "A".repeat(64)
        )));
        assert!(!valid_blob_key(&format!(
            "{BLOB_KEY_PREFIX}{}",
            "a".repeat(63)
        )));
        assert!(!valid_blob_key("agentHost:sessionManifest"));
    }

    #[test]
    fn parses_host_source_reference() {
        assert_eq!(
            parse_host_source("grokbuild-sqlite:/tmp/a b/session.sqlite#sess-1"),
            Some((
                PathBuf::from("/tmp/a b/session.sqlite"),
                "sess-1".to_string()
            ))
        );
        assert_eq!(parse_host_source("grokbuild-sqlite:#sess"), None);
        assert_eq!(
            parse_host_source("grokbuild-sqlite:/tmp/session.sqlite#"),
            None
        );
        assert_eq!(parse_host_source("sqlite:/tmp/session.sqlite#sess"), None);
    }

    #[test]
    #[serial_test::serial]
    fn scans_meta_with_manual_title_and_active_mark() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = test_support::write_host_session(
            &storage,
            "s-scan",
            &test_support::meta("s-scan", None, "/work/proj", 1_790_000_000_000, None, false),
            &[user_text("user", "<user_query>hi</user_query>")],
        );
        let dir = db.parent().unwrap();
        fs::write(dir.join("grok-manual-title"), "Manual title\n").unwrap();
        fs::write(
            dir.join("grok-last-active-at"),
            "2026-09-01T10:00:00.000000+00:00",
        )
        .unwrap();

        let mut status = ScanStatus::default();
        let sessions = scan_sessions_with_status(&mut status);
        assert!(!status.incomplete);
        let session = sessions.iter().find(|s| s.session_id == "s-scan").unwrap();
        assert_eq!(session.title.as_deref(), Some("Manual title"));
        assert_eq!(session.project_dir.as_deref(), Some("/work/proj"));
        assert_eq!(session.created_at, Some(1_790_000_000_000));
        assert_eq!(
            session.last_active_at,
            Some(parse_timestamp_to_ms(&json!("2026-09-01T10:00:00.000000+00:00")).unwrap())
        );
        assert_eq!(
            session.resume_command.as_deref(),
            Some("grok --resume s-scan")
        );
        assert_eq!(
            session.source_path.as_deref(),
            Some(host_source(&db, "s-scan").as_str())
        );
    }

    #[test]
    #[serial_test::serial]
    fn skips_archived_empty_and_subagent_sessions_across_both_roots() {
        let Some((_home, _storage)) = host_storage() else {
            return;
        };
        let config = crate::grok_config::get_grok_config_dir();
        let cli = config.join("agent-host");
        let daemon = config.join("agent-host-daemon");

        test_support::write_host_session(
            &cli,
            "main-session",
            &test_support::meta(
                "main-session",
                Some("Main"),
                "/work",
                1_790_000_000_000,
                Some(1_790_000_001_000),
                false,
            ),
            &[user_text("user", "<user_query>hi</user_query>")],
        );
        test_support::write_host_session(
            &cli,
            "archived-session",
            &test_support::meta("archived-session", Some("Archived"), "/work", 2, None, true),
            &[user_text("user", "<user_query>hi</user_query>")],
        );
        // 空会话：空 root hash
        let empty_dir = cli.join("sessions/empty-session");
        fs::create_dir_all(&empty_dir).unwrap();
        let mut empty_meta = test_support::simple_meta("empty-session");
        empty_meta["latestRootBlobIdHex"] = Value::String(EMPTY_BLOB_SHA256.to_string());
        fs::write(empty_dir.join("meta.json"), empty_meta.to_string()).unwrap();
        fs::write(empty_dir.join("session.sqlite"), b"unused").unwrap();

        // 子代理：registry 记录 + transcript 兜底各一个
        default_session(&cli, "child-registry");
        default_session(&cli, "child-transcript");
        let registry = Connection::open(cli.join("data.sqlite")).unwrap();
        registry
            .execute_batch(
                "CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);",
            )
            .unwrap();
        registry
            .execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![
                    "agentHostDaemon:subagentChild:parent:call_1",
                    "\"child-registry\""
                ],
            )
            .unwrap();
        drop(registry);
        let transcripts = cli.join("projects/p/agent-transcripts/parent/subagents");
        fs::create_dir_all(&transcripts).unwrap();
        fs::write(transcripts.join("child-transcript.jsonl"), "{}\n").unwrap();

        // 桌面版 daemon 根用线性布局（manifestVersion 2）
        test_support::write_linear_host_session(
            &daemon,
            "daemon-session",
            &test_support::simple_meta("daemon-session"),
            &[],
            &[],
            &[user_text("user", "<user_query>hi</user_query>")],
        );

        let mut status = ScanStatus::default();
        let sessions = scan_sessions_with_status(&mut status);
        let mut ids: Vec<_> = sessions
            .iter()
            .map(|session| session.session_id.as_str())
            .collect();
        ids.sort();
        assert!(!status.incomplete);
        assert_eq!(ids, ["daemon-session", "main-session"]);
        let by_id = |id: &str| {
            sessions
                .iter()
                .find(|session| session.session_id == id)
                .unwrap()
        };
        assert_eq!(
            by_id("main-session").resume_command.as_deref(),
            Some("grok --resume main-session")
        );
        assert_eq!(by_id("daemon-session").resume_command, None);
    }

    #[test]
    #[serial_test::serial]
    fn scans_and_cascades_three_real_shape_subagents() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let sibling = default_session(&storage, "s-keep");
        let children = ["s-child-1", "s-child-2", "s-child-3"];
        let child_dirs: Vec<PathBuf> = children
            .iter()
            .map(|child| {
                default_session(&storage, child)
                    .parent()
                    .unwrap()
                    .to_path_buf()
            })
            .collect();
        write_subagent_registry(
            &storage,
            &[
                (
                    "agentHostDaemon:subagentChild:s-parent:call_00_2gkOo7z6IvZcvIzJo5Ru9170",
                    "\"s-child-1\"",
                ),
                (
                    "agentHostDaemon:subagentChild:s-parent:call_01_3YjNdc6lu9nkstP0iPrX8351",
                    "\"s-child-2\"",
                ),
                (
                    "agentHostDaemon:subagentChild:s-parent:call_02_VUNwXdfYJbo9UNs2depu0818",
                    "\"s-child-3\"",
                ),
            ],
        );

        let mut status = ScanStatus::default();
        let scanned = scan_sessions_with_status(&mut status);
        let ids: Vec<_> = scanned.iter().map(|s| s.session_id.as_str()).collect();
        assert!(ids.contains(&"s-parent"));
        assert!(ids.contains(&"s-keep"));
        for child in children {
            assert!(!ids.contains(&child), "{child} must stay hidden");
        }

        assert!(crate::session_manager::delete_session(
            "grokbuild",
            "s-parent",
            &host_source(&parent, "s-parent")
        )
        .expect("deleting a parent with sibling subagents should succeed"));
        assert!(!parent.parent().unwrap().exists());
        for child_dir in child_dirs {
            assert!(!child_dir.exists());
        }
        assert!(sibling.parent().unwrap().exists());
    }

    #[test]
    #[serial_test::serial]
    fn scans_and_cascades_subagents_from_nested_transcript_fallback_without_registry() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let children = ["s-child-1", "s-child-2"];
        let child_dirs: Vec<PathBuf> = children
            .iter()
            .map(|child| {
                default_session(&storage, child)
                    .parent()
                    .unwrap()
                    .to_path_buf()
            })
            .collect();
        assert!(!storage.join("data.sqlite").exists());
        let transcripts =
            storage.join("projects/D-PY-WORK-cc-switch/agent-transcripts/s-parent/subagents");
        fs::create_dir_all(&transcripts).unwrap();
        for child in children {
            fs::write(transcripts.join(format!("{child}.jsonl")), "{}\n").unwrap();
        }

        let mut status = ScanStatus::default();
        let scanned = scan_sessions_with_status(&mut status);
        let ids: Vec<_> = scanned.iter().map(|s| s.session_id.as_str()).collect();
        assert!(ids.contains(&"s-parent"));
        for child in children {
            assert!(!ids.contains(&child), "{child} must stay hidden");
        }

        assert!(crate::session_manager::delete_session(
            "grokbuild",
            "s-parent",
            &host_source(&parent, "s-parent")
        )
        .expect("deleting from the transcript fallback should succeed"));
        assert!(!parent.parent().unwrap().exists());
        for child_dir in child_dirs {
            assert!(!child_dir.exists());
        }
    }

    #[test]
    #[serial_test::serial]
    fn meta_parse_failure_marks_scan_incomplete_but_missing_meta_is_skipped_quietly() {
        let _home = crate::test_support::TestHome::new();
        let root = crate::grok_config::get_grok_config_dir()
            .join("agent-host")
            .join("sessions");
        let bad = root.join("broken");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("meta.json"), "not json").unwrap();
        // 没有 meta.json 的目录（例如只留下缓存）直接忽略，不算扫描不完整
        fs::create_dir_all(root.join("no-meta")).unwrap();

        let mut status = ScanStatus::default();
        let sessions = scan_sessions_with_status(&mut status);
        assert!(sessions.is_empty());
        assert!(status.incomplete);
    }

    #[test]
    #[serial_test::serial]
    fn loads_messages_maps_blocks_and_turn_ids() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let long_result = (1..=30)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let db = test_support::write_host_session(
            &storage,
            "s-load",
            &test_support::meta("s-load", Some("Load"), "/work", 1, None, false),
            &[
                user_text("system", "You are Grok."),
                user_text(
                    "user",
                    "<user_info>x</user_info>\n<user_query>\nhello grok\n</user_query>",
                ),
                json!({
                    "role": "assistant",
                    "id": "msg-1",
                    "content": [
                        { "type": "reasoning", "text": "Think first" },
                        { "type": "text", "text": "Running it." },
                        { "type": "tool-call", "toolCallId": "call_1", "toolName": "Shell", "args": { "command": "ls -la", "working_directory": "/work" } }
                    ]
                }),
                json!({
                    "role": "tool",
                    "id": "msg-2",
                    "content": [
                        { "type": "tool-result", "toolCallId": "call_1", "toolName": "Shell", "result": "exit: 0\nok", "experimental_content": [{ "type": "text", "text": "exit: 0\nok" }] }
                    ]
                }),
                user_text("assistant", "Done"),
            ],
        );
        let source = host_source(&db, "s-load");
        let messages = load_messages(&source).unwrap();
        let roles: Vec<_> = messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "tool", "assistant"]);
        assert!(messages[0].injected);
        assert_eq!(messages[0].content, "You are Grok.");
        assert_eq!(messages[1].content, "hello grok");
        assert!(!messages[1].injected);
        assert_eq!(messages[1].turn_id.as_deref(), Some("t1"));
        assert_eq!(messages[2].id.as_deref(), Some("msg-1"));
        assert_eq!(messages[2].turn_id.as_deref(), Some("t1"));
        assert_eq!(
            messages[2].blocks,
            vec![
                thinking_block("Think first", None, None, || None),
                SessionBlock::text("Running it."),
                tool_call_block(
                    ToolSource::GrokHost,
                    "call_1",
                    "Shell",
                    &json!({ "command": "ls -la", "working_directory": "/work" }),
                    || None,
                ),
            ]
        );
        assert!(matches!(
            &messages[3].blocks[0],
            SessionBlock::ToolResult { call_id, status: ToolStatus::Success, exit_code: Some(0), .. }
                if call_id == "call_1"
        ));
        assert_eq!(messages[4].turn_id.as_deref(), Some("t1"));
        assert_eq!(messages[4].content, "Done");

        // 长结果与思考/参数超出预览时生成 Sqlite 全文引用
        let long_args = json!({ "command": format!("echo {}", "x".repeat(600)) });
        let long_thought = "y".repeat(500);
        let db = test_support::write_host_session(
            &storage,
            "s-long",
            &test_support::simple_meta("s-long"),
            &[
                user_text("user", "<user_query>run</user_query>"),
                json!({
                    "role": "assistant",
                    "content": [
                        { "type": "reasoning", "text": long_thought },
                        { "type": "tool-call", "toolCallId": "c1", "toolName": "Shell", "args": long_args }
                    ]
                }),
                json!({
                    "role": "tool",
                    "content": [
                        { "type": "tool-result", "toolCallId": "c1", "toolName": "Shell", "result": long_result }
                    ]
                }),
            ],
        );
        let source = host_source(&db, "s-long");
        let messages = load_messages(&source).unwrap();
        let mut refs = Vec::new();
        for block in messages.iter().flat_map(|m| &m.blocks) {
            match block {
                SessionBlock::Thinking {
                    full: Some(full), ..
                }
                | SessionBlock::ToolCall {
                    input_full: Some(full),
                    ..
                } => refs.push(full.clone()),
                SessionBlock::ToolResult {
                    truncated: true,
                    full: Some(full),
                    ..
                } => refs.push(full.clone()),
                _ => {}
            }
        }
        assert_eq!(refs.len(), 3);
        let validated =
            crate::session_manager::content::validate_source("grokbuild", &source).unwrap();
        let resolved: Vec<String> = refs
            .iter()
            .map(|content_ref| {
                crate::session_manager::content::resolve_content_ref(&validated, content_ref)
                    .unwrap()
            })
            .collect();
        assert!(resolved.iter().any(|text| text == &long_result));
        assert!(resolved.iter().any(|text| text.contains(&long_thought)));
    }

    #[test]
    #[serial_test::serial]
    fn user_message_variants_mark_injected_and_unwrap_queries() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = test_support::write_host_session(
            &storage,
            "s-user",
            &test_support::simple_meta("s-user"),
            &[
                json!({
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "<system_reminder>\nkeep in mind\n</system_reminder>" },
                        { "type": "text", "text": "<user_query>\nreal question\n</user_query>" }
                    ]
                }),
                user_text(
                    "user",
                    "<system_reminder>\nsession reopened\n</system_reminder>",
                ),
                user_text("user", "[Previous conversation summary]: earlier"),
                user_text("user", "<user_query>\n</user_query>"),
                user_text("user", "plain greeting"),
                json!({
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "<user_query>first</user_query>" },
                        { "type": "text", "text": "<user_query>second</user_query>" }
                    ]
                }),
                // 压缩摘要 carrier：isSummary=true，正文里引用的 <user_query> 不应被提取
                json!({
                    "role": "user",
                    "content": "[Previous conversation summary]: example <user_query>not a real question</user_query>",
                    "providerOptions": { "cursor": { "isSummary": true } }
                }),
                // 子代理完成通知：合成用户消息，整条注入
                user_text(
                    "user",
                    "<system_notification>\nThe following task has finished.\n</system_notification>\n<user_query>Perform follow-up</user_query>"
                ),
                // 桌面版真实输入：时间戳包装里带真实问题，仍按用户提问提取
                user_text(
                    "user",
                    "<timestamp>now</timestamp>\n<user_query>\n你好\n</user_query>"
                ),
            ],
        );
        let source = host_source(&db, "s-user");
        let messages = load_messages(&source).unwrap();
        let summary: Vec<(&str, &str, bool)> = messages
            .iter()
            .map(|m| (m.role.as_str(), m.content.as_str(), m.injected))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("user", "real question", false),
                (
                    "user",
                    "<system_reminder>\nsession reopened\n</system_reminder>",
                    true
                ),
                ("user", "[Previous conversation summary]: earlier", true),
                ("user", "plain greeting", false),
                ("user", "second", false),
                (
                    "user",
                    "[Previous conversation summary]: example <user_query>not a real question</user_query>",
                    true
                ),
                (
                    "user",
                    "<system_notification>\nThe following task has finished.\n</system_notification>\n<user_query>Perform follow-up</user_query>",
                    true
                ),
                ("user", "你好", false),
            ]
        );
        let turn_ids: Vec<_> = messages.iter().map(|m| m.turn_id.as_deref()).collect();
        assert_eq!(
            turn_ids,
            [
                Some("t1"),
                Some("t1"),
                Some("t1"),
                Some("t2"),
                Some("t3"),
                Some("t3"),
                Some("t3"),
                Some("t4")
            ]
        );
        assert!(!messages
            .iter()
            .any(|m| m.content.contains("not a real question") && !m.injected));
        assert!(!messages
            .iter()
            .any(|m| m.content.contains("Perform follow-up") && !m.injected));
    }

    fn daemon_storage() -> Option<(crate::test_support::TestHome, PathBuf)> {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return None;
        }
        let home = crate::test_support::TestHome::new();
        let storage = crate::grok_config::get_grok_config_dir().join("agent-host-daemon");
        Some((home, storage))
    }

    #[test]
    #[serial_test::serial]
    fn loads_linear_v2_messages_with_prefix_and_body_range() {
        let Some((_home, storage)) = daemon_storage() else {
            return;
        };
        let long_result = (1..=30)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let db = test_support::write_linear_host_session(
            &storage,
            "s-linear",
            &test_support::meta("s-linear", Some("Linear"), "/work", 1, None, false),
            &[
                user_text("system", "You are Grok."),
                user_text("user", "<user_info>env</user_info>"),
            ],
            &[
                // body 区间之前的旧行：不应出现在结果里
                user_text("user", "<user_query>stale prompt</user_query>"),
                user_text("assistant", "stale reply"),
            ],
            &[
                user_text(
                    "user",
                    "<timestamp>now</timestamp>\n<user_query>\n你好\n</user_query>",
                ),
                json!({
                    "role": "assistant",
                    "id": "msg-1",
                    "content": [
                        { "type": "reasoning", "text": "Think first" },
                        { "type": "text", "text": "Running it." },
                        { "type": "tool-call", "toolCallId": "call_1", "toolName": "Shell", "args": { "command": "ls -la" } }
                    ]
                }),
                json!({
                    "role": "tool",
                    "id": "msg-2",
                    "content": [
                        { "type": "tool-result", "toolCallId": "call_1", "toolName": "Shell", "result": long_result }
                    ]
                }),
                // 只有空 reasoning 的 assistant 消息被丢弃
                json!({ "role": "assistant", "content": [{ "type": "reasoning", "text": "" }] }),
                user_text("user", "<user_query>\n谢谢\n</user_query>"),
                user_text("assistant", "不客气"),
            ],
        );
        let source = host_source(&db, "s-linear");
        let messages = load_messages(&source).unwrap();
        let summary: Vec<(&str, bool)> = messages
            .iter()
            .map(|m| (m.role.as_str(), m.injected))
            .collect();
        assert_eq!(
            summary,
            [
                ("system", true),
                ("user", true),
                ("user", false),
                ("assistant", false),
                ("tool", false),
                ("user", false),
                ("assistant", false),
            ]
        );
        assert_eq!(messages[0].content, "You are Grok.");
        assert_eq!(messages[1].content, "<user_info>env</user_info>");
        assert_eq!(messages[2].content, "你好");
        assert_eq!(messages[2].id, None);
        assert!(!messages.iter().any(|m| m.content.contains("stale")));
        assert_eq!(messages[3].id.as_deref(), Some("msg-1"));
        assert!(matches!(
            &messages[3].blocks[2],
            SessionBlock::ToolCall { raw_name, .. } if raw_name == "Shell"
        ));
        assert!(matches!(
            &messages[4].blocks[0],
            SessionBlock::ToolResult { call_id, status: ToolStatus::Success, truncated: true, full: Some(_), .. }
                if call_id == "call_1"
        ));
        assert_eq!(messages[5].content, "谢谢");
        assert_eq!(messages[6].content, "不客气");

        let turn_ids: Vec<_> = messages[2..].iter().map(|m| m.turn_id.as_deref()).collect();
        assert_eq!(
            turn_ids,
            [Some("t1"), Some("t1"), Some("t1"), Some("t2"), Some("t2")]
        );

        // 长结果全文经 blob 引用回取
        let full = messages
            .iter()
            .flat_map(|message| &message.blocks)
            .find_map(|block| match block {
                SessionBlock::ToolResult {
                    full: Some(full), ..
                } => Some(full.clone()),
                _ => None,
            })
            .expect("long result needs a full reference");
        let validated =
            crate::session_manager::content::validate_source("grokbuild", &source).unwrap();
        assert_eq!(
            crate::session_manager::content::resolve_content_ref(&validated, &full).unwrap(),
            long_result
        );
    }

    #[test]
    #[serial_test::serial]
    fn loads_v1_summary_archives_before_active_window_and_supports_legacy_single() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let old_user_1 = user_text("user", "<user_query>old question 1</user_query>");
        let old_reply_1 = user_text("assistant", "old answer 1");
        let old_user_2 = user_text("user", "<user_query>old question 2</user_query>");
        let old_reply_2 = user_text("assistant", "old answer 2");
        let active_user = user_text("user", "<user_query>new question</user_query>");
        let active_reply = user_text("assistant", "new answer");
        let db = test_support::write_host_session_with_archives(
            &storage,
            "s-archive-v1",
            &test_support::simple_meta("s-archive-v1"),
            &[active_user, active_reply],
            &[&[old_user_1, old_reply_1], &[old_user_2, old_reply_2]],
        );
        let messages = load_messages(&host_source(&db, "s-archive-v1")).unwrap();
        let summary: Vec<(&str, &str)> = messages
            .iter()
            .map(|message| (message.role.as_str(), message.content.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("user", "old question 1"),
                ("assistant", "old answer 1"),
                ("user", "old question 2"),
                ("assistant", "old answer 2"),
                ("user", "new question"),
                ("assistant", "new answer"),
            ]
        );
        assert!(messages.iter().all(|message| !message.injected));
        let turn_ids: Vec<_> = messages
            .iter()
            .map(|message| message.turn_id.as_deref())
            .collect();
        assert_eq!(
            turn_ids,
            [
                Some("t1"),
                Some("t1"),
                Some("t2"),
                Some("t2"),
                Some("t3"),
                Some("t3")
            ]
        );

        let legacy_db = test_support::write_host_session_with_single_archive(
            &storage,
            "s-archive-legacy",
            &test_support::simple_meta("s-archive-legacy"),
            &[user_text("user", "<user_query>tail</user_query>")],
            &[user_text("user", "<user_query>legacy</user_query>")],
        );
        let legacy = load_messages(&host_source(&legacy_db, "s-archive-legacy")).unwrap();
        let legacy_content: Vec<_> = legacy.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(legacy_content, ["legacy", "tail"]);
    }

    #[test]
    #[serial_test::serial]
    fn loads_linear_v2_archives_before_active_window_and_skips_malformed_archive_rows() {
        let Some((_home, storage)) = daemon_storage() else {
            return;
        };
        let db = test_support::write_linear_host_session_with_archives(
            &storage,
            "s-linear-archive",
            &test_support::simple_meta("s-linear-archive"),
            &[
                user_text("system", "You are Grok."),
                user_text("user", "<user_info>env</user_info>"),
            ],
            &[user_text("user", "<user_query>stale prompt</user_query>")],
            &[
                user_text("user", "<user_query>new question</user_query>"),
                user_text("assistant", "new answer"),
            ],
            &[&[
                user_text("user", "<user_query>archived question</user_query>"),
                user_text("assistant", "archived answer"),
            ]],
        );
        let messages = load_messages(&host_source(&db, "s-linear-archive")).unwrap();
        let summary: Vec<(&str, &str, bool)> = messages
            .iter()
            .map(|message| {
                (
                    message.role.as_str(),
                    message.content.as_str(),
                    message.injected,
                )
            })
            .collect();
        // 与上游 forEachHydratedMessage 一致：压缩归档消息在 promptPrefix / summarySlot / body 之前
        assert_eq!(
            summary,
            vec![
                ("user", "archived question", false),
                ("assistant", "archived answer", false),
                ("system", "You are Grok.", true),
                ("user", "<user_info>env</user_info>", true),
                ("user", "new question", false),
                ("assistant", "new answer", false),
            ]
        );
        let turn_ids: Vec<_> = messages
            .iter()
            .map(|message| message.turn_id.as_deref())
            .collect();
        assert_eq!(
            turn_ids,
            [
                Some("t1"),
                Some("t1"),
                Some("t1"),
                Some("t1"),
                Some("t2"),
                Some("t2")
            ]
        );

        let bad_db = test_support::write_linear_host_session_with_archives(
            &storage,
            "s-linear-archive-bad",
            &test_support::simple_meta("s-linear-archive-bad"),
            &[],
            &[],
            &[user_text(
                "user",
                "<user_query>tail still works</user_query>",
            )],
            &[&[user_text("assistant", "lost archive")]],
        );
        {
            let conn = Connection::open(&bad_db).unwrap();
            conn.execute(
                "UPDATE cursorDiskKV SET value = ?1 WHERE key = ?2",
                rusqlite::params![vec![0u8; 10], format!("{ARCHIVES_ROW_PREFIX}{:012}", 0)],
            )
            .unwrap();
        }
        let bad = load_messages(&host_source(&bad_db, "s-linear-archive-bad")).unwrap();
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].content, "tail still works");
    }

    #[test]
    fn archive_row_decoder_checks_fixed_layout() {
        let archive_id: Vec<u8> = (0..32).collect();
        let mut row = archive_id.clone();
        row.extend_from_slice(&0u16.to_le_bytes());
        row.extend_from_slice(&1u32.to_le_bytes());
        row.extend_from_slice(&2u32.to_le_bytes());
        assert_eq!(
            archive_id_from_row(SqlValue::Blob(row.clone())),
            Some(archive_id.clone())
        );

        let mut with_slot = archive_id.clone();
        with_slot.extend_from_slice(&1u16.to_le_bytes());
        with_slot.extend_from_slice(&[7u8; 32]);
        with_slot.extend_from_slice(&1u32.to_le_bytes());
        with_slot.extend_from_slice(&2u32.to_le_bytes());
        assert_eq!(
            archive_id_from_row(SqlValue::Blob(with_slot.clone())),
            Some(archive_id.clone())
        );

        let mut short = row.clone();
        short.truncate(41);
        assert_eq!(archive_id_from_row(SqlValue::Blob(short)), None);
        let mut extra = row.clone();
        extra.push(0);
        assert_eq!(archive_id_from_row(SqlValue::Blob(extra)), None);
        let mut reversed = row;
        reversed.truncate(ARCHIVE_ROW_FIXED_BYTES - 8);
        reversed.extend_from_slice(&2u32.to_le_bytes());
        reversed.extend_from_slice(&1u32.to_le_bytes());
        assert_eq!(archive_id_from_row(SqlValue::Blob(reversed)), None);
    }

    #[test]
    #[serial_test::serial]
    fn tool_result_part_and_message_error_flags_drive_status() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = test_support::write_host_session(
            &storage,
            "s-tool-error",
            &test_support::simple_meta("s-tool-error"),
            &[
                user_text("user", "<user_query>read</user_query>"),
                json!({
                    "role": "tool",
                    "content": [
                        { "type": "tool-result", "toolCallId": "c1", "toolName": "Read", "result": "Error: file not found", "isError": true },
                        { "type": "tool-result", "toolCallId": "c2", "toolName": "Shell", "result": "exit: 1\nfailed", "isError": true },
                        { "type": "tool-result", "toolCallId": "c3", "toolName": "Read", "result": "ok", "isError": false }
                    ]
                }),
                // 真实 Grok Build 2.x 形状：失败标记在消息级 providerOptions，tool-result part 无 isError
                json!({
                    "role": "tool",
                    "id": "msg-hl-error",
                    "content": [
                        { "type": "tool-result", "toolCallId": "c4", "toolName": "StrReplace", "result": "The string to replace was not found in the file." }
                    ],
                    "providerOptions": {
                        "cursor": {
                            "highLevelToolCallResult": { "isError": true, "rawErrorMessages": ["The string to replace was not found"] }
                        }
                    }
                }),
                json!({
                    "role": "tool",
                    "id": "msg-hl-shell-error",
                    "content": [
                        { "type": "tool-result", "toolCallId": "c5", "toolName": "Shell", "result": "Rejected: Denied by permission policy" }
                    ],
                    "providerOptions": {
                        "cursor": { "highLevelToolCallResult": { "isError": true } }
                    }
                }),
                json!({
                    "role": "tool",
                    "id": "msg-hl-ok",
                    "content": [
                        { "type": "tool-result", "toolCallId": "c6", "toolName": "Read", "result": "ok" }
                    ],
                    "providerOptions": {
                        "cursor": { "highLevelToolCallResult": { "isError": false } }
                    }
                }),
            ],
        );
        let messages = load_messages(&host_source(&db, "s-tool-error")).unwrap();
        let blocks: Vec<&SessionBlock> = messages
            .iter()
            .filter(|message| message.role == "tool")
            .flat_map(|message| &message.blocks)
            .collect();
        assert_eq!(blocks.len(), 6);
        assert!(matches!(
            blocks[0],
            SessionBlock::ToolResult { call_id, status: ToolStatus::Error, exit_code: None, .. }
                if call_id == "c1"
        ));
        assert!(matches!(
            blocks[1],
            SessionBlock::ToolResult { call_id, status: ToolStatus::Error, exit_code: Some(1), .. }
                if call_id == "c2"
        ));
        assert!(matches!(
            blocks[2],
            SessionBlock::ToolResult { call_id, status: ToolStatus::Success, exit_code: None, .. }
                if call_id == "c3"
        ));
        assert!(matches!(
            blocks[3],
            SessionBlock::ToolResult { call_id, status: ToolStatus::Error, exit_code: None, .. }
                if call_id == "c4"
        ));
        assert!(matches!(
            blocks[4],
            SessionBlock::ToolResult { call_id, status: ToolStatus::Error, exit_code: None, .. }
                if call_id == "c5"
        ));
        assert!(matches!(
            blocks[5],
            SessionBlock::ToolResult { call_id, status: ToolStatus::Success, exit_code: None, .. }
                if call_id == "c6"
        ));

        // 消息级 isError=true 时即使文本带 exit: 0 也按失败处理
        assert_eq!(
            result_status("exit: 0\nok", true),
            (ToolStatus::Error, None)
        );
    }

    #[test]
    #[serial_test::serial]
    fn rejects_malformed_linear_root_and_unknown_manifest_version() {
        let Some((_home, storage)) = daemon_storage() else {
            return;
        };
        let db = test_support::write_linear_host_session(
            &storage,
            "s-bad-root",
            &test_support::simple_meta("s-bad-root"),
            &[],
            &[],
            &[user_text("user", "<user_query>hi</user_query>")],
        );
        let source = host_source(&db, "s-bad-root");
        let root_hex: String = {
            let conn = Connection::open(&db).unwrap();
            read_manifest(&conn)
                .unwrap()
                .unwrap()
                .get("latestRootBlobIdHex")
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        };

        let set_root = |bytes: &[u8]| {
            let conn = Connection::open(&db).unwrap();
            let hex = hex_encode(&Sha256::digest(bytes));
            conn.execute(
                "INSERT OR REPLACE INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![format!("{BLOB_KEY_PREFIX}{hex}"), bytes],
            )
            .unwrap();
            let mut manifest: Value = read_manifest(&conn).unwrap().unwrap();
            manifest["latestRootBlobIdHex"] = Value::String(hex);
            conn.execute(
                "UPDATE ItemTable SET value = ?1 WHERE key = ?2",
                rusqlite::params![manifest.to_string(), MANIFEST_KEY],
            )
            .unwrap();
        };
        // 截断：不足 4 字节
        set_root(&[0, 1]);
        assert!(load_messages(&source).unwrap_err().contains("too short"));

        // 头长度越界
        set_root(&[0xff, 0xff, 0xff, 0x7f, b'{', b'}']);
        assert!(load_messages(&source).unwrap_err().contains("overruns"));

        // 非法 JSON
        set_root(&[2, 0, 0, 0, b'n', b'o']);
        assert!(load_messages(&source).unwrap_err().contains("invalid"));

        // 不支持的根版本
        let header = json!({
            "version": 2,
            "promptPrefix": [],
            "summarySlot": [],
            "body": [0, 0],
            "turns": [0, 0],
            "archives": [0, 0],
        });
        let header_bytes = serde_json::to_vec(&header).unwrap();
        let mut root = (header_bytes.len() as u32).to_le_bytes().to_vec();
        root.extend_from_slice(&header_bytes);
        set_root(&root);
        assert!(load_messages(&source).unwrap_err().contains("version"));

        // 未知 manifestVersion
        let conn = Connection::open(&db).unwrap();
        let mut manifest: Value = read_manifest(&conn).unwrap().unwrap();
        manifest["latestRootBlobIdHex"] = Value::String(root_hex);
        manifest["manifestVersion"] = Value::from(3);
        conn.execute(
            "UPDATE ItemTable SET value = ?1 WHERE key = ?2",
            rusqlite::params![manifest.to_string(), MANIFEST_KEY],
        )
        .unwrap();
        let err = load_messages(&source).unwrap_err();
        assert!(
            err.contains("Unsupported Grok Build 2.x session manifest version: 3"),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn validates_host_source_and_rejects_outside_or_mismatched_paths() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = default_session(&storage, "s-valid");
        let source = host_source(&db, "s-valid");
        assert_eq!(validate_host_source(&source).unwrap().1, "s-valid");

        let outside = tempdir().unwrap();
        let outside_dir = outside.path().join("sessions/evil");
        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join("session.sqlite"), b"").unwrap();
        let outside_source = host_source(&outside_dir.join("session.sqlite"), "evil");
        assert!(validate_host_source(&outside_source)
            .unwrap_err()
            .contains("outside"));

        assert!(
            validate_host_source(&host_source(&db.with_file_name("other.sqlite"), "s-valid"))
                .is_err()
        );
        assert!(validate_host_source(&host_source(&db, "someone-else")).is_err());
        assert!(validate_host_source("grokbuild-sqlite:/tmp/session.sqlite").is_err());

        #[cfg(unix)]
        {
            let link_dir = storage.join("sessions/link-session");
            let target = outside.path().join("target-session");
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("session.sqlite"), b"").unwrap();
            std::os::unix::fs::symlink(&target, &link_dir).unwrap();
            let linked = host_source(&link_dir.join("session.sqlite"), "link-session");
            assert!(validate_host_source(&linked).is_err());
        }
    }

    fn write_subagent_registry(storage: &Path, rows: &[(&str, &str)]) {
        let conn = Connection::open(storage.join("data.sqlite")).expect("open registry db");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);",
        )
        .expect("create registry table");
        for (key, value) in rows {
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![key, value],
            )
            .expect("insert registry row");
        }
    }

    fn write_data_sqlite_rows(storage: &Path, items: &[(&str, &str)], blobs: &[(&str, Vec<u8>)]) {
        fs::create_dir_all(storage).expect("create storage dir");
        let conn = Connection::open(storage.join("data.sqlite")).expect("open data db");
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);
             CREATE TABLE IF NOT EXISTS cursorDiskKV (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);",
        )
        .expect("create data tables");
        for (key, value) in items {
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![key, value],
            )
            .expect("insert item row");
        }
        for (key, value) in blobs {
            conn.execute(
                "INSERT INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                rusqlite::params![key, value],
            )
            .expect("insert blob row");
        }
    }

    fn data_sqlite_keys(data_db: &Path) -> (Vec<String>, Vec<String>) {
        let conn = Connection::open(data_db).expect("open data db");
        let items = conn
            .prepare("SELECT key FROM ItemTable ORDER BY key")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        let blobs = conn
            .prepare("SELECT key FROM cursorDiskKV ORDER BY key")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        (items, blobs)
    }

    fn invocation_record(
        parent_id: &str,
        root_id: &str,
        tool_call_id: &str,
        child_id: &str,
    ) -> Vec<u8> {
        DurableSubagentInvocationRecord {
            parent_session_id: parent_id.into(),
            root_session_id: root_id.into(),
            parent_tool_call_id: tool_call_id.into(),
            child_session_id: child_id.into(),
        }
        .encode_to_vec()
    }

    #[test]
    #[serial_test::serial]
    fn delete_cli_host_session_cleans_transcripts_leases_and_data_records() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let child = default_session(&storage, "s-child");
        let sibling = default_session(&storage, "s-keep");
        let parent_source = host_source(&parent, "s-parent");
        let project_rel = "projects/p";
        let project_dir = storage.join(project_rel);
        let transcripts = project_dir.join("agent-transcripts");
        fs::create_dir_all(transcripts.join("s-parent/subagents")).unwrap();
        fs::write(transcripts.join("s-parent/s-parent.jsonl"), "{}\n").unwrap();
        fs::write(transcripts.join("s-parent/subagents/s-child.jsonl"), "{}\n").unwrap();
        fs::write(transcripts.join("s-parent/subagents/s-keep.jsonl"), "{}\n").unwrap();
        fs::write(transcripts.join("s-keep.jsonl"), "{}\n").unwrap();

        let leases = storage.join("session-leases");
        fs::create_dir_all(&leases).unwrap();
        for id in ["s-parent", "s-child", "s-keep"] {
            fs::write(leases.join(format!("{id}.lock")), format!("{id}\n")).unwrap();
        }
        let writers = storage.join("session-writers");
        fs::create_dir_all(&writers).unwrap();
        for id in ["s-parent", "s-child", "s-keep"] {
            fs::write(writers.join(format!("{id}.lock")), b"").unwrap();
        }

        let exec = |parent_json: String| {
            format!(
                "{{\"projectDir\":\"{}\",\"workspacePaths\":[\"C:\\\\work\"]{parent_json}}}",
                project_dir.display().to_string().replace('\\', "\\\\")
            )
        };
        let parent_key = format!("{EXEC_CONFIG_KEY_PREFIX}s-parent");
        let child_key = format!("{EXEC_CONFIG_KEY_PREFIX}s-child");
        let keep_key = format!("{EXEC_CONFIG_KEY_PREFIX}s-keep");
        let keep_child_row = format!("{SUBAGENT_CHILD_PREFIX}s-keep:call_keep");
        let parent_child_row = format!("{SUBAGENT_CHILD_PREFIX}s-parent:call_1");
        let other_child_row = format!("{SUBAGENT_CHILD_PREFIX}s-parent-other:call_1");
        let invocation_parent_key =
            format!("{SUBAGENT_INVOCATION_KEY_PREFIX}s-parent:s-parent:call_1");
        let invocation_child_key =
            format!("{SUBAGENT_INVOCATION_KEY_PREFIX}s-child:s-parent:call_2");
        let invocation_keep_key =
            format!("{SUBAGENT_INVOCATION_KEY_PREFIX}s-keep:s-keep:call_keep");
        let keep_model = format!("{REQUESTED_MODEL_KEY_PREFIX}s-keep");
        let parent_model = format!("{REQUESTED_MODEL_KEY_PREFIX}s-parent");
        let exact_suffixes = [
            format!("{SUBAGENT_CHILD_PREFIX}s-keep:call_keep"),
            format!("{ANNOUNCED_SKILLS_KEY_PREFIX}s-keep"),
            format!("{ANNOUNCED_SKILLS_KEY_PREFIX}s-parent"),
            format!("{MEMORY_PRESENTED_KEY_PREFIX}s-keep"),
            format!("{SESSION_HOST_KEY_PREFIX}s-keep:1:abc:writer"),
            format!("{SESSION_HOST_KEY_PREFIX}s-parent:2:def:writer"),
        ];
        let answered_keep_key = format!("{ANSWERED_QUESTION_KEY_PREFIX}s-keep:call:question");
        let answered_parent_key = format!("{ANSWERED_QUESTION_KEY_PREFIX}s-parent:call:answer");
        let mut item_rows: Vec<(String, String)> = vec![
            (parent_key.clone(), exec(String::new())),
            (
                child_key.clone(),
                exec(
                    ",\"parent\":{\"parentSessionId\":\"s-parent\",\"rootSessionId\":\"s-parent\"}"
                        .into(),
                ),
            ),
            (keep_key.clone(), exec(String::new())),
            (other_child_row.clone(), "\"s-keep-2\"".into()),
            (parent_child_row.clone(), "\"s-child\"".into()),
            (keep_child_row.clone(), "\"s-keep-child\"".into()),
            (
                format!("{MEMORY_ENABLED_KEY_PREFIX}s-parent"),
                "true".into(),
            ),
            (format!("{MEMORY_ENABLED_KEY_PREFIX}s-keep"), "true".into()),
        ];
        for key in &exact_suffixes {
            item_rows.push((key.clone(), "value".into()));
        }
        let item_refs: Vec<(&str, &str)> = item_rows
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let blobs: Vec<(&str, Vec<u8>)> = vec![
            (&parent_model, b"parent-model".to_vec()),
            (&keep_model, b"keep-model".to_vec()),
            (
                &invocation_parent_key,
                invocation_record("s-parent", "s-parent", "call_1", "s-child"),
            ),
            (
                &invocation_child_key,
                invocation_record("s-child", "s-parent", "call_2", "s-child"),
            ),
            (
                &invocation_keep_key,
                invocation_record("s-keep", "s-keep", "call_keep", "s-keep-child"),
            ),
            (&answered_keep_key, b"question".to_vec()),
            (&answered_parent_key, b"answer".to_vec()),
        ];
        write_data_sqlite_rows(&storage, &item_refs, &blobs);

        assert!(
            crate::session_manager::delete_session("grokbuild", "s-parent", &parent_source)
                .expect("delete with cleanup should succeed")
        );

        assert!(!parent.parent().unwrap().exists());
        assert!(!child.parent().unwrap().exists());
        assert!(sibling.parent().unwrap().exists());
        assert!(!transcripts.join("s-parent").exists());
        assert!(!leases.join("s-parent.lock").exists());
        assert!(!leases.join("s-child.lock").exists());
        assert!(leases.join("s-keep.lock").exists());
        assert!(!writers.join("s-parent.lock").exists());
        assert!(!writers.join("s-child.lock").exists());
        assert!(writers.join("s-keep.lock").exists());
        assert!(transcripts.join("s-keep.jsonl").exists());

        let (items, blobs) = data_sqlite_keys(&storage.join("data.sqlite"));
        let all_items = items.join("\n");
        let all_blobs = blobs.join("\n");
        for id in ["s-parent", "s-child"] {
            assert!(
                !items
                    .iter()
                    .any(|key| key.ends_with(&format!(":{id}")) || key.contains(&format!(":{id}:"))),
                "leftover item row for {id}: {all_items}"
            );
            assert!(
                !blobs
                    .iter()
                    .any(|key| key.ends_with(&format!(":{id}")) || key.contains(&format!(":{id}:"))),
                "leftover blob row for {id}: {all_blobs}"
            );
        }
        assert!(items.contains(&keep_key), "{all_items}");
        assert!(items.contains(&keep_child_row), "{all_items}");
        assert!(items.contains(&other_child_row), "{all_items}");
        assert!(!transcripts
            .join("s-parent/subagents/s-child.jsonl")
            .exists());
    }

    #[test]
    #[serial_test::serial]
    fn delete_cli_host_session_cleans_transcripts_by_scan_without_valid_exec_config() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let child = default_session(&storage, "s-child");
        let sibling = default_session(&storage, "s-keep");
        let source = host_source(&parent, "s-parent");
        let transcripts = storage.join("projects/p/agent-transcripts");
        fs::create_dir_all(transcripts.join("s-parent/subagents")).unwrap();
        fs::create_dir_all(transcripts.join("s-child")).unwrap();
        fs::create_dir_all(transcripts.join("s-keep/subagents")).unwrap();
        fs::write(transcripts.join("s-parent.jsonl"), "{}\n").unwrap();
        fs::write(transcripts.join("s-child").join("s-child.jsonl"), "{}\n").unwrap();
        fs::write(transcripts.join("s-parent/subagents/s-child.jsonl"), "{}\n").unwrap();
        fs::write(
            transcripts.join("s-keep/subagents/s-keep-child.jsonl"),
            "{}\n",
        )
        .unwrap();

        // execConfig 损坏时回退到按 ID 扫描，且损坏记录本身也在最后被清理。
        let broken = format!("{EXEC_CONFIG_KEY_PREFIX}s-parent");
        let child_row = format!("{SUBAGENT_CHILD_PREFIX}s-parent:call_1");
        write_data_sqlite_rows(
            &storage,
            &[(&broken, "{not json"), (&child_row, "\"s-child\"")],
            &[],
        );

        assert!(crate::session_manager::delete_session("grokbuild", "s-parent", &source).unwrap());
        assert!(!parent.parent().unwrap().exists());
        assert!(!child.parent().unwrap().exists());
        assert!(sibling.parent().unwrap().exists());
        assert!(!transcripts.join("s-parent.jsonl").exists());
        assert!(!transcripts.join("s-parent").exists());
        assert!(!transcripts.join("s-child").exists());
        assert!(transcripts
            .join("s-keep/subagents/s-keep-child.jsonl")
            .exists());
        let (items, _) = data_sqlite_keys(&storage.join("data.sqlite"));
        assert!(!items.contains(&broken));
    }

    #[test]
    #[serial_test::serial]
    fn delete_cli_host_session_skips_transcripts_outside_storage_projects() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let source = host_source(&parent, "s-parent");
        let outside = tempdir().unwrap();
        let outside_transcript = outside.path().join("agent-transcripts/s-parent");
        fs::create_dir_all(&outside_transcript).unwrap();
        fs::write(outside_transcript.join("s-parent.jsonl"), "{}\n").unwrap();
        let exec_key = format!("{EXEC_CONFIG_KEY_PREFIX}s-parent");
        let exec = json!({ "projectDir": outside.path() }).to_string();
        write_data_sqlite_rows(&storage, &[(&exec_key, &exec)], &[]);
        fs::create_dir_all(storage.join("projects/p")).unwrap();

        assert!(crate::session_manager::delete_session("grokbuild", "s-parent", &source).unwrap());
        assert!(!parent.parent().unwrap().exists());
        assert!(outside_transcript.exists());
        let (items, _) = data_sqlite_keys(&storage.join("data.sqlite"));
        assert!(
            !items.contains(&exec_key),
            "outside transcript is intentionally skipped and the session row is still cleaned"
        );
    }

    #[test]
    #[serial_test::serial]
    fn delete_cli_host_session_tolerates_missing_cleanup_targets() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let source = host_source(&parent, "s-parent");
        // 未创建 session-leases、projects/transcript、data.sqlite，且 execConfig 缺失
        assert!(crate::session_manager::delete_session("grokbuild", "s-parent", &source).unwrap());
        assert!(!parent.parent().unwrap().exists());
    }

    #[test]
    #[serial_test::serial]
    fn delete_cli_host_session_defers_data_cleanup_until_files_are_removed() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let source = host_source(&parent, "s-parent");
        let exec_key = format!("{EXEC_CONFIG_KEY_PREFIX}s-parent");
        write_data_sqlite_rows(&storage, &[(&exec_key, "{}")], &[]);
        // 用目录占据 session-leases/<id>.lock：remove_file 在所有平台都会失败
        let lease_dir = storage.join("session-leases/s-parent.lock");
        fs::create_dir_all(&lease_dir).unwrap();

        assert!(crate::session_manager::delete_session("grokbuild", "s-parent", &source).unwrap());
        assert!(!parent.parent().unwrap().exists());
        assert!(lease_dir.exists());
        let (items, _) = data_sqlite_keys(&storage.join("data.sqlite"));
        assert!(
            items.contains(&exec_key),
            "data.sqlite must be kept until files are removed"
        );

        fs::remove_dir_all(&lease_dir).unwrap();
        cleanup_data_sqlite_records(&storage.join("data.sqlite"), &["s-parent".to_string()])
            .unwrap();
        let (items, _) = data_sqlite_keys(&storage.join("data.sqlite"));
        assert!(!items.contains(&exec_key));
    }

    #[test]
    #[serial_test::serial]
    fn cleanup_data_sqlite_removes_only_exact_session_keys_not_range_neighbors() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let data_db = storage.join("data.sqlite");
        let owned_prefix = format!("{SUBAGENT_CHILD_PREFIX}s-parent:call_1");
        let neighbor_prefix = format!("{SUBAGENT_CHILD_PREFIX}s-parent-other:call_1");
        // 同会话前缀下的其他子键（例如同一 sessionHost 的第二个 writer）属于同一会话，
        // 应与 Grok 自身清理一致；这里验证相邻会话 `s-parent-other` 不受影响。
        let owned_host = format!("{SESSION_HOST_KEY_PREFIX}s-parent:2:def:writer");
        let neighbor_host = format!("{SESSION_HOST_KEY_PREFIX}s-parent-other:2:def:writer");
        let exact = format!("{EXEC_CONFIG_KEY_PREFIX}s-parent");
        let other = format!("{EXEC_CONFIG_KEY_PREFIX}s-keep");
        let answered = format!("{ANSWERED_QUESTION_KEY_PREFIX}s-parent:call:answer");
        let answered_other = format!("{ANSWERED_QUESTION_KEY_PREFIX}s-parent-other:call:answer");
        let items = [
            (owned_prefix.as_str(), "owned"),
            (neighbor_prefix.as_str(), "neighbor"),
            (owned_host.as_str(), "owned"),
            (neighbor_host.as_str(), "neighbor"),
            (exact.as_str(), "{}"),
            (other.as_str(), "{}"),
        ];
        let blobs: Vec<(&str, Vec<u8>)> = vec![
            (answered.as_str(), b"answer".to_vec()),
            (answered_other.as_str(), b"answer".to_vec()),
        ];
        write_data_sqlite_rows(&storage, &items, &blobs);

        cleanup_data_sqlite_records(&data_db, &["s-parent".to_string()]).unwrap();
        let (items, blobs) = data_sqlite_keys(&data_db);
        assert!(!items.contains(&owned_prefix), "{items:?}");
        assert!(!items.contains(&owned_host), "{items:?}");
        assert!(!items.contains(&exact), "{items:?}");
        assert!(items.contains(&neighbor_prefix), "{items:?}");
        assert!(items.contains(&neighbor_host), "{items:?}");
        assert!(items.contains(&other), "{items:?}");
        assert!(!blobs.contains(&answered), "{blobs:?}");
        assert!(blobs.contains(&answered_other), "{blobs:?}");
    }

    #[test]
    #[serial_test::serial]
    fn cleanup_data_sqlite_tolerates_locked_database_and_unrelated_schema() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let data_db = storage.join("data.sqlite");
        write_data_sqlite_rows(
            &storage,
            &[(&format!("{EXEC_CONFIG_KEY_PREFIX}s-parent"), "{}")],
            &[],
        );
        let holder = Connection::open(&data_db).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let start = std::time::Instant::now();
        let error = cleanup_data_sqlite_records(&data_db, &["s-parent".to_string()])
            .expect_err("busy database should return an error after busy timeout");
        assert!(
            start.elapsed() >= Duration::from_millis(3_000),
            "busy timeout too short"
        );
        assert!(
            error.contains("cleanup transaction") || error.contains("Cannot start"),
            "{error}"
        );
        let _ = holder.execute_batch("ROLLBACK;");
        cleanup_data_sqlite_records(&data_db, &["s-parent".to_string()])
            .expect("cleanup succeeds once lock is released");
        let (items, _) = data_sqlite_keys(&data_db);
        assert!(items.is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn delete_cli_host_session_removes_directory_and_cascades_subagents() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = default_session(&storage, "s-del");
        let sibling = default_session(&storage, "s-keep");
        let child_db = default_session(&storage, "s-child");
        let grandchild_db = default_session(&storage, "s-grandchild");
        let source = host_source(&db, "s-del");
        let session_dir = db.parent().unwrap().to_path_buf();
        let child_dir = child_db.parent().unwrap().to_path_buf();
        let grandchild_dir = grandchild_db.parent().unwrap().to_path_buf();
        write_subagent_registry(
            &storage,
            &[
                ("agentHostDaemon:subagentChild:s-del:call_1", "\"s-child\""),
                (
                    "agentHostDaemon:subagentChild:s-child:call_2",
                    "\"s-grandchild\"",
                ),
            ],
        );

        assert!(
            crate::session_manager::delete_session("grokbuild", "s-del", &source)
                .expect("CLI 2.x session deletion should succeed")
        );
        assert!(!session_dir.exists());
        assert!(!child_dir.exists());
        assert!(!grandchild_dir.exists());
        assert!(sibling.parent().unwrap().exists());
    }

    #[test]
    #[serial_test::serial]
    fn delete_desktop_host_session_is_still_refused() {
        let Some((_home, _storage)) = host_storage() else {
            return;
        };
        let daemon_storage = crate::grok_config::get_grok_config_dir().join("agent-host-daemon");
        let daemon_db = test_support::write_linear_host_session(
            &daemon_storage,
            "s-daemon-del",
            &test_support::simple_meta("s-daemon-del"),
            &[],
            &[],
            &[user_text("user", "<user_query>daemon</user_query>")],
        );
        let daemon_source = host_source(&daemon_db, "s-daemon-del");
        let daemon_dir = daemon_db.parent().unwrap().to_path_buf();
        let error =
            crate::session_manager::delete_session("grokbuild", "s-daemon-del", &daemon_source)
                .expect_err("Grok Build 2.x desktop session deletion must be refused");
        assert!(
            error.contains("Delete this session in Grok Build"),
            "{error}"
        );
        assert!(daemon_dir.exists());
    }

    #[test]
    #[serial_test::serial]
    fn delete_cli_host_session_rejects_mismatched_meta_and_active_sessions() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = default_session(&storage, "s-del");
        let source = host_source(&db, "s-del");
        let session_dir = db.parent().unwrap().to_path_buf();

        assert!(crate::session_manager::delete_session("grokbuild", "wrong-id", &source).is_err());
        assert!(session_dir.exists());

        let mut meta = test_support::simple_meta("s-del");
        meta["sessionId"] = Value::String("other-id".into());
        fs::write(
            session_dir.join("meta.json"),
            serde_json::to_string(&meta).unwrap(),
        )
        .unwrap();
        assert!(crate::session_manager::delete_session("grokbuild", "s-del", &source).is_err());
        assert!(session_dir.exists());
        fs::write(
            session_dir.join("meta.json"),
            serde_json::to_string(&test_support::simple_meta("s-del")).unwrap(),
        )
        .unwrap();

        fs::write(
            storage.join("active_sessions.json"),
            json!([{ "session_id": "s-del", "pid": 1 }]).to_string(),
        )
        .unwrap();
        assert!(crate::session_manager::delete_session("grokbuild", "s-del", &source).is_err());
        assert!(session_dir.exists());

        fs::write(storage.join("active_sessions.json"), "[]").unwrap();
        let config_active = crate::grok_config::get_grok_config_dir().join("active_sessions.json");
        fs::write(
            config_active,
            json!([{ "session_id": "s-del", "pid": 1 }]).to_string(),
        )
        .unwrap();
        assert!(crate::session_manager::delete_session("grokbuild", "s-del", &source).is_err());
        assert!(session_dir.exists());

        // active_sessions.json 存在但无法解析时保守拒绝删除，避免误删正在使用的会话
        fs::write(storage.join("active_sessions.json"), "{not json").unwrap();
        let error = crate::session_manager::delete_session("grokbuild", "s-del", &source)
            .expect_err("malformed active_sessions.json must refuse deletion");
        assert!(
            error.contains("Cannot check whether Grok Build is using this session"),
            "{error}"
        );
        assert!(session_dir.exists());

        fs::write(storage.join("active_sessions.json"), "{}").unwrap();
        let error = crate::session_manager::delete_session("grokbuild", "s-del", &source)
            .expect_err("non-array active_sessions.json must refuse deletion");
        assert!(
            error.contains("Cannot check whether Grok Build is using this session"),
            "{error}"
        );
        assert!(session_dir.exists());
    }

    #[test]
    #[serial_test::serial]
    #[allow(clippy::incompatible_msrv)]
    fn delete_cli_host_session_refuses_held_writer_lock_and_keeps_lock_until_deleted() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = default_session(&storage, "s-locked");
        let source = host_source(&db, "s-locked");
        let session_dir = db.parent().unwrap().to_path_buf();
        let lock_dir = storage.join("session-writers");
        fs::create_dir_all(&lock_dir).unwrap();
        let lock_path = lock_dir.join("s-locked.lock");
        fs::write(&lock_path, b"").unwrap();

        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap();
        held.lock().unwrap();
        let error = crate::session_manager::delete_session("grokbuild", "s-locked", &source)
            .expect_err("held writer lock must refuse deletion");
        assert!(error.contains("open in Grok Build"), "{error}");
        assert!(session_dir.exists());
        drop(held);

        assert!(crate::session_manager::delete_session("grokbuild", "s-locked", &source).unwrap());
        assert!(!session_dir.exists());
        assert!(!lock_path.exists());
    }

    #[test]
    #[serial_test::serial]
    #[allow(clippy::incompatible_msrv)]
    fn delete_cli_host_session_refuses_when_any_child_is_locked_and_deletes_nothing() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let child = default_session(&storage, "s-child");
        let parent_source = host_source(&parent, "s-parent");
        let parent_dir = parent.parent().unwrap().to_path_buf();
        let child_dir = child.parent().unwrap().to_path_buf();
        write_subagent_registry(
            &storage,
            &[(
                "agentHostDaemon:subagentChild:s-parent:call_1",
                "\"s-child\"",
            )],
        );
        let lock_dir = storage.join("session-writers");
        fs::create_dir_all(&lock_dir).unwrap();
        let child_lock = lock_dir.join("s-child.lock");
        fs::write(&child_lock, b"").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&child_lock)
            .unwrap();
        held.lock().unwrap();

        let error = crate::session_manager::delete_session("grokbuild", "s-parent", &parent_source)
            .expect_err("locked child must refuse parent deletion");
        assert!(error.contains("open in Grok Build"), "{error}");
        assert!(parent_dir.exists());
        assert!(child_dir.exists());
    }

    #[test]
    #[serial_test::serial]
    fn delete_cli_host_session_rejects_malicious_child_id() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let parent_source = host_source(&parent, "s-parent");
        let parent_dir = parent.parent().unwrap().to_path_buf();
        let outside = tempdir().unwrap();
        let outside_dir = outside.path().join("victim");
        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join("keep.txt"), "keep").unwrap();
        write_subagent_registry(
            &storage,
            &[(
                "agentHostDaemon:subagentChild:s-parent:call_1",
                "\"../victim\"",
            )],
        );
        assert!(
            crate::session_manager::delete_session("grokbuild", "s-parent", &parent_source)
                .is_err()
        );
        assert!(parent_dir.exists());
        assert!(outside_dir.join("keep.txt").exists());
    }

    #[test]
    #[serial_test::serial]
    #[cfg(unix)]
    fn delete_cli_host_session_skips_symlinked_child_without_touching_target() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let parent_source = host_source(&parent, "s-parent");
        let parent_dir = parent.parent().unwrap().to_path_buf();
        let outside = tempdir().unwrap();
        let outside_dir = outside.path().join("victim");
        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join("keep.txt"), "keep").unwrap();
        let linked_dir = storage.join("sessions").join("s-linked-child");
        std::os::unix::fs::symlink(&outside_dir, &linked_dir).unwrap();
        write_subagent_registry(
            &storage,
            &[(
                "agentHostDaemon:subagentChild:s-parent:call_1",
                "\"s-linked-child\"",
            )],
        );
        assert!(
            crate::session_manager::delete_session("grokbuild", "s-parent", &parent_source).is_ok()
        );
        assert!(!parent_dir.exists());
        assert!(linked_dir.exists());
        assert!(outside_dir.join("keep.txt").exists());
    }

    #[test]
    #[serial_test::serial]
    fn delete_cli_host_session_refuses_when_subagent_registry_is_unreadable() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let parent = default_session(&storage, "s-parent");
        let parent_source = host_source(&parent, "s-parent");
        let parent_dir = parent.parent().unwrap().to_path_buf();
        fs::write(storage.join("data.sqlite"), b"not a sqlite db").unwrap();
        let error = crate::session_manager::delete_session("grokbuild", "s-parent", &parent_source)
            .expect_err("unreadable registry must refuse deletion");
        assert!(
            error.contains("Cannot verify Grok Build 2.x subagent sessions"),
            "{error}"
        );
        assert!(parent_dir.exists());
    }

    #[test]
    #[serial_test::serial]
    fn loads_uncheckpointed_wal_messages_while_writer_is_open() {
        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = test_support::write_host_session(
            &storage,
            "s-live-wal",
            &test_support::simple_meta("s-live-wal"),
            &[user_text(
                "user",
                "<user_query>before wal write</user_query>",
            )],
        );
        let conn = Connection::open(&db).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        conn.execute_batch("PRAGMA wal_autocheckpoint=0; PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        let manifest_text: String = conn
            .query_row(
                "SELECT value FROM ItemTable WHERE key = ?1",
                [MANIFEST_KEY],
                |row| row.get(0),
            )
            .unwrap();
        let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
        let root_key = format!(
            "{BLOB_KEY_PREFIX}{}",
            manifest["latestRootBlobIdHex"].as_str().unwrap()
        );
        let message_key: String = conn
            .query_row(
                "SELECT key FROM cursorDiskKV WHERE key <> ?1 LIMIT 1",
                [&root_key],
                |row| row.get(0),
            )
            .unwrap();
        let updated = serde_json::to_vec(&json!({
            "role": "user",
            "content": "<user_query>after wal write</user_query>",
        }))
        .unwrap();
        conn.execute(
            "UPDATE cursorDiskKV SET value = ?1 WHERE key = ?2",
            rusqlite::params![updated, message_key],
        )
        .unwrap();
        let wal = wal_sibling_path(&db);
        assert!(fs::metadata(&wal).unwrap().len() > 0);

        let messages = load_messages(&host_source(&db, "s-live-wal")).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "after wal write");
        drop(conn);
    }

    #[test]
    #[serial_test::serial]
    #[cfg(unix)]
    fn opens_wal_database_via_immutable_fallback_only_without_wal_data() {
        use std::os::unix::fs::PermissionsExt;

        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = test_support::write_host_session(
            &storage,
            "s-wal",
            &test_support::simple_meta("s-wal"),
            &[user_text("user", "<user_query>wal</user_query>")],
        );
        {
            let conn = Connection::open(&db).unwrap();
            let _: String = conn
                .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
                .unwrap();
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .unwrap();
        }
        let session_dir = db.parent().unwrap().to_path_buf();
        let _restore = RestorePerms(session_dir.clone());
        fs::set_permissions(&session_dir, fs::Permissions::from_mode(0o555)).unwrap();
        if dir_is_enforced_ro(&session_dir) {
            let source = host_source(&db, "s-wal");
            let messages = load_messages(&source).expect("immutable fallback reads session");
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].content, "wal");
        }
    }

    #[test]
    #[serial_test::serial]
    #[cfg(unix)]
    fn refuses_nonempty_wal_without_shm() {
        use std::os::unix::fs::PermissionsExt;

        let Some((_home, storage)) = host_storage() else {
            return;
        };
        let db = default_session(&storage, "s-live");
        let conn = Connection::open(&db).unwrap();
        let _: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        conn.execute_batch("PRAGMA wal_autocheckpoint=0; PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        conn.execute(
            "UPDATE ItemTable SET value = ?1 WHERE key = ?2",
            rusqlite::params![
                json!({
                    "sessionId": "s-live",
                    "latestRootBlobIdHex": EMPTY_BLOB_SHA256,
                })
                .to_string(),
                MANIFEST_KEY
            ],
        )
        .unwrap();
        let wal = wal_sibling_path(&db);
        assert!(fs::metadata(&wal).unwrap().len() > 0);

        // 复制 db + 非空 -wal（不带 -shm）到只读目录：只读打开失败，且不得用 immutable 忽略 WAL
        let crash = tempdir().unwrap();
        let crash_db = crash.path().join("session.sqlite");
        fs::copy(&db, &crash_db).unwrap();
        fs::copy(&wal, wal_sibling_path(&crash_db)).unwrap();
        let _restore = RestorePerms(crash.path().to_path_buf());
        fs::set_permissions(crash.path(), fs::Permissions::from_mode(0o555)).unwrap();
        drop(conn);
        if dir_is_enforced_ro(crash.path()) {
            assert!(open_host_db(&crash_db).is_err());
        }
    }

    #[cfg(unix)]
    fn dir_is_enforced_ro(dir: &Path) -> bool {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(".perm_probe"))
            .is_err()
    }

    #[cfg(unix)]
    struct RestorePerms(PathBuf);
    #[cfg(unix)]
    impl Drop for RestorePerms {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }
}
