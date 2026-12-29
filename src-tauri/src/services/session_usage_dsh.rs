//! DeepSeek Harness（DSH）会话日志用量导入。
//!
//! DSH 把每个会话写成
//! `$DSH_HOME/sessions/<项目目录>/<会话目录>/session.v4.jsonl.zstd`
//! （关闭压缩时是 `session.v4.jsonl`）。`.zstd` 文件是一串首尾相接、各自独立
//! 可解的 zstd 帧：每追加一个事件批次就追加一帧，所以不能整文件一次解压，
//! 必须逐帧解码，并容忍末尾那一帧只写了一半。
//!
//! 一次模型调用的用量挂在 `assistant/message` 事件上：
//!
//! ```json
//! {"type":"assistant/message","time":1792746645334,"data":{
//!   "turn":1,"step":1,
//!   "message":{"id":"...","source":{"kind":"model","provider":"deepseek-account","model":"deepseek-flash"}},
//!   "usage":{"inputTokens":1895,"outputTokens":561,"cacheReadTokens":8704,"cacheWriteTokens":0,"totalTokens":11160},
//!   "stream":[...]}}
//! ```
//!
//! `inputTokens` 是**不含缓存**的新增输入（DSH 的三种 token 互不重叠，
//! `totalTokens = input + output + cacheRead + cacheWrite`），所以按 fresh-input
//! 语义入库。耗时用 `step/start` 到 `assistant/message` 的时间差估算，首字时间
//! 取 `stream` 里最早的一块时间戳。
//!
//! `/compact` 和自动压缩另发一次模型请求，不产生 `assistant/message`，用量挂在
//! `compaction/summary` 上，口径相同，模型和路由直接写在 `data` 里：
//!
//! ```json
//! {"type":"compaction/summary","time":1792746645334,"data":{
//!   "compactionId":"...","provider":"deepseek-account","model":"deepseek-flash",
//!   "usage":{"inputTokens":1895,"outputTokens":561,"cacheReadTokens":8704},
//!   "summary":[...]}}
//! ```
//!
//! 思考强度不在上面两种事件里，而在 `request/header` 上：它是请求配置的完整快照，
//! 发请求前写入，之后配置不变就不再写。`reasoningEffort` 是最终生效的值（没选时是
//! 模型的默认档），模型不支持调节时没有这个字段：
//!
//! ```json
//! {"type":"request/header","time":1792746632600,"data":{
//!   "header":{"config":{"provider":"deepseek-account","model":"deepseek-flash","reasoningEffort":"high"}},
//!   "reason":"initial"}}
//! ```
//!
//! 数据流：
//! ```text
//! ~/.dsh/sessions/*/*/session.v4.jsonl.zstd → 逐帧解压 → 解析 assistant/message、compaction/summary
//!   → 去重 → 费用计算 → proxy_request_logs 表
//!
//! DSH 也支持把会话持久化到 `sessions/.segments/sessions.sqlite`。SQLite 后端的
//! `session_events` 视图已经展开了分叉会话的祖先事件；读取后重建成同样的事件封套，
//! 复用下面的解析、去重和计价逻辑。codec 254 的冷归档事件会从相邻的
//! `sessions.sqlite.cold/*.jsonl.zst` 校验后恢复。
//! ```

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::{
    session_usage::{
        backfill_reasoning_effort_on_conn, cost_columns, estimated_first_token_ms,
        estimated_latency_ms, metadata_modified_nanos, SessionSyncResult, SyncCursor,
    },
    sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH,
    usage_stats::find_model_pricing,
};
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// 写入 `proxy_request_logs.app_type` 的应用标识。
///
/// DSH 没有路由服务，用量只来自会话日志。Web 和 Desktop 共用 `$DSH_HOME/sessions`，
/// 会话里也没记是哪一端建的，所以两端的用量合并记在 `dsh` 名下。
pub(crate) const DSH_APP_TYPE: &str = "dsh";

/// `session_usage_dedup` / `proxy_request_logs.data_source` 里的来源标识。
const DSH_DATA_SOURCE: &str = "dsh_session";
/// 占位供应商 ID：会话日志不知道用户在 CC Switch 里建过哪张卡，和其余应用一致。
const DSH_PROVIDER_ID: &str = "_dsh_session";
/// `provider_type`：详情面板里标明这条记录来自会话日志导入。
const DSH_PROVIDER_TYPE: &str = "dsh_session";
/// DeepSeek 账号（OAuth 登录）路由的请求单独记一个占位供应商，用量面板能分开看
/// 登录账号和 API Key 供应商各用了多少。Web 和 Desktop 共用同一份登录。
const DSH_ACCOUNT_PROVIDER_ID: &str = crate::proxy::usage::peak_pricing::DSH_ACCOUNT_PROVIDER_ID;
const DSH_ACCOUNT_PROVIDER_TYPE: &str = "dsh_account_session";
/// DSH 账号路由在会话日志 `source.provider` 里的名字（`@deepseek-ai/dsh-llm-deepseek-account`）。
const DSH_ACCOUNT_ROUTE: &str = "deepseek-account";

/// zstd 帧魔数（little-endian 字节序）。
const ZSTD_MAGIC: u32 = 0xFD2F_B528;

/// 一张从会话日志里解析出来、还没入库的请求。
struct PendingRequest {
    request_id: String,
    model: String,
    usage: TokenUsage,
    created_at_ms: i64,
    latency_ms: i64,
    first_token_ms: Option<i64>,
    session_id: String,
    /// 走的是 DeepSeek 账号（OAuth）路由
    via_account: bool,
    reasoning_effort: Option<String>,
}

/// 解析到某个字节位置时的上下文，和游标一起存进 `session_log_sync.parser_state`。
#[derive(Default)]
struct LogContext {
    /// (turn, step) → step/start 时间，用来估算本次请求的耗时与首字。
    step_starts: HashMap<(u64, u64), i64>,
    /// 最近一条 `request/header` 的思考强度，之后的请求都用它。
    reasoning_effort: Option<String>,
}

impl LogContext {
    fn decode(state: &str) -> Result<Self, AppError> {
        let (step_starts, reasoning_effort): (Vec<_>, _) =
            serde_json::from_str(state).map_err(|error| {
                AppError::Config(format!("Invalid DSH session parser state: {error}"))
            })?;
        Ok(Self {
            step_starts: step_starts.into_iter().collect(),
            reasoning_effort,
        })
    }

    fn encode(self) -> Result<String, AppError> {
        let step_starts = self.step_starts.into_iter().collect::<Vec<_>>();
        serde_json::to_string(&(step_starts, self.reasoning_effort))
            .map_err(|error| AppError::Config(error.to_string()))
    }
}

/// 扫描并导入 DSH 会话用量（后台定时任务与手动同步共用）。
pub(crate) fn sync_dsh_usage(
    db: &Database,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    sync_dsh_usage_from_with_cursors(db, &dsh_sessions_root(), cursors)
}

/// DSH 的会话根目录：`$DSH_HOME/sessions`，未设置环境变量时用 `~/.dsh/sessions`。
///
/// 与 DSH 自身、会话浏览器（`dsh_config::data_dir`）同一套规则，用户把 home
/// 指到别处时统计跟着走。
pub(crate) fn dsh_sessions_root() -> PathBuf {
    crate::dsh_config::data_dir().join("sessions")
}

/// [`sync_dsh_usage`] 的可注入根目录版本，测试用临时目录。
#[cfg(test)]
pub(crate) fn sync_dsh_usage_from(
    db: &Database,
    root: &Path,
) -> Result<SessionSyncResult, AppError> {
    sync_dsh_usage_from_with_cursors(
        db,
        root,
        &crate::services::session_usage::load_sync_cursors(db)?,
    )
}

fn sync_dsh_usage_from_with_cursors(
    db: &Database,
    root: &Path,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    // SQLite 持久化和 JSONL 可以同时存在。先读 SQLite，再扫描保留下来的 JSONL；
    // 长期去重账本会把 SQLite 导入和旧 JSONL 前缀合并成同一批请求。
    result.merge(sync_dsh_sqlite_usage(db, root, cursors)?);
    // 目录层级：sessions/<项目>/<会话>/session.v4.jsonl(.zstd)
    let Ok(projects) = fs::read_dir(root) else {
        return Ok(result);
    };
    for project in projects.flatten() {
        let Ok(sessions) = fs::read_dir(project.path()) else {
            continue;
        };
        for session in sessions.flatten() {
            let session_dir = session.path();
            if !session_dir.is_dir() {
                continue;
            }
            // 会话目录名就是编码后的 session id（`session-<uuid>`），先写到
            // 目录名上，读文件时不用等表头也是稳定的。
            let session_id = session.file_name().to_string_lossy().into_owned();
            let Ok(entries) = fs::read_dir(&session_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !is_session_log(&path) {
                    continue;
                }
                let key = format!("dsh:{}", path.to_string_lossy());
                match sync_file(db, &path, &session_id, &key, cursors) {
                    Ok(part) => result.merge(part),
                    Err(error) => result
                        .errors
                        .push(format!("DeepSeek Harness 会话 {}: {error}", path.display())),
                }
            }
        }
    }
    Ok(result)
}

/// 只认 DSH 的会话日志文件：`session.<版本>.jsonl` 或 `session.<版本>.jsonl.zstd`。
fn is_session_log(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    name.starts_with("session.") && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zstd"))
}

const DSH_SQLITE_APPLICATION_ID: i64 = 0x4453_5043;
const DSH_SQLITE_COLD_CODEC: i64 = 254;
const DSH_SQLITE_MAX_COLD_ARCHIVE_BYTES: i64 = 257 * 1024 * 1024;
const DSH_SQLITE_MAX_COLD_ARCHIVE_TEXT_BYTES: usize = 256 * 1024 * 1024;

/// 从 DSH 的 SQLite 会话库导入用量。
///
/// DSH 的 SQLite provider 把新会话写到 `.segments/sessions.sqlite`，不再为每个
/// 会话写一个可供 CC Switch 扫描的 JSONL 文件。每个 Session 使用自己的逻辑事件游标，
/// 因此增量同步不会反复扫描整个数据库，也能沿用 JSONL 路径的 reasoning context。
fn sync_dsh_sqlite_usage(
    db: &Database,
    root: &Path,
    cursors: &HashMap<String, SyncCursor>,
) -> Result<SessionSyncResult, AppError> {
    let path = root.join(".segments").join("sessions.sqlite");
    if !path.is_file() {
        return Ok(SessionSyncResult::default());
    }

    let metadata = fs::metadata(&path).map_err(|error| AppError::io(&path, error))?;
    let modified = metadata_modified_nanos(&metadata);
    let cold_root = path.with_file_name("sessions.sqlite.cold");
    let conn =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| {
                AppError::Message(format!(
                    "打开 DSH SQLite 会话库失败（{}）: {error}",
                    path.display()
                ))
            })?;
    validate_dsh_sqlite_schema(&conn, &path)?;

    let sessions = {
        let mut stmt = conn
            .prepare("SELECT session_id, event_count FROM session_summary ORDER BY session_id")
            .map_err(|error| {
                AppError::Database(format!("读取 DSH SQLite 会话列表失败: {error}"))
            })?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|error| {
                AppError::Database(format!("读取 DSH SQLite 会话列表失败: {error}"))
            })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| AppError::Database(format!("读取 DSH SQLite 会话列表失败: {error}")))?
    };

    let mut result = SessionSyncResult {
        files_scanned: 1,
        ..Default::default()
    };
    for (session_id, event_count) in sessions {
        if event_count < 0 {
            result.errors.push(format!(
                "DeepSeek Harness SQLite 会话 {session_id} 的事件数无效: {event_count}"
            ));
            continue;
        }
        let key = dsh_sqlite_cursor_key(&path, &session_id);
        match sync_dsh_sqlite_session(
            db,
            &conn,
            &cold_root,
            modified,
            &session_id,
            event_count,
            &key,
            cursors,
        ) {
            Ok(part) => result.merge(part),
            Err(error) => result.errors.push(format!(
                "DeepSeek Harness SQLite 会话 {session_id} 同步失败: {error}"
            )),
        }
    }
    Ok(result)
}

fn dsh_sqlite_cursor_key(path: &Path, session_id: &str) -> String {
    format!("dsh:sqlite:{}:{session_id}", path.to_string_lossy())
}

fn validate_dsh_sqlite_schema(conn: &rusqlite::Connection, path: &Path) -> Result<(), AppError> {
    let application_id: i64 = conn
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .map_err(|error| {
            AppError::Database(format!("读取 DSH SQLite application_id 失败: {error}"))
        })?;
    if application_id != DSH_SQLITE_APPLICATION_ID {
        return Err(AppError::Message(format!(
            "不是 DeepSeek Harness SQLite 会话库（{} 的 application_id 为 {application_id:#x}）",
            path.display()
        )));
    }
    for view in ["session_summary", "session_events"] {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'view' AND name = ?1)",
                [view],
                |row| row.get(0),
            )
            .map_err(|error| {
                AppError::Database(format!("检查 DSH SQLite {view} 视图失败: {error}"))
            })?;
        if !exists {
            return Err(AppError::Message(format!(
                "DSH SQLite 会话库缺少 {view} 视图，暂不支持该数据库格式"
            )));
        }
    }
    Ok(())
}

fn sync_dsh_sqlite_session(
    db: &Database,
    conn: &rusqlite::Connection,
    cold_root: &Path,
    modified: i64,
    session_id: &str,
    event_count: i64,
    key: &str,
    cursors: &HashMap<String, SyncCursor>,
) -> Result<SessionSyncResult, AppError> {
    let cursor = cursors.get(key);
    let stored_offset = cursor
        .and_then(|cursor| cursor.last_byte_offset.or(Some(cursor.last_line_offset)))
        .filter(|offset| (0..=event_count).contains(offset))
        .unwrap_or(0);
    let effort_synced = cursor.is_some_and(|cursor| cursor.reasoning_effort_synced);
    let replay_prefix = stored_offset > 0 && !effort_synced;
    if stored_offset == event_count
        && !replay_prefix
        && cursor.is_some_and(|c| c.parser_state.is_some())
    {
        return Ok(SessionSyncResult::default());
    }

    let mut context = LogContext::default();
    let mut already_synced = Vec::new();
    if replay_prefix {
        already_synced =
            collect_sqlite_requests(conn, cold_root, session_id, 0, stored_offset, &mut context)?;
    } else if stored_offset > 0 {
        if let Some(state) = cursor.and_then(|cursor| cursor.parser_state.as_deref()) {
            context = LogContext::decode(state)?;
        }
    }
    let pending = if stored_offset < event_count {
        collect_sqlite_requests(
            conn,
            cold_root,
            session_id,
            stored_offset,
            event_count,
            &mut context,
        )?
    } else {
        Vec::new()
    };
    let parser_state = context.encode()?;
    let mut result = persist_requests(
        db,
        key,
        modified,
        event_count,
        event_count,
        &parser_state,
        &already_synced,
        pending,
    )?;
    result.files_scanned = 0;
    Ok(result)
}

fn collect_sqlite_requests(
    conn: &rusqlite::Connection,
    cold_root: &Path,
    session_id: &str,
    start: i64,
    end: i64,
    context: &mut LogContext,
) -> Result<Vec<PendingRequest>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT seq, type, time, codec, data, segment_id
             FROM session_events
             WHERE session_id = ?1 AND seq >= ?2 AND seq < ?3
             ORDER BY seq",
        )
        .map_err(|error| AppError::Database(format!("读取 DSH SQLite 会话事件失败: {error}")))?;
    let mut rows = stmt
        .query(rusqlite::params![session_id, start, end])
        .map_err(|error| AppError::Database(format!("读取 DSH SQLite 会话事件失败: {error}")))?;
    let mut requests = Vec::new();
    let mut cold_archives = HashMap::<i64, HashMap<i64, Value>>::new();
    while let Some(row) = rows
        .next()
        .map_err(|error| AppError::Database(format!("读取 DSH SQLite 会话事件失败: {error}")))?
    {
        let seq: i64 = row.get(0).map_err(|error| {
            AppError::Database(format!("读取 DSH SQLite 事件序号失败: {error}"))
        })?;
        let event_type: String = row.get(1).map_err(|error| {
            AppError::Database(format!("读取 DSH SQLite 事件类型失败: {error}"))
        })?;
        let time: i64 = row.get(2).map_err(|error| {
            AppError::Database(format!("读取 DSH SQLite 事件时间失败: {error}"))
        })?;
        let codec: i64 = row.get(3).map_err(|error| {
            AppError::Database(format!("读取 DSH SQLite 事件编码失败: {error}"))
        })?;
        let segment_id: i64 = row.get(5).map_err(|error| {
            AppError::Database(format!("读取 DSH SQLite 事件分段失败: {error}"))
        })?;
        let event = if codec == DSH_SQLITE_COLD_CODEC {
            if !cold_archives.contains_key(&segment_id) {
                let archive =
                    load_dsh_sqlite_cold_archive(conn, cold_root, segment_id, session_id)?;
                cold_archives.insert(segment_id, archive);
            }
            let event = cold_archives
                .get(&segment_id)
                .and_then(|events| events.get(&seq))
                .cloned()
                .ok_or_else(|| {
                    AppError::Message(format!("DSH SQLite 冷归档缺少会话 {session_id} 事件 {seq}"))
                })?;
            let archived_type = event.get("type").and_then(Value::as_str);
            let archived_time = event.get("time").and_then(Value::as_i64);
            if archived_type != Some(event_type.as_str()) || archived_time != Some(time) {
                return Err(AppError::Message(format!(
                    "DSH SQLite 冷归档中的会话 {session_id} 事件 {seq} 与索引不一致"
                )));
            }
            event
        } else {
            let data = decode_dsh_sqlite_event(
                row.get_ref(4).map_err(|error| {
                    AppError::Database(format!("读取 DSH SQLite 事件数据失败: {error}"))
                })?,
                codec,
                session_id,
                seq,
            )?;
            serde_json::json!({
                "type": event_type,
                "seq": seq,
                "time": time,
                "data": data,
            })
        };
        let bytes = serde_json::to_vec(&event)
            .map_err(|error| AppError::Message(format!("重建 DSH SQLite 事件失败: {error}")))?;
        requests.extend(collect_requests(&bytes, session_id, context));
    }
    Ok(requests)
}

fn load_dsh_sqlite_cold_archive(
    conn: &rusqlite::Connection,
    cold_root: &Path,
    segment_id: i64,
    session_id: &str,
) -> Result<HashMap<i64, Value>, AppError> {
    let (archive, expected_sha256, expected_bytes): (String, String, i64) = conn
        .query_row(
            "SELECT archive, sha256, bytes FROM cold_segments WHERE segment_id = ?1",
            [segment_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|error| {
            AppError::Database(format!(
                "读取 DSH SQLite 会话 {session_id} 的冷归档索引失败: {error}"
            ))
        })?;
    if expected_bytes <= 0 || expected_bytes > DSH_SQLITE_MAX_COLD_ARCHIVE_BYTES {
        return Err(AppError::Message(format!(
            "DSH SQLite 会话 {session_id} 的冷归档大小无效: {expected_bytes}"
        )));
    }
    if archive.is_empty()
        || archive == "."
        || archive == ".."
        || archive.contains('/')
        || archive.contains('\\')
    {
        return Err(AppError::Message(format!(
            "DSH SQLite 会话 {session_id} 的冷归档名称无效"
        )));
    }
    let archive_path = cold_root.join(format!("{archive}.jsonl.zst"));
    let compressed = fs::read(&archive_path).map_err(|error| AppError::io(&archive_path, error))?;
    if compressed.len() as i64 != expected_bytes {
        return Err(AppError::Message(format!(
            "DSH SQLite 会话 {session_id} 的冷归档长度校验失败"
        )));
    }
    let actual_sha256 = format!("{:x}", Sha256::digest(&compressed));
    if !actual_sha256.eq_ignore_ascii_case(&expected_sha256) {
        return Err(AppError::Message(format!(
            "DSH SQLite 会话 {session_id} 的冷归档 SHA-256 校验失败"
        )));
    }
    let text = zstd::stream::decode_all(compressed.as_slice()).map_err(|error| {
        AppError::Message(format!(
            "解压 DSH SQLite 会话 {session_id} 的冷归档失败: {error}"
        ))
    })?;
    if text.len() > DSH_SQLITE_MAX_COLD_ARCHIVE_TEXT_BYTES {
        return Err(AppError::Message(format!(
            "DSH SQLite 会话 {session_id} 的冷归档解压后过大"
        )));
    }
    let mut lines = text.split(|byte| *byte == b'\n');
    let header = lines.next().ok_or_else(|| {
        AppError::Message(format!("DSH SQLite 会话 {session_id} 的冷归档缺少会话头"))
    })?;
    if header.is_empty() || serde_json::from_slice::<Value>(header).is_err() {
        return Err(AppError::Message(format!(
            "DSH SQLite 会话 {session_id} 的冷归档会话头无效"
        )));
    }
    let mut events = HashMap::new();
    for line in lines {
        if line.iter().all(|byte| byte.is_ascii_whitespace()) {
            continue;
        }
        let event: Value = serde_json::from_slice(line).map_err(|error| {
            AppError::Message(format!(
                "解析 DSH SQLite 会话 {session_id} 的冷归档事件失败: {error}"
            ))
        })?;
        let seq = event.get("seq").and_then(Value::as_i64).ok_or_else(|| {
            AppError::Message(format!("DSH SQLite 会话 {session_id} 的冷归档事件缺少序号"))
        })?;
        if events.insert(seq, event).is_some() {
            return Err(AppError::Message(format!(
                "DSH SQLite 会话 {session_id} 的冷归档包含重复事件 {seq}"
            )));
        }
    }
    Ok(events)
}

fn decode_dsh_sqlite_event(
    value: rusqlite::types::ValueRef<'_>,
    codec: i64,
    session_id: &str,
    seq: i64,
) -> Result<serde_json::Value, AppError> {
    let bytes = match codec {
        0 => match value {
            rusqlite::types::ValueRef::Text(bytes) | rusqlite::types::ValueRef::Blob(bytes) => {
                bytes.to_vec()
            }
            _ => {
                return Err(AppError::Message(format!(
                    "DSH SQLite 会话 {session_id} 事件 {seq} 的 JSON 数据类型无效"
                )))
            }
        },
        1 => match value {
            rusqlite::types::ValueRef::Blob(bytes) => {
                zstd::stream::decode_all(bytes).map_err(|error| {
                    AppError::Message(format!(
                        "解压 DSH SQLite 会话 {session_id} 事件 {seq} 失败: {error}"
                    ))
                })?
            }
            _ => {
                return Err(AppError::Message(format!(
                    "DSH SQLite 会话 {session_id} 事件 {seq} 的 Zstandard 数据类型无效"
                )))
            }
        },
        other => {
            return Err(AppError::Message(format!(
            "DSH SQLite 会话 {session_id} 事件 {seq} 使用不支持的 codec {other}，请先恢复会话归档"
        )))
        }
    };
    serde_json::from_slice(&bytes).map_err(|error| {
        AppError::Message(format!(
            "解析 DSH SQLite 会话 {session_id} 事件 {seq} 失败: {error}"
        ))
    })
}

/// 一次同步从会话日志里读到的增量。
struct SessionChunk {
    /// 只含完整帧（`.zstd`）或完整行（纯 JSONL）的 JSONL 文本。
    text: Vec<u8>,
    /// 每个完整帧/行在 `text` 里的结束位置，以及它在文件里的绝对结束位置。
    boundaries: Vec<(usize, i64)>,
    /// 续读起点是否落在合法边界上；不是说明文件被重写过，需要从头重扫。
    boundary_ok: bool,
}

fn sync_file(
    db: &Database,
    path: &Path,
    session_id: &str,
    key: &str,
    cursors: &HashMap<String, SyncCursor>,
) -> Result<SessionSyncResult, AppError> {
    let metadata = fs::metadata(path).map_err(|error| AppError::io(path, error))?;
    let modified = metadata_modified_nanos(&metadata);
    let size = metadata.len() as i64;
    let cursor = cursors.get(key);
    let effort_synced = cursor.is_some_and(|cursor| cursor.reasoning_effort_synced);
    // 上次已经处理到文件末尾、文件也没变：直接跳过。
    if cursor.is_some_and(|cursor| {
        effort_synced
            && cursor.last_modified == modified
            && cursor.last_byte_offset == Some(size)
            && cursor.parser_state.is_some()
    }) {
        return Ok(SessionSyncResult::default());
    }

    // 从上次处理到的字节位置续读。会话日志只会追加，整份重读/重解压是 O(文件长度) 的
    // 无谓开销：一个长会话每次同步都要把所有历史重新解一遍。
    let mut start = cursor
        // Older cursors did not save step timestamps. Replay once to recover the context;
        // the durable request ledger prevents previously imported usage from being counted twice.
        .filter(|cursor| cursor.parser_state.is_some())
        .and_then(|cursor| cursor.last_byte_offset)
        .filter(|offset| (0..=size).contains(offset))
        .unwrap_or(0);
    let mut chunk = read_chunk(path, start, None)?;
    if !chunk.boundary_ok {
        // 续读点不在帧头说明文件被重写过，从头重扫（去重账本保证不会重复入库）。
        start = 0;
        chunk = read_chunk(path, 0, None)?;
    }
    // 记录思考强度之前留下的游标：把已处理过的那一段再读一次，补上强度并恢复上下文。
    // 这一段只更新已有明细、绝不插入，否则旧版没导入的压缩请求会被补计进历史用量。
    let replay_prefix = start > 0 && !effort_synced;
    // 还没有完整帧（刚创建、正在写第一帧）或没有新内容：这一轮先不动游标，下一轮再看，
    // 别把它当成同步错误。
    if chunk.text.is_empty() && !replay_prefix {
        return Ok(SessionSyncResult {
            files_scanned: 1,
            ..Default::default()
        });
    }
    let mut context = LogContext::default();
    let mut already_synced = Vec::new();
    if replay_prefix {
        let prefix = read_chunk(path, 0, Some(start))?;
        already_synced = collect_requests(&prefix.text, session_id, &mut context);
    } else if start > 0 {
        if let Some(state) = cursor.and_then(|cursor| cursor.parser_state.as_deref()) {
            context = LogContext::decode(state)?;
        }
    }
    let pending = collect_requests(&chunk.text, session_id, &mut context);
    let parser_state = context.encode()?;
    // 游标推进到这批增量最后一个完整帧的末尾：下一轮只读新追加的部分。测试与真实日志里
    // 一次 append 就是一帧，所以窗口边界永远落在帧边界上。
    let next_offset = chunk
        .boundaries
        .last()
        .map(|(_, file_end)| *file_end)
        .unwrap_or(start);

    let mut result = persist_requests(
        db,
        key,
        modified,
        size,
        next_offset,
        &parser_state,
        &already_synced,
        pending,
    )?;
    result.files_scanned = 1;
    Ok(result)
}

/// 将解析出的请求写入用量表，并和对应的同步游标一起提交。
///
/// JSONL 和 SQLite 两种存储后端都走这里，确保去重、补录思考强度和计价口径一致。
fn persist_requests(
    db: &Database,
    key: &str,
    modified: i64,
    file_size: i64,
    next_offset: i64,
    parser_state: &str,
    already_synced: &[PendingRequest],
    pending: Vec<PendingRequest>,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    let mut effort_updated = 0;
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    for request in already_synced {
        effort_updated += fill_reasoning_effort(&tx, request)?;
    }
    for request in pending {
        if tx.execute(
            "INSERT OR IGNORE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, ?2, 1)",
            rusqlite::params![DSH_DATA_SOURCE, request.request_id],
        )? == 0
        {
            effort_updated += fill_reasoning_effort(&tx, &request)?;
            result.skipped += 1;
            continue;
        }
        let pricing_model = resolve_pricing_model(&tx, &request.model);
        let priced_as = pricing_model.as_deref().unwrap_or(&request.model);
        let amounts = cost_columns(
            DSH_APP_TYPE,
            &request.usage,
            find_model_pricing(&tx, priced_as).as_ref(),
            Decimal::ONE,
        );
        tx.execute(
            "INSERT OR IGNORE INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model, pricing_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, first_token_ms, status_code, session_id, provider_type, is_streaming,
                cost_multiplier, created_at, data_source, input_token_semantics, reasoning_effort
            ) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 200, ?17, ?18, 1, '1', ?19, ?20, ?21, ?22)",
            rusqlite::params![
                request.request_id,
                if request.via_account {
                    DSH_ACCOUNT_PROVIDER_ID
                } else {
                    DSH_PROVIDER_ID
                },
                DSH_APP_TYPE,
                request.model,
                pricing_model,
                request.usage.input_tokens,
                request.usage.output_tokens,
                request.usage.cache_read_tokens,
                request.usage.cache_creation_tokens,
                amounts[0],
                amounts[1],
                amounts[2],
                amounts[3],
                amounts[4],
                request.latency_ms,
                request.first_token_ms,
                request.session_id,
                if request.via_account {
                    DSH_ACCOUNT_PROVIDER_TYPE
                } else {
                    DSH_PROVIDER_TYPE
                },
                request.created_at_ms / 1000,
                DSH_DATA_SOURCE,
                INPUT_TOKEN_SEMANTICS_FRESH,
                request.reasoning_effort,
            ],
        )?;
        Database::apply_session_peak_pricing(&tx, &request.request_id, priced_as, None, None)?;
        result.imported += 1;
    }
    update_dsh_sync_state(&tx, key, modified, file_size, next_offset, parser_state)?;
    tx.commit()?;
    if effort_updated > 0 {
        crate::usage_events::notify_log_recorded();
    }
    Ok(result)
}

fn fill_reasoning_effort(
    conn: &rusqlite::Connection,
    request: &PendingRequest,
) -> Result<usize, AppError> {
    backfill_reasoning_effort_on_conn(
        conn,
        &request.request_id,
        DSH_DATA_SOURCE,
        request.reasoning_effort.as_deref(),
    )
}

/// 游标同时记下文件大小（判断“这一轮没新内容”）和已处理到的字节位置（下一轮从这里续读）。
fn update_dsh_sync_state(
    conn: &rusqlite::Connection,
    file_path: &str,
    last_modified: i64,
    file_size: i64,
    byte_offset: i64,
    parser_state: &str,
) -> Result<(), AppError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_log_sync
             (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, parser_state,
              reasoning_effort_synced)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            file_path,
            last_modified,
            file_size,
            now,
            byte_offset,
            parser_state
        ])
    })
    .map_err(|error| AppError::Database(format!("更新同步状态失败: {error}")))?;
    Ok(())
}

/// 从 `start` 读到 `end`（`None` 是文件末尾），只留下完整的帧或完整的行。
fn read_chunk(path: &Path, start: i64, end: Option<i64>) -> Result<SessionChunk, AppError> {
    let mut file = fs::File::open(path).map_err(|error| AppError::io(path, error))?;
    if start > 0 {
        file.seek(SeekFrom::Start(start as u64))
            .map_err(|error| AppError::io(path, error))?;
    }
    let mut tail = Vec::new();
    file.take(end.map_or(u64::MAX, |end| (end - start) as u64))
        .read_to_end(&mut tail)
        .map_err(|error| AppError::io(path, error))?;
    if path.extension().and_then(OsStr::to_str) == Some("zstd") {
        decode_zstd_frames(&tail, start, path)
    } else {
        Ok(complete_lines(&tail, start))
    }
}

/// 逐帧解压拼接的 zstd 流：只在解出完整帧时前移，末尾写了一半的帧留给下一轮。
fn decode_zstd_frames(tail: &[u8], start: i64, path: &Path) -> Result<SessionChunk, AppError> {
    let boundary_ok =
        tail.len() < 4 || u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]) == ZSTD_MAGIC;
    let (frames, _torn) = scan_zstd_frames(tail);
    let mut text = Vec::new();
    let mut boundaries = Vec::with_capacity(frames.len());
    for (frame_start, frame_end) in frames {
        let decoded = zstd::stream::decode_all(&tail[frame_start..frame_end]).map_err(|error| {
            AppError::Message(format!(
                "解压 DSH 会话日志帧失败（{} 第 {} 字节处）: {error}",
                path.display(),
                start + frame_start as i64
            ))
        })?;
        text.extend_from_slice(&decoded);
        boundaries.push((text.len(), start + frame_end as i64));
    }
    Ok(SessionChunk {
        text,
        boundaries,
        boundary_ok,
    })
}

/// 纯 JSONL：只取到最后一个换行符，没写完的那一行留给下一轮。
fn complete_lines(tail: &[u8], start: i64) -> SessionChunk {
    let end = tail
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let text = tail[..end].to_vec();
    SessionChunk {
        text,
        boundaries: vec![(end, start + end as i64)],
        boundary_ok: true,
    }
}

/// 按 zstd 帧结构扫描拼接流，返回完整帧的字节区间和可能存在的残缺尾帧起点。
///
/// 只做结构扫描、不解压：这样才能在不解码的情况下判断“最后一帧是否写完整”。
fn scan_zstd_frames(buffer: &[u8]) -> (Vec<(usize, usize)>, Option<usize>) {
    let mut frames = Vec::new();
    let mut offset = 0usize;
    while offset < buffer.len() {
        let start = offset;
        if buffer.len() - offset < 4 {
            return (frames, Some(start));
        }
        let magic = u32::from_le_bytes([
            buffer[offset],
            buffer[offset + 1],
            buffer[offset + 2],
            buffer[offset + 3],
        ]);
        if magic != ZSTD_MAGIC {
            return (frames, Some(start));
        }
        offset += 4;
        if offset == buffer.len() {
            return (frames, Some(start));
        }
        let descriptor = buffer[offset];
        offset += 1;
        if descriptor & 0x18 != 0 {
            // 保留位非零：不是合法的帧头，当作残缺尾帧停下。
            return (frames, Some(start));
        }
        let content_size_flag = descriptor >> 6;
        let single_segment = descriptor & 0x20 != 0;
        let checksum = descriptor & 0x04 != 0;
        let dictionary_flag = descriptor & 0x03;
        let dictionary_bytes = if dictionary_flag == 3 {
            4
        } else {
            usize::from(dictionary_flag)
        };
        let content_size_bytes = if content_size_flag == 0 {
            if single_segment {
                1
            } else {
                0
            }
        } else {
            1usize << content_size_flag
        };
        let window_descriptor_bytes = if single_segment { 0 } else { 1 };
        let remaining = window_descriptor_bytes + dictionary_bytes + content_size_bytes;
        if buffer.len() - offset < remaining {
            return (frames, Some(start));
        }
        offset += remaining;

        loop {
            if buffer.len() - offset < 3 {
                return (frames, Some(start));
            }
            let header = u32::from(buffer[offset])
                | (u32::from(buffer[offset + 1]) << 8)
                | (u32::from(buffer[offset + 2]) << 16);
            offset += 3;
            let last_block = header & 1 != 0;
            let block_type = (header >> 1) & 0x03;
            let block_size = (header >> 3) as usize;
            if block_type == 0x03 {
                // 保留块类型：结构损坏，不再往后扫。
                return (frames, Some(start));
            }
            let payload_bytes = if block_type == 0x01 { 1 } else { block_size };
            if buffer.len() - offset < payload_bytes {
                return (frames, Some(start));
            }
            offset += payload_bytes;
            if last_block {
                break;
            }
        }
        if checksum {
            if buffer.len() - offset < 4 {
                return (frames, Some(start));
            }
            offset += 4;
        }
        frames.push((start, offset));
    }
    (frames, None)
}

/// 逐行解析会话日志，收集所有带用量的 `assistant/message` 和 `compaction/summary`。
fn collect_requests(
    text: &[u8],
    session_id: &str,
    context: &mut LogContext,
) -> Vec<PendingRequest> {
    let mut requests = Vec::new();
    for line in text.split(|byte| *byte == b'\n') {
        if line.iter().all(|byte| byte.is_ascii_whitespace()) {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str) {
            Some("step/start") => {
                let data = &value["data"];
                let key = (
                    data.get("turn").and_then(Value::as_u64).unwrap_or(u64::MAX),
                    data.get("step").and_then(Value::as_u64).unwrap_or(u64::MAX),
                );
                if let Some(time) = value.get("time").and_then(Value::as_i64) {
                    context.step_starts.insert(key, time);
                }
            }
            // 每条都是完整快照：没有这个字段就清空，不沿用上一条的强度。
            Some("request/header") => {
                context.reasoning_effort = value
                    .pointer("/data/header/config/reasoningEffort")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|effort| !effort.is_empty())
                    .map(str::to_owned);
            }
            Some("assistant/message") => {
                if let Some(request) = parse_assistant_message(&value, session_id, context) {
                    requests.push(request);
                    context.step_starts.remove(&(
                        value["data"]["turn"].as_u64().unwrap_or(u64::MAX),
                        value["data"]["step"].as_u64().unwrap_or(u64::MAX),
                    ));
                }
            }
            Some("compaction/summary") => {
                requests.extend(parse_compaction_summary(&value, session_id));
            }
            _ => {}
        }
    }
    requests
}

fn parse_assistant_message(
    value: &Value,
    session_id: &str,
    context: &LogContext,
) -> Option<PendingRequest> {
    let data = value.get("data")?;
    let usage = parse_usage(data)?;
    let created_at_ms = value.get("time").and_then(Value::as_i64)?;
    let message = data.get("message");
    let message_id = message
        .and_then(|message| message.get("id"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        // 没有 message id 时退化为整行内容的指纹，同样能保证不重复入库。
        .unwrap_or_else(|| format!("{:x}", Sha256::digest(value.to_string().as_bytes())));
    let model = message
        .and_then(|message| message.pointer("/source/model"))
        .and_then(Value::as_str)
        .filter(|model| !model.is_empty())
        .unwrap_or("unknown");
    let via_account = message
        .and_then(|message| message.pointer("/source/provider"))
        .and_then(Value::as_str)
        == Some(DSH_ACCOUNT_ROUTE);

    let step_start = context.step_starts.get(&(
        data.get("turn").and_then(Value::as_u64).unwrap_or(u64::MAX),
        data.get("step").and_then(Value::as_u64).unwrap_or(u64::MAX),
    ));
    let latency_ms = step_start
        .and_then(|start| estimated_latency_ms(*start, created_at_ms))
        .unwrap_or(0);
    let first_token_ms = match (step_start, first_output_time(data.get("stream"))) {
        (Some(start), Some(first_output)) if latency_ms > 0 => {
            estimated_first_token_ms(*start, first_output, latency_ms)
        }
        _ => None,
    };

    Some(PendingRequest {
        // 按 message id 去重，不按会话：分叉出来的会话会把父会话的前缀原样抄进新日志
        // （header.seedLength），同一次模型调用会在两个文件里各出现一次，只应记一次。
        request_id: format!("dsh:{message_id}"),
        model: model.to_owned(),
        usage: TokenUsage {
            model: Some(model.to_owned()),
            message_id: Some(message_id),
            ..usage
        },
        created_at_ms,
        latency_ms,
        first_token_ms,
        session_id: session_id.to_owned(),
        via_account,
        reasoning_effort: context.reasoning_effort.clone(),
    })
}

/// 一次压缩（`/compact` 或自动压缩）的摘要请求。
///
/// `compactionId` 是 DSH 给每次压缩生成的 UUID，分叉会话会原样抄过去，所以和
/// message id 一样跨文件去重。没有它的只有最早的 v0 日志，DSH 迁移时会补一个新 id，
/// 按内容指纹去重会把迁移前后的两份各记一次，直接跳过。
fn parse_compaction_summary(value: &Value, session_id: &str) -> Option<PendingRequest> {
    let data = value.get("data")?;
    let usage = parse_usage(data)?;
    let text = |key: &str| {
        data.get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    let compaction_id = text("compactionId")?;
    let model = text("model").unwrap_or("unknown");
    Some(PendingRequest {
        request_id: format!("dsh:compaction:{compaction_id}"),
        model: model.to_owned(),
        usage: TokenUsage {
            model: Some(model.to_owned()),
            ..usage
        },
        created_at_ms: value.get("time").and_then(Value::as_i64)?,
        latency_ms: 0,
        first_token_ms: None,
        session_id: session_id.to_owned(),
        via_account: text("provider") == Some(DSH_ACCOUNT_ROUTE),
        // 摘要请求走自己的配置，DSH 没有记它的思考强度，不能拿对话的强度来填。
        reasoning_effort: None,
    })
}

/// 读事件 `data.usage` 里的四项 token；没有用量或全为 0 时返回 `None`。
fn parse_usage(data: &Value) -> Option<TokenUsage> {
    let usage = data.get("usage")?;
    let usage = TokenUsage {
        input_tokens: token_count(usage.get("inputTokens")),
        output_tokens: token_count(usage.get("outputTokens")),
        cache_read_tokens: token_count(usage.get("cacheReadTokens")),
        cache_creation_tokens: token_count(usage.get("cacheWriteTokens")),
        ..Default::default()
    };
    (usage.input_tokens != 0
        || usage.output_tokens != 0
        || usage.cache_read_tokens != 0
        || usage.cache_creation_tokens != 0)
        .then_some(usage)
}

/// `stream` 里最早一块的时间戳：`time` 是整块的发送时间，`time0` 是打包块的起始时间。
fn first_output_time(stream: Option<&Value>) -> Option<i64> {
    stream?
        .as_array()?
        .iter()
        .flat_map(|entry| [entry.get("time"), entry.get("time0")])
        .flatten()
        .filter_map(Value::as_i64)
        .min()
}

fn token_count(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32
}

/// DSH 的模型 id 可能带 `<路由>:<模型>` 前缀（例如网关写入的
/// `global:deepseek-v4.1-flash`）。原样查得到定价时不动；查不到就把去掉前缀的
/// 裸模型名交给 `pricing_model` 列。
///
/// 关键在于**当时有没有价都要记下裸名**：`pricing_model` 为空时，
/// `backfill_missing_usage_costs` 会回落到 `model` 列，而
/// `clean_model_id_for_pricing` 取的是 `:` **前**的部分，`global:<新模型>` 会被
/// 当成 `global` 去查，之后定价表补上 `<新模型>` 也永远补不回费用；记下裸名后，
/// 补价时按 `pricing_model` 就能命中。
///
/// 不直接改写 `model` 列：请求日志仍显示 DSH 真实写入的 id，和其余会话导入器
/// 一致；只有计价与模型分组收敛到干净的名字。
fn resolve_pricing_model(conn: &rusqlite::Connection, model: &str) -> Option<String> {
    if find_model_pricing(conn, model).is_some() {
        return None;
    }
    let (_, stripped) = model.split_once(':')?;
    (!stripped.is_empty()).then(|| stripped.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use serial_test::serial;

    /// 一帧 = 一个事件批次。真实写入器每批追加一帧，测试里也用同样形状。
    fn frame(events: &[Value]) -> Vec<u8> {
        let text = events
            .iter()
            .map(|event| format!("{event}\n"))
            .collect::<String>();
        zstd::stream::encode_all(text.as_bytes(), 3).unwrap()
    }

    fn header() -> Value {
        json!({"type":"session","version":4,"id":"session-test","createdAt":1_792_746_632_526i64,
               "cwd":"D:\\proj","isSeeded":false,"delegationDepth":0,"agentPreset":"standard"})
    }

    fn step_start(turn: u64, step: u64, time: i64) -> Value {
        json!({"type":"step/start","seq":1,"time":time,"data":{"turn":turn,"step":step}})
    }

    #[allow(clippy::too_many_arguments)]
    fn assistant_message(
        turn: u64,
        step: u64,
        id: &str,
        time: i64,
        model: &str,
        input: u64,
        output: u64,
        cache_read: u64,
        first_output: i64,
    ) -> Value {
        json!({
            "type":"assistant/message","seq":2,"time":time,
            "data":{
                "turn":turn,"step":step,
                "message":{"role":"assistant","id":id,
                    "source":{"kind":"model","provider":"deepseek-account","model":model},
                    "content":[{"type":"text","text":"ok"}]},
                "usage":{"inputTokens":input,"outputTokens":output,
                         "cacheReadTokens":cache_read,"cacheWriteTokens":0},
                "stream":[{"type":"chunk","time":first_output,"chunk":{"type":"block-start","index":0}}]
            }
        })
    }

    fn compaction_summary(id: &str, time: i64, provider: &str, usage: Option<Value>) -> Value {
        let mut event = json!({
            "type":"compaction/summary","seq":5,"time":time,
            "data":{
                "compactionId":id,
                "summary":[{"type":"text","text":"summary"}],
                "rawOutput":[{"type":"text","text":"summary"}],
                "llmStreamCall":true,
                "shadowedRange":{"start":1,"end":4},"shadowedSeqs":[1,2,3,4],
                "shadowedTokenCount":5_000,
                "provider":provider,"model":"deepseek-flash","maxTokens":8_192
            }
        });
        if let Some(usage) = usage {
            event["data"]["usage"] = usage;
        }
        event
    }

    fn write_lines(path: &Path, events: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            events
                .iter()
                .map(|event| format!("{event}\n"))
                .collect::<String>(),
        )
        .unwrap();
    }

    fn row_count(db: &Database) -> i64 {
        db.conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    #[test]
    fn dsh_usage_imports_sqlite_sessions_and_resumes_incrementally() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sqlite_path = dir.path().join(".segments").join("sessions.sqlite");
        fs::create_dir_all(sqlite_path.parent().unwrap()).unwrap();
        let conn = rusqlite::Connection::open(&sqlite_path).unwrap();
        conn.execute_batch(
            "PRAGMA application_id = 0x44535043;
             PRAGMA user_version = 3;
             CREATE TABLE sessions (session_id TEXT PRIMARY KEY, event_count INTEGER NOT NULL);
             CREATE TABLE events (
                 session_id TEXT NOT NULL,
                 seq INTEGER NOT NULL,
                 type TEXT NOT NULL,
                 time INTEGER NOT NULL,
                 codec INTEGER NOT NULL,
                 data BLOB NOT NULL,
                 event_no INTEGER NOT NULL,
                 segment_id INTEGER NOT NULL
             );
             CREATE VIEW session_summary AS
                 SELECT session_id, event_count, 0 AS created_at, 0 AS last_event_time
                 FROM sessions;
             CREATE VIEW session_events AS
                 SELECT session_id, seq, type, time, NULL AS surface_op,
                        NULL AS source_seqs, NULL AS ignorable, codec, data,
                        segment_id, event_no
                 FROM events;",
        )
        .unwrap();

        let session_id = "session-sqlite";
        let start = step_start(1, 1, 1_700_000_000_000);
        let first = assistant_message(
            1,
            1,
            "sqlite-m1",
            1_700_000_003_000,
            "deepseek-flash",
            100,
            50,
            900,
            1_700_000_000_200,
        );
        let second = assistant_message(
            1,
            2,
            "sqlite-m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        );
        let insert = |conn: &rusqlite::Connection, seq: i64, event: &Value, codec: i64| {
            let data = serde_json::to_vec(&event["data"]).unwrap();
            let data = if codec == 1 {
                zstd::stream::encode_all(data.as_slice(), 3).unwrap()
            } else {
                data
            };
            conn.execute(
                "INSERT INTO events (session_id, seq, type, time, codec, data, event_no, segment_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?2, 1)",
                rusqlite::params![
                    session_id,
                    seq,
                    event["type"].as_str().unwrap(),
                    event["time"].as_i64().unwrap(),
                    codec,
                    data,
                ],
            )
            .unwrap();
        };
        insert(&conn, 0, &start, 0);
        insert(&conn, 1, &first, 0);
        insert(&conn, 2, &second, 1);
        conn.execute(
            "INSERT INTO sessions (session_id, event_count) VALUES (?1, ?2)",
            rusqlite::params![session_id, 3i64],
        )
        .unwrap();
        drop(conn);

        let initial = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(initial.imported, 2);
        assert_eq!(row_count(&db), 2);
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 0);

        let conn = rusqlite::Connection::open(&sqlite_path).unwrap();
        let third = assistant_message(
            1,
            3,
            "sqlite-m3",
            1_700_000_022_500,
            "deepseek-flash",
            30,
            15,
            1_100,
            1_700_000_020_300,
        );
        insert(&conn, 3, &third, 0);
        conn.execute(
            "UPDATE sessions SET event_count = 4 WHERE session_id = ?1",
            [session_id],
        )
        .unwrap();
        drop(conn);

        let incremental = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(incremental.imported, 1);
        assert_eq!(row_count(&db), 3);
    }

    #[test]
    fn dsh_usage_imports_sqlite_cold_archives_and_continues_with_hot_events() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sqlite_path = dir.path().join(".segments").join("sessions.sqlite");
        let cold_root = dir.path().join(".segments").join("sessions.sqlite.cold");
        fs::create_dir_all(&cold_root).unwrap();
        let conn = rusqlite::Connection::open(&sqlite_path).unwrap();
        conn.execute_batch(
            "PRAGMA application_id = 0x44535043;
             PRAGMA user_version = 3;
             CREATE TABLE sessions (session_id TEXT PRIMARY KEY, event_count INTEGER NOT NULL);
             CREATE TABLE events (
                 session_id TEXT NOT NULL,
                 seq INTEGER NOT NULL,
                 type TEXT NOT NULL,
                 time INTEGER NOT NULL,
                 codec INTEGER NOT NULL,
                 data BLOB NOT NULL,
                 event_no INTEGER NOT NULL,
                 segment_id INTEGER NOT NULL
             );
             CREATE TABLE cold_segments (
                 segment_id INTEGER PRIMARY KEY,
                 archive TEXT NOT NULL,
                 sha256 TEXT NOT NULL,
                 bytes INTEGER NOT NULL
             );
             CREATE VIEW session_summary AS
                 SELECT session_id, event_count, 0 AS created_at, 0 AS last_event_time
                 FROM sessions;
             CREATE VIEW session_events AS
                 SELECT session_id, seq, type, time, NULL AS surface_op,
                        NULL AS source_seqs, NULL AS ignorable, codec, data,
                        segment_id, event_no
                 FROM events;",
        )
        .unwrap();

        let session_id = "session-cold";
        let start = step_start(1, 1, 1_700_000_000_000);
        let first = assistant_message(
            1,
            1,
            "cold-m1",
            1_700_000_003_000,
            "deepseek-flash",
            100,
            50,
            900,
            1_700_000_000_200,
        );
        let header = json!({"id": session_id, "version": 4});
        let mut archived_start = start.clone();
        archived_start["seq"] = json!(0);
        let mut archived_first = first.clone();
        archived_first["seq"] = json!(1);
        let archive_text = [header, archived_start, archived_first]
            .into_iter()
            .map(|event| format!("{event}\n"))
            .collect::<String>();
        let compressed = zstd::stream::encode_all(archive_text.as_bytes(), 12).unwrap();
        let archive = "cold-session";
        fs::write(cold_root.join(format!("{archive}.jsonl.zst")), &compressed).unwrap();

        let insert = |conn: &rusqlite::Connection, seq: i64, event: &Value, codec: i64| {
            let data = if codec == DSH_SQLITE_COLD_CODEC {
                Vec::new()
            } else {
                serde_json::to_vec(&event["data"]).unwrap()
            };
            conn.execute(
                "INSERT INTO events (session_id, seq, type, time, codec, data, event_no, segment_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?2, 7)",
                rusqlite::params![
                    session_id,
                    seq,
                    event["type"].as_str().unwrap(),
                    event["time"].as_i64().unwrap(),
                    codec,
                    data,
                ],
            )
            .unwrap();
        };
        insert(&conn, 0, &start, DSH_SQLITE_COLD_CODEC);
        insert(&conn, 1, &first, DSH_SQLITE_COLD_CODEC);
        conn.execute(
            "INSERT INTO cold_segments (segment_id, archive, sha256, bytes)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                7i64,
                archive,
                format!("{:x}", Sha256::digest(&compressed)),
                compressed.len() as i64,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (session_id, event_count) VALUES (?1, ?2)",
            rusqlite::params![session_id, 2i64],
        )
        .unwrap();
        drop(conn);

        let initial = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(initial.imported, 1);
        assert_eq!(row_count(&db), 1);
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 0);

        let conn = rusqlite::Connection::open(&sqlite_path).unwrap();
        let second = assistant_message(
            1,
            2,
            "cold-m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        );
        insert(&conn, 2, &second, 0);
        conn.execute(
            "UPDATE sessions SET event_count = 3 WHERE session_id = ?1",
            [session_id],
        )
        .unwrap();
        drop(conn);

        let incremental = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(incremental.imported, 1);
        assert_eq!(row_count(&db), 2);
    }

    #[test]
    fn dsh_usage_counts_each_compaction_request_once() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("--proj--");
        let path = project.join("session-test").join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let time = 1_700_000_003_000;
        let conversation = [
            header(),
            step_start(1, 1, time - 3_000),
            assistant_message(1, 1, "m1", time, "deepseek-flash", 100, 50, 900, time),
        ];
        // 推理 token 已含在输出里，不另外相加。
        let usage = json!({"inputTokens":30,"outputTokens":400,"cacheReadTokens":4_000,
            "cacheWriteTokens":7,"reasoningTokens":120,"totalTokens":4_437});
        let compactions = [
            json!({"type":"compaction/start","seq":4,"time":time + 1_000,
                   "data":{"compactionId":"c1","turn":null}}),
            compaction_summary("c1", time + 9_000, DSH_ACCOUNT_ROUTE, Some(usage.clone())),
            json!({"type":"compaction/end","seq":7,"time":time + 9_000,
                   "data":{"compactionId":"c1","turn":null}}),
            compaction_summary("c2", time + 20_000, "my-relay", Some(usage.clone())),
            // 供应商没报用量、用量全 0、v0 日志没有 compactionId：都不入库。
            compaction_summary("c3", time + 30_000, "my-relay", None),
            compaction_summary(
                "c4",
                time + 40_000,
                "my-relay",
                Some(json!({"inputTokens":0,"outputTokens":0})),
            ),
            compaction_summary("", time + 50_000, "my-relay", Some(usage)),
        ];

        fs::write(&path, frame(&conversation)).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        // 压缩事件在已有游标之后追加，按增量读到。
        let mut bytes = frame(&conversation);
        bytes.extend(frame(&compactions));
        fs::write(&path, &bytes).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 2);

        {
            let conn = db.conn.lock().unwrap();
            let rows = conn
                .prepare(
                    "SELECT request_id, provider_id, model, input_tokens, output_tokens,
                            cache_read_tokens, cache_creation_tokens, created_at, session_id
                     FROM proxy_request_logs WHERE request_id LIKE 'dsh:compaction:%'
                     ORDER BY created_at",
                )
                .unwrap()
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        [row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?],
                        row.get::<_, i64>(7)?,
                        row.get::<_, String>(8)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<(String, String, String, [i64; 4], i64, String)>, _>>()
                .unwrap();
            let expected = |id: &str, provider: &str, at_ms: i64| {
                (
                    format!("dsh:compaction:{id}"),
                    provider.to_string(),
                    "deepseek-flash".to_string(),
                    [30, 400, 4_000, 7],
                    at_ms / 1000,
                    "session-test".to_string(),
                )
            };
            assert_eq!(
                rows,
                vec![
                    expected("c1", DSH_ACCOUNT_PROVIDER_ID, time + 9_000),
                    expected("c2", DSH_PROVIDER_ID, time + 20_000),
                ]
            );
        }

        // 游标丢失后整份重读、分叉会话抄走同一段日志，都不重复计数。
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM session_log_sync", [])
            .unwrap();
        let fork = project.join("session-fork").join("session.v4.jsonl.zstd");
        fs::create_dir_all(fork.parent().unwrap()).unwrap();
        fs::write(&fork, &bytes).unwrap();
        let again = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!((again.imported, again.skipped), (0, 6));
        assert_eq!(row_count(&db), 3);
    }

    fn request_header(effort: Option<&str>) -> Value {
        let mut event = json!({"type":"request/header","seq":3,"time":1_700_000_000_000i64,
            "data":{"header":{"config":{"provider":"my-relay","model":"k3.1-pro","maxTokens":8_192}},
                    "reason":"change"}});
        if let Some(effort) = effort {
            event["data"]["header"]["config"]["reasoningEffort"] = json!(effort);
        }
        event
    }

    fn message(step: u64, id: &str) -> Value {
        let time = 1_700_000_000_000 + step as i64 * 1_000;
        assistant_message(1, step, id, time, "k3.1-pro", 100, 50, 900, time)
    }

    fn efforts(db: &Database) -> Vec<(String, Option<String>)> {
        db.conn
            .lock()
            .unwrap()
            .prepare(
                "SELECT request_id, reasoning_effort FROM proxy_request_logs ORDER BY request_id",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn effort(id: &str, value: Option<&str>) -> (String, Option<String>) {
        (format!("dsh:{id}"), value.map(str::to_owned))
    }

    #[test]
    fn dsh_usage_records_the_effort_of_the_latest_request_header() {
        for name in ["session.v4.jsonl", "session.v4.jsonl.zstd"] {
            let db = Database::memory().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("--proj--").join("session-test").join(name);
            let mut events = vec![header(), message(1, "m1"), request_header(Some("max"))];
            let write = |events: &[Value]| {
                if name.ends_with(".zstd") {
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    let frames = events
                        .iter()
                        .flat_map(|event| frame(std::slice::from_ref(event)));
                    fs::write(&path, frames.collect::<Vec<_>>()).unwrap();
                } else {
                    write_lines(&path, events);
                }
            };
            write(&events);
            assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);

            // 配置没变就不会再写 header，强度要跨同步保留；压缩请求不套用它。
            let usage = json!({"inputTokens":30,"outputTokens":400});
            events.extend([
                message(2, "m2"),
                compaction_summary("c1", 1_700_000_002_500, "my-relay", Some(usage)),
            ]);
            write(&events);
            assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 2);

            events.extend([
                request_header(Some("off")),
                message(3, "m3"),
                request_header(None),
                message(4, "m4"),
            ]);
            write(&events);
            assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 2);
            assert_eq!(
                efforts(&db),
                [
                    effort("compaction:c1", None),
                    effort("m1", None),
                    effort("m2", Some("max")),
                    effort("m3", Some("off")),
                    effort("m4", None),
                ]
            );
        }
    }

    /// 旧版留下的游标：补上强度，但不重算费用、不恢复已清理的明细，也不把旧版没导入的
    /// 压缩请求补计进去。
    #[test]
    fn dsh_usage_backfills_effort_without_importing_the_processed_part_again() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let usage = json!({"inputTokens":30,"outputTokens":400});
        let mut bytes = frame(&[
            header(),
            request_header(Some("max")),
            message(1, "m1"),
            message(2, "pruned"),
            compaction_summary("c1", 1_700_000_002_500, "my-relay", Some(usage)),
        ]);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 3);
        let as_old_version = || {
            db.conn
                .lock()
                .unwrap()
                .execute_batch(
                    "UPDATE proxy_request_logs SET reasoning_effort = NULL, total_cost_usd = '0.42';
                     UPDATE session_log_sync SET reasoning_effort_synced = 0, parser_state = '[]';
                     DELETE FROM proxy_request_logs WHERE request_id != 'dsh:m1';
                     DELETE FROM session_usage_dedup WHERE request_id LIKE 'dsh:compaction:%';",
                )
                .unwrap();
        };

        // 文件没变也补一次，之后不再读。
        as_old_version();
        for _ in 0..2 {
            let result = sync_dsh_usage_from(&db, dir.path()).unwrap();
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert_eq!(result.imported, 0);
            assert_eq!(efforts(&db), [effort("m1", Some("max"))]);
        }
        assert_eq!(cursor_byte_offset(&db, &path), Some(bytes.len() as i64));

        // 升级前后会话又往下写了：旧的部分只补强度，新请求照常导入并沿用同一份 header。
        as_old_version();
        bytes.extend(frame(&[message(3, "m3")]));
        fs::write(&path, &bytes).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        assert_eq!(
            efforts(&db),
            [effort("m1", Some("max")), effort("m3", Some("max"))]
        );
        let cost: String = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT total_cost_usd FROM proxy_request_logs WHERE request_id = 'dsh:m1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cost, "0.42");
    }

    #[test]
    fn dsh_usage_imports_messages_with_tokens_timing_and_dedup() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        let events = vec![
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
            step_start(1, 2, 1_700_000_010_000),
            // 第二次调用走 API Key 供应商（pi-ai 路由），不是 DeepSeek 账号
            {
                let mut message = assistant_message(
                    1,
                    2,
                    "m2",
                    1_700_000_012_500,
                    "deepseek-pro",
                    20,
                    10,
                    1_000,
                    1_700_000_010_300,
                );
                message["data"]["message"]["source"]["provider"] = json!("gateway");
                message
            },
        ];
        write_lines(&path, &events);

        let first = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(first.files_scanned, 1);
        assert_eq!(first.imported, 2);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert_eq!(row_count(&db), 2);

        {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare(
                    "SELECT app_type, provider_id, model, input_tokens, output_tokens,
                            cache_read_tokens, latency_ms, first_token_ms, session_id,
                            input_token_semantics, data_source, created_at
                     FROM proxy_request_logs ORDER BY created_at, first_token_ms",
                )
                .unwrap();
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, i64>(9)?,
                        row.get::<_, String>(10)?,
                        row.get::<_, i64>(11)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(
                rows,
                vec![
                    (
                        "dsh".to_string(),
                        "_dsh_account_session".to_string(),
                        "deepseek-flash".to_string(),
                        100,
                        50,
                        900,
                        3_000,
                        Some(200),
                        Some("session-test".to_string()),
                        INPUT_TOKEN_SEMANTICS_FRESH,
                        "dsh_session".to_string(),
                        1_700_000_003,
                    ),
                    (
                        "dsh".to_string(),
                        "_dsh_session".to_string(),
                        "deepseek-pro".to_string(),
                        20,
                        10,
                        1_000,
                        2_500,
                        Some(300),
                        Some("session-test".to_string()),
                        INPUT_TOKEN_SEMANTICS_FRESH,
                        "dsh_session".to_string(),
                        1_700_000_012,
                    ),
                ]
            );
        }

        // 没变化就不重扫。
        let unchanged = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(unchanged.files_scanned, 0);
        assert_eq!(unchanged.imported, 0);
    }

    #[test]
    fn dsh_usage_skips_already_imported_messages_after_growth() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        let mut events = vec![
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
        ];
        write_lines(&path, &events);
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);

        events.push(assistant_message(
            1,
            2,
            "m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        ));
        write_lines(&path, &events);
        let second = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(second.imported, 1);
        // 续读只读追加的那一段，之前那条根本不会被再读一遍，因此不会算作 skipped
        assert_eq!(second.skipped, 0);
        assert_eq!(row_count(&db), 2);
    }

    #[test]
    fn dsh_usage_decodes_concatenated_frames_and_waits_for_torn_tail() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        let first = frame(&[
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
        ]);
        let second = frame(&[assistant_message(
            1,
            2,
            "m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        )]);
        let third = frame(&[assistant_message(
            1,
            3,
            "m3",
            1_700_000_020_000,
            "deepseek-flash",
            30,
            15,
            1_100,
            1_700_000_019_200,
        )]);

        // 两帧完整 + 第三帧只写了一半：正在运行的会话就是这个状态。
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&first);
        bytes.extend_from_slice(&second);
        bytes.extend_from_slice(&third[..third.len() / 2]);
        fs::write(&path, &bytes).unwrap();

        let partial = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(partial.imported, 2);

        bytes.extend_from_slice(&third[third.len() / 2..]);
        fs::write(&path, &bytes).unwrap();
        let complete = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(complete.imported, 1);
        // 前两帧上一轮已经处理过，这一轮从游标续读，不会再解一遍
        assert_eq!(complete.skipped, 0);
        assert_eq!(row_count(&db), 3);
    }

    #[test]
    fn dsh_usage_prices_known_models_and_keeps_unknown_models_at_zero() {
        let db = Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            // 覆盖内置定价：这条断言要的是「按 pricing 表算」，不是某个版本的种子数据。
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million,
                    output_cost_per_million, cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES ('deepseek-flash', 'DeepSeek V4.1 Flash', '0.3', '1.2', '0.006', '0')",
                [],
            )
            .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        write_lines(
            &path,
            &[
                header(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    1_000_000,
                    1_000_000,
                    1_000_000,
                    1_700_000_000_200,
                ),
                assistant_message(
                    1,
                    2,
                    "m2",
                    1_700_000_012_500,
                    "unpriced-model",
                    1_000_000,
                    1_000_000,
                    0,
                    1_700_000_010_300,
                ),
            ],
        );
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 2);

        let conn = db.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT model, input_cost_usd, output_cost_usd, cache_read_cost_usd, total_cost_usd
                 FROM proxy_request_logs ORDER BY model",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            rows[0],
            (
                "deepseek-flash".to_string(),
                "0.3".to_string(),
                "1.2".to_string(),
                "0.006".to_string(),
                "1.506".to_string(),
            )
        );
        assert_eq!(rows[1].0, "unpriced-model");
        assert_eq!(rows[1].4, "0");
    }

    #[test]
    fn dsh_usage_prices_route_prefixed_models_by_the_bare_model_name() {
        let db = Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million,
                    output_cost_per_million, cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES ('deepseek-v4.1-flash', 'DeepSeek V4.1 Flash', '1', '2', '0.1', '0')",
                [],
            )
            .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        write_lines(
            &path,
            &[
                header(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "global:deepseek-v4.1-flash",
                    1_000_000,
                    1_000_000,
                    0,
                    1_700_000_000_200,
                ),
            ],
        );
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);

        let conn = db.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT model, pricing_model, total_cost_usd FROM proxy_request_logs",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0, "global:deepseek-v4.1-flash");
        assert_eq!(row.1.as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(row.2, "3");
    }

    #[test]
    fn dsh_usage_reprices_prefixed_models_after_pricing_is_added() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        write_lines(
            &path,
            &[
                header(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "global:brand-new-model",
                    1_000_000,
                    500_000,
                    0,
                    1_700_000_000_200,
                ),
            ],
        );
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);

        // 导入时还没有这个模型的定价：成本为 0，但裸模型名必须已经落库，
        // 否则之后补价时回填会回落到 `model` 列、把 `global` 当成模型名去查。
        {
            let conn = db.conn.lock().unwrap();
            let (pricing_model, total): (Option<String>, String) = conn
                .query_row(
                    "SELECT pricing_model, total_cost_usd FROM proxy_request_logs",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(pricing_model.as_deref(), Some("brand-new-model"));
            assert_eq!(total, "0");
        }

        // 之后补上定价：回填按 pricing_model 命中，把这条历史行重算。
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million,
                    output_cost_per_million, cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES ('brand-new-model', 'Brand New Model', '1', '2', '0', '0')",
                [],
            )
            .unwrap();
        }
        assert_eq!(db.backfill_missing_usage_costs().unwrap(), 1);

        let conn = db.conn.lock().unwrap();
        let (pricing_model, total): (Option<String>, String) = conn
            .query_row(
                "SELECT pricing_model, total_cost_usd FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(pricing_model.as_deref(), Some("brand-new-model"));
        assert_eq!(total, "2.000000");
    }

    /// 同步游标记下的字节位置，用来断言“这一轮到底从哪里续读”。
    fn cursor_byte_offset(db: &Database, path: &Path) -> Option<i64> {
        db.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT last_byte_offset FROM session_log_sync WHERE file_path = ?1",
                rusqlite::params![format!("dsh:{}", path.to_string_lossy())],
                |row| row.get::<_, Option<i64>>(0),
            )
            .unwrap()
    }

    #[test]
    fn dsh_usage_preserves_timing_across_syncs_and_database_reopen() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        use std::io::Write;
        let open_db = |path: &Path| {
            let db = Database {
                conn: std::sync::Arc::new(std::sync::Mutex::new(
                    rusqlite::Connection::open(path).unwrap(),
                )),
                read_cache: Default::default(),
                log_count_cache: std::sync::Arc::new(std::sync::Mutex::new(None)),
                route_revisions: Default::default(),
            };
            db.create_tables().unwrap();
            db
        };
        for compressed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db_path = dir.path().join("usage.db");
            let db = open_db(&db_path);
            let root = dir.path().join("sessions");
            // Match the separators produced by read_dir, including in Windows cursor keys.
            let path = root
                .join("project")
                .join("session-test")
                .join(if compressed {
                    "session.v4.jsonl.zstd"
                } else {
                    "session.v4.jsonl"
                });
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let encode = |events: &[Value]| {
                if compressed {
                    frame(events)
                } else {
                    events
                        .iter()
                        .map(|event| format!("{event}\n"))
                        .collect::<String>()
                        .into_bytes()
                }
            };
            let start = 1_700_000_000_000;
            fs::write(&path, encode(&[header(), step_start(1, 1, start)])).unwrap();
            let initial = sync_dsh_usage_from(&db, &root).unwrap();
            assert!(initial.errors.is_empty(), "{:?}", initial.errors);
            assert_eq!(initial.files_scanned, 1);
            assert_eq!(initial.imported, 0);
            assert_eq!(
                cursor_byte_offset(&db, &path),
                Some(fs::metadata(&path).unwrap().len() as i64)
            );
            drop(db);
            let db = open_db(&db_path);
            let message = assistant_message(
                1,
                1,
                "split",
                start + 3000,
                "test-model",
                10,
                5,
                0,
                start + 200,
            );
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(&encode(&[message]))
                .unwrap();
            let result = sync_dsh_usage_from(&db, &root).unwrap();
            assert_eq!(result.imported, 1);
            assert_eq!(result.skipped, 0);
            let conn = db.conn.lock().unwrap();
            let timings: (i64, Option<i64>) = conn
                .query_row(
                    "SELECT latency_ms, first_token_ms FROM proxy_request_logs",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(timings, (3000, Some(200)));
        }
    }

    /// 追加一条之后只读追加的那一段：把去重账本清空再同步，仍然只导入 1 条。
    /// （整份重读的话，账本一空就会把历史那几条再导一遍。）
    #[test]
    fn dsh_usage_resumes_from_the_cursor_instead_of_rescanning() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        let mut bytes = frame(&[
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
        ]);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        assert_eq!(
            cursor_byte_offset(&db, &path),
            Some(bytes.len() as i64),
            "同步完整帧后游标应当停在文件末尾"
        );

        // 追加一帧，并把去重账本清空：只有真正只读增量时才仍然只导 1 条
        bytes.extend_from_slice(&frame(&[assistant_message(
            1,
            2,
            "m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        )]));
        fs::write(&path, &bytes).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM session_usage_dedup", [])
            .unwrap();

        let second = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(second.imported, 1, "只应导入追加的那一条");
        assert_eq!(row_count(&db), 2);
        assert_eq!(
            cursor_byte_offset(&db, &path),
            Some(bytes.len() as i64),
            "游标应当推进到新的文件末尾"
        );
    }

    /// 末尾写了一半的帧不能让游标越过它，否则那一帧永远不会被读。
    #[test]
    fn dsh_usage_cursor_stops_before_a_torn_tail_frame() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        let complete = frame(&[
            header(),
            step_start(1, 1, 1_700_000_000_000),
            assistant_message(
                1,
                1,
                "m1",
                1_700_000_003_000,
                "deepseek-flash",
                100,
                50,
                900,
                1_700_000_000_200,
            ),
        ]);
        let pending = frame(&[assistant_message(
            1,
            2,
            "m2",
            1_700_000_012_500,
            "deepseek-flash",
            20,
            10,
            1_000,
            1_700_000_010_300,
        )]);
        let mut bytes = complete.clone();
        bytes.extend_from_slice(&pending[..pending.len() / 2]);
        fs::write(&path, &bytes).unwrap();

        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        assert_eq!(
            cursor_byte_offset(&db, &path),
            Some(complete.len() as i64),
            "游标必须停在完整帧的末尾"
        );

        // 半帧写完后接着读，导入新的一条
        bytes.extend_from_slice(&pending[pending.len() / 2..]);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 1);
        assert_eq!(row_count(&db), 2);
    }

    /// 日志被重写（变短）时从头重扫，且不会把已经入过库的请求再导一遍。
    #[test]
    fn dsh_usage_rescans_a_truncated_log_without_duplicates() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("--proj--")
            .join("session-test")
            .join("session.v4.jsonl");
        let header_event = header();
        write_lines(
            &path,
            &[
                header_event.clone(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    100,
                    50,
                    900,
                    1_700_000_000_200,
                ),
                step_start(1, 2, 1_700_000_010_000),
                assistant_message(
                    1,
                    2,
                    "m2",
                    1_700_000_012_500,
                    "deepseek-flash",
                    20,
                    10,
                    1_000,
                    1_700_000_010_300,
                ),
            ],
        );
        assert_eq!(sync_dsh_usage_from(&db, dir.path()).unwrap().imported, 2);

        // 用户把日志重写成更短的一份：保留 m1，去掉 m2
        write_lines(
            &path,
            &[
                header_event,
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    100,
                    50,
                    900,
                    1_700_000_000_200,
                ),
            ],
        );
        let rewritten = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(rewritten.imported, 0, "重写后不该重复导入");
        assert_eq!(rewritten.skipped, 1);
        assert_eq!(row_count(&db), 2);
    }

    #[test]
    fn dsh_usage_reports_missing_session_root_as_empty() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let result = sync_dsh_usage_from(&db, &missing).unwrap();
        assert_eq!(result.files_scanned, 0);
        assert_eq!(result.imported, 0);
        assert!(result.errors.is_empty());
    }

    #[test]
    fn dsh_usage_counts_a_forked_message_only_once() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let parent = dir
            .path()
            .join("--proj--")
            .join("session-parent")
            .join("session.v4.jsonl");
        write_lines(
            &parent,
            &[
                header(),
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    100,
                    50,
                    900,
                    1_700_000_000_200,
                ),
            ],
        );

        // 分叉会话：父会话的前缀被原样抄进新日志（header.seedLength），m1 因此出现两次。
        let forked = dir
            .path()
            .join("--proj--")
            .join("session-fork")
            .join("session.v4.jsonl");
        let mut seed_header = header();
        seed_header["seedLength"] = json!(3);
        write_lines(
            &forked,
            &[
                seed_header,
                step_start(1, 1, 1_700_000_000_000),
                assistant_message(
                    1,
                    1,
                    "m1",
                    1_700_000_003_000,
                    "deepseek-flash",
                    100,
                    50,
                    900,
                    1_700_000_000_200,
                ),
                step_start(1, 2, 1_700_000_010_000),
                assistant_message(
                    1,
                    2,
                    "m2",
                    1_700_000_012_500,
                    "deepseek-flash",
                    20,
                    10,
                    1_000,
                    1_700_000_010_300,
                ),
            ],
        );

        let result = sync_dsh_usage_from(&db, dir.path()).unwrap();
        assert_eq!(result.imported, 2);
        assert_eq!(result.skipped, 1);
        assert_eq!(row_count(&db), 2);
    }

    #[test]
    #[serial]
    fn dsh_usage_reads_session_root_from_env_override() {
        let dir = tempfile::tempdir().unwrap();
        let previous = std::env::var_os("DSH_HOME");
        set_dsh_home(Some(dir.path().as_os_str()));
        assert_eq!(dsh_sessions_root(), dir.path().join("sessions"));
        set_dsh_home(previous.as_deref());
    }

    /// 单元测试并行跑，只在本测试内部改这个变量，并在结束时还原。
    fn set_dsh_home(value: Option<&std::ffi::OsStr>) {
        match value {
            Some(value) => std::env::set_var("DSH_HOME", value),
            None => std::env::remove_var("DSH_HOME"),
        }
    }
}
