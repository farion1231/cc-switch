//! OpenClaw 会话日志用量导入。
//!
//! OpenClaw 2026.12 起把每个 agent 的 live 会话写进一个 SQLite 库：
//! `<openclaw_dir>/agents/<agent>/agent/openclaw-agent.sqlite`。用量挂在
//! `transcript_events` 的 assistant 事件上，载荷可能是明文 JSON，也可能是
//! zstd 压缩的二进制，所以必须逐行解码，不能在 SQL 侧用 `json_extract`
//! 预筛。
//!
//! 数据流：
//!
//! ```text
//! agents/<agent>/agent/openclaw-agent.sqlite
//!   → transcript_events（按 session 流式读取）
//!   → 解码明文 / zstd → 解析最小字段
//!   → 按 event.id 去重 → 定价 → proxy_request_logs
//! ```
//!
//! 游标按库记录在 `session_log_sync`：`last_modified` 取主库与 `-wal`
//! 的较大 mtime，`last_line_offset` 记主库与 `-wal` 长度之和，`parser_state` 保存每个
//! session 的 `next_seq` 和最近一次思考强度。明细按有界批次提交，游标
//! 只在全部批次成功后写一次；中途失败时旧游标不变，下一轮靠去重台账
//! 重扫，不会重复计费。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::openclaw_config::get_openclaw_dir;
use crate::proxy::usage::calculator::ModelPricing;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::session_usage::{
    backfill_reasoning_effort_on_conn, cost_columns, metadata_modified_nanos, SessionSyncResult,
    SyncCursors,
};
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH;
use crate::services::usage_stats::find_model_pricing;
use crate::session_manager::content::MAX_TEXT_BYTES;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, SystemTime};

/// 写入 `proxy_request_logs.app_type` 的应用标识。
const OPENCLAW_APP_TYPE: &str = "openclaw";
/// `proxy_request_logs.data_source` 与 `session_usage_dedup.data_source`。
const OPENCLAW_DATA_SOURCE: &str = "openclaw_session";
/// 详情面板用来区分来源的 `provider_type`。
const OPENCLAW_PROVIDER_TYPE: &str = "openclaw_session";
/// 每个 agent 库的精确文件名；兄弟 `*.sqlite` 不能当作用量库。
const STORE_FILE: &str = "openclaw-agent.sqlite";
/// `session_log_sync.file_path` prefix, same style as DSH `dsh:<path>`.
const CURSOR_PREFIX: &str = "openclaw:";
/// 每批最多写入的 assistant 事件数（PRD 要求 500 至 1,000）。
const MAX_BATCH_EVENTS: usize = 500;
/// zstd 载荷的解码上限，与 OpenClaw schema 的 4 MB 约束一致。
const MAX_ZSTD_EVENT_BYTES: usize = 4 * 1024 * 1024;
/// 同库同类告警每轮最多打印的条数，避免大量损坏行刷屏。
const MAX_WARN_PER_STORE: u32 = 5;
/// `parser_state` 结构版本。
const PARSER_STATE_VERSION: u32 = 1;
/// 思考强度映射规则版本；规则变更时递增以触发一次全量补录。
const EFFORT_RULE_VERSION: u32 = 2;
/// 请求耗时超过 24 小时视为时钟异常，写 0。
const MAX_LATENCY_MS: i64 = 24 * 60 * 60 * 1000;
const LOG_PREFIX: &str = "[OPENCLAW-SYNC]";

const DEDUP_INSERT_SQL: &str = "INSERT OR IGNORE INTO session_usage_dedup
    (data_source, request_id, semantic_id, has_entry_id)
    VALUES (?1, ?2, ?2, ?3)";

const DETAIL_EXISTS_SQL: &str =
    "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = ?1)";

const CURSOR_UPSERT_SQL: &str = "INSERT INTO session_log_sync
    (file_path, last_modified, last_line_offset, last_synced_at,
     last_byte_offset, last_tail_fingerprint, parser_state, reasoning_effort_synced)
VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5, 1)
ON CONFLICT(file_path) DO UPDATE SET
    last_modified = excluded.last_modified,
    last_line_offset = excluded.last_line_offset,
    last_synced_at = excluded.last_synced_at,
    last_byte_offset = NULL,
    last_tail_fingerprint = NULL,
    parser_state = excluded.parser_state,
    reasoning_effort_synced = 1";

/// 一条事件只反序列化用量所需字段；`content` 不声明，交给 serde 跳过。
#[derive(Debug, Clone, Deserialize)]
struct RawEvent {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "customType")]
    custom_type: Option<String>,
    id: Option<String>,
    #[serde(rename = "supersedesEntryId")]
    supersedes_entry_id: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "durationMs")]
    duration_ms: Option<Value>,
    #[serde(rename = "thinkingLevel")]
    thinking_level: Option<String>,
    level: Option<String>,
    message: Option<RawMessage>,
    data: Option<Value>,
    /// fork 会话的 `session` 头会带父会话或继承来源，用于决定扫描顺序。
    #[serde(rename = "parentSession")]
    parent_session: Option<Value>,
    #[serde(rename = "inheritedThrough")]
    inherited_through: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawMessage {
    role: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    usage: Option<RawUsage>,
    #[serde(rename = "stopReason")]
    stop_reason: Option<String>,
    #[serde(rename = "errorMessage")]
    error_message: Option<String>,
    timestamp: Option<Value>,
    #[serde(rename = "durationMs")]
    duration_ms: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawUsage {
    input: Option<Value>,
    output: Option<Value>,
    #[serde(rename = "cacheRead")]
    cache_read: Option<Value>,
    #[serde(rename = "cacheWrite")]
    cache_write: Option<Value>,
    #[serde(rename = "totalTokens")]
    total_tokens: Option<Value>,
    cost: Option<Value>,
}

enum DecodedEvent {
    Event(Box<RawEvent>, Option<String>),
    /// `event_json` 与 `event_zstd` 都为空：冷归档行，按 skipped 处理。
    Archived,
}

/// 一条已通过计入规则、等待入库的 assistant 事件。
struct PendingEvent {
    request_id: String,
    has_entry_id: i64,
    provider_id: String,
    model: String,
    usage: TokenUsage,
    /// 源端显式费用；`Some` 时不再按模型定价重算。
    source_costs: Option<[Decimal; 5]>,
    status_code: i64,
    error_message: Option<String>,
    session_id: String,
    created_at: i64,
    latency_ms: i64,
    started_at: Option<i64>,
    reasoning_effort: Option<String>,
}

/// 一条待计费事件及其载荷；压缩收据的载荷在 `data`，普通消息在 `message`。
struct BillingEvent<'a> {
    event: &'a RawEvent,
    message: Cow<'a, RawMessage>,
    is_compaction: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ParserState {
    v: u32,
    ev: u32,
    sessions: BTreeMap<String, SessionState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionState {
    next_seq: i64,
    level: Option<String>,
}

/// 一个 session 在本轮的扫描起点信息；`sync_store` 按此顺序扫描。
struct SessionScanOrder {
    session_id: String,
    max_seq: i64,
    /// `MIN(created_at)`，用于决定 fork 会话之间的先后。
    first_created_at: Option<i64>,
    /// 首条事件是带 `parentSession` / `inheritedThrough` 的 `session` 头。
    is_fork: bool,
}

/// 告警类别；每类独立限频，避免大量解码失败淹没其它重要告警。
#[derive(Clone, Copy)]
enum WarnKind {
    Decode,
    Provider,
    Timestamp,
    Data,
    Write,
}

/// 同库同类告警限频：每类前几条打印，其余只计入结果。
struct WarnBudget {
    remaining: [u32; 5],
}

impl WarnBudget {
    fn new() -> Self {
        Self {
            remaining: [MAX_WARN_PER_STORE; 5],
        }
    }

    fn warn(&mut self, kind: WarnKind, message: String) {
        let index = match kind {
            WarnKind::Decode => 0,
            WarnKind::Provider => 1,
            WarnKind::Timestamp => 2,
            WarnKind::Data => 3,
            WarnKind::Write => 4,
        };
        if self.remaining[index] > 0 {
            self.remaining[index] -= 1;
            log::warn!("{LOG_PREFIX} {message}");
        }
    }
}

enum WriteOutcome {
    Inserted,
    Skipped,
    Backfilled,
}

/// 写入失败按 PRD FR-12 分类：约束冲突等永久错误跳过该行，其余按暂时错误重试。
enum Failure {
    Transient(AppError),
    Permanent(AppError),
}

impl From<rusqlite::Error> for Failure {
    fn from(error: rusqlite::Error) -> Self {
        let message = AppError::Database(error.to_string());
        match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::ConstraintViolation) => Self::Permanent(message),
            _ => Self::Transient(message),
        }
    }
}

/// 一个 agent 库在本轮扫描中的累计状态。
struct StoreScan<'a> {
    db: &'a Database,
    db_path: &'a Path,
    key: &'a str,
    mtime: i64,
    size: i64,
    result: SessionSyncResult,
    backfilled: u32,
    warn: WarnBudget,
    batch: Vec<PendingEvent>,
    /// model → (归一化后的计价名, 定价)；同一模型只解析一次。
    pricing_cache: HashMap<String, (Option<String>, Option<ModelPricing>)>,
    #[cfg(test)]
    batches_committed: usize,
}

impl<'a> StoreScan<'a> {
    fn new(db: &'a Database, db_path: &'a Path, key: &'a str, mtime: i64, size: i64) -> Self {
        Self {
            db,
            db_path,
            key,
            mtime,
            size,
            result: SessionSyncResult::default(),
            backfilled: 0,
            warn: WarnBudget::new(),
            batch: Vec::with_capacity(MAX_BATCH_EVENTS),
            pricing_cache: HashMap::new(),
            #[cfg(test)]
            batches_committed: 0,
        }
    }

    fn push(&mut self, event: PendingEvent) -> Result<(), AppError> {
        if self.batch.len() >= MAX_BATCH_EVENTS {
            self.flush(None)?;
        }
        self.batch.push(event);
        Ok(())
    }

    /// 提交当前批次。`cursor_state` 为 `Some` 时是最后一批，游标在同一事务写入。
    fn flush(&mut self, cursor_state: Option<&ParserState>) -> Result<(), AppError> {
        let db = self.db;
        let batch = std::mem::take(&mut self.batch);
        let conn = lock_conn!(db.conn);
        let mut tx = conn.unchecked_transaction().map_err(|error| {
            AppError::Database(format!("启动 OpenClaw 用量导入事务失败: {error}"))
        })?;

        let mut imported = 0_u32;
        let mut skipped = 0_u32;
        let mut backfilled = 0_u32;
        for event in &batch {
            let savepoint = tx.savepoint().map_err(|error| {
                AppError::Database(format!("创建 OpenClaw 用量保存点失败: {error}"))
            })?;
            let outcome = write_event(&savepoint, event, &mut self.pricing_cache);
            match outcome {
                Ok(WriteOutcome::Inserted) => {
                    commit_savepoint(savepoint)?;
                    imported += 1;
                }
                Ok(WriteOutcome::Skipped) => {
                    commit_savepoint(savepoint)?;
                    skipped += 1;
                }
                Ok(WriteOutcome::Backfilled) => {
                    commit_savepoint(savepoint)?;
                    skipped += 1;
                    backfilled += 1;
                }
                Err(Failure::Permanent(error)) => {
                    drop(savepoint);
                    self.warn.warn(
                        WarnKind::Write,
                        format!(
                            "跳过无法写入的事件 {} ({}): {error}",
                            event.request_id, event.session_id
                        ),
                    );
                    skipped += 1;
                }
                Err(Failure::Transient(error)) => {
                    drop(savepoint);
                    return Err(error);
                }
            }
        }

        if let Some(state) = cursor_state {
            write_cursor(&tx, self.key, self.mtime, self.size, state)?;
        }
        tx.commit().map_err(|error| {
            AppError::Database(format!("提交 OpenClaw 用量导入事务失败: {error}"))
        })?;
        self.result.imported = self.result.imported.saturating_add(imported);
        self.result.skipped = self.result.skipped.saturating_add(skipped);
        self.backfilled += backfilled;
        #[cfg(test)]
        {
            self.batches_committed += 1;
            if injected_failure_after_batch() == Some(self.batches_committed) {
                return Err(AppError::Database(
                    "injected transient failure after committed batch".to_string(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    static FAIL_AFTER_BATCH: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn injected_failure_after_batch() -> Option<usize> {
    FAIL_AFTER_BATCH.with(|value| value.get())
}

fn commit_savepoint(savepoint: rusqlite::Savepoint<'_>) -> Result<(), AppError> {
    savepoint
        .commit()
        .map_err(|error| AppError::Database(format!("提交 OpenClaw 用量保存点失败: {error}")))
}

/// 一个库的同步结果；即使中途失败，也保留失败前已提交批次的计数。
struct StoreSync {
    result: SessionSyncResult,
    backfilled: u32,
    error: Option<AppError>,
}

impl StoreSync {
    fn empty() -> Self {
        Self {
            result: SessionSyncResult::default(),
            backfilled: 0,
            error: None,
        }
    }

    fn failed(error: AppError) -> Self {
        Self {
            error: Some(error),
            ..Self::empty()
        }
    }
}

/// 生产入口：根目录取 `get_openclaw_dir()/agents`。
pub(crate) fn sync_openclaw_usage_with_cursors(
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let root = get_openclaw_dir().join("agents");
    sync_openclaw_usage_from_agents(&root, db, cursors)
}

/// 测试与本地对账入口；`root` 是 OpenClaw 根目录，内部再拼 `agents/`。
#[cfg(test)]
pub(crate) fn sync_openclaw_usage_from_path(
    root: &Path,
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    sync_openclaw_usage_from_agents(&root.join("agents"), db, cursors)
}

fn sync_openclaw_usage_from_agents(
    root: &Path,
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let stores = discover_stores(root);
    let mut result = SessionSyncResult {
        files_scanned: stores.len() as u32,
        ..Default::default()
    };
    let mut backfilled = 0_u32;
    let mut notify_partial = false;

    for db_path in &stores {
        let part = sync_store(db, db_path, cursors);
        result.imported = result.imported.saturating_add(part.result.imported);
        result.skipped = result.skipped.saturating_add(part.result.skipped);
        result.errors.extend(part.result.errors);
        backfilled += part.backfilled;
        if let Some(error) = part.error {
            log::error!(
                "{LOG_PREFIX} 同步 OpenClaw 用量库失败 {}: {error}",
                db_path.display()
            );
            result
                .errors
                .push(format!("OpenClaw 用量库 {}: {error}", db_path.display()));
            if part.result.imported > 0 || part.backfilled > 0 {
                notify_partial = true;
            }
        }
    }

    // 仅补录强度时也要刷新用量页；部分批次已入库但本库最终失败时同样刷新。
    if (result.imported == 0 && backfilled > 0) || notify_partial {
        crate::usage_events::notify_log_recorded();
    }
    log::info!(
        "{LOG_PREFIX} 同步完成: 导入 {} 条, 跳过 {} 条, 文件 {} 个, 错误 {} 条",
        result.imported,
        result.skipped,
        result.files_scanned,
        result.errors.len()
    );
    Ok(result)
}

/// 只认 `<agent>/agent/openclaw-agent.sqlite`，按 agent 路径排序保证可复现。
fn discover_stores(root: &Path) -> Vec<PathBuf> {
    let Ok(root_canonical) = root.canonicalize() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&root_canonical) else {
        return Vec::new();
    };
    let mut stores = Vec::new();
    for entry in entries.flatten() {
        let agent = entry.path();
        if !agent.is_dir() {
            continue;
        }
        let Ok(agent_canonical) = agent.canonicalize() else {
            continue;
        };
        if !agent_canonical.starts_with(&root_canonical) {
            continue;
        }
        let db_path = agent_canonical.join("agent").join(STORE_FILE);
        let Ok(db_canonical) = db_path.canonicalize() else {
            continue;
        };
        if !db_canonical.starts_with(&root_canonical) || !db_canonical.is_file() {
            continue;
        }
        stores.push(db_canonical);
    }
    stores.sort();
    stores
}

fn sync_store(db: &Database, db_path: &Path, cursors: &SyncCursors) -> StoreSync {
    // mtime 必须在打开源库之前采样；扫描期间追加的事件由下一轮补扫。
    let canonical = db_path
        .canonicalize()
        .unwrap_or_else(|_| db_path.to_path_buf());
    let metadata = match fs::metadata(&canonical) {
        Ok(metadata) => metadata,
        Err(error) => return StoreSync::failed(AppError::io(&canonical, error)),
    };
    let mut mtime = metadata_modified_nanos(&metadata);
    let wal_path = sibling_path(&canonical, "-wal");
    let mut wal_size = 0_i64;
    if let Ok(wal_metadata) = fs::metadata(&wal_path) {
        mtime = mtime.max(metadata_modified_nanos(&wal_metadata));
        wal_size = wal_metadata.len() as i64;
    }
    // WAL 追加阶段主库长度不变；把 WAL 长度计入游标，避免同一时间片内
    // 仅 WAL 增长时误命中快路径。
    let size = (metadata.len() as i64).saturating_add(wal_size);
    let key = format!("{CURSOR_PREFIX}{}", canonical.display());

    let cursor = cursors.get(&key);
    let saved_state = cursor.and_then(|cursor| decode_parser_state(cursor.parser_state.as_deref()));
    let effort_synced = cursor.is_some_and(|cursor| cursor.reasoning_effort_synced);
    let unchanged = cursor
        .is_some_and(|cursor| cursor.last_modified == mtime && cursor.last_line_offset == size);
    if unchanged && saved_state.is_some() && effort_synced {
        log::debug!("{LOG_PREFIX} 文件未变化，跳过 {}", db_path.display());
        return StoreSync::empty();
    }

    let source = match open_source(&canonical) {
        Ok(conn) => conn,
        Err(error) if is_whole_store_error(&error) => {
            return skip_whole_store(db_path, &error);
        }
        Err(error) => {
            return StoreSync::failed(AppError::Database(format!(
                "无法打开 OpenClaw 用量库 {}: {error}",
                db_path.display()
            )));
        }
    };

    let table_exists = match transcript_events_exists(&source) {
        Ok(exists) => exists,
        Err(error) if is_whole_store_error(&error) => {
            return skip_whole_store(db_path, &error);
        }
        Err(error) => {
            return StoreSync::failed(source_error(db_path, "检查 transcript_events 表", error));
        }
    };
    if !table_exists {
        log::debug!(
            "{LOG_PREFIX} {} 没有 transcript_events 表，按旧版 OpenClaw 跳过",
            db_path.display()
        );
        return StoreSync::empty();
    }

    let columns = match transcript_columns(&source) {
        Ok(columns) => columns,
        Err(error) if is_whole_store_error(&error) => {
            return skip_whole_store(db_path, &error);
        }
        Err(error) => {
            return StoreSync::failed(source_error(
                db_path,
                "读取 transcript_events 列信息",
                error,
            ));
        }
    };
    let current_sessions = match current_session_max_seq(&source, &columns) {
        Ok(sessions) => sessions,
        Err(error) if is_whole_store_error(&error) => {
            return skip_whole_store(db_path, &error);
        }
        Err(error) => {
            return StoreSync::failed(source_error(db_path, "查询会话扫描顺序", error));
        }
    };

    // 游标状态非法、强度规则升级或旧游标从未补录强度时，从每个 session 的
    // seq = 0 全量重扫；去重台账保证不会重复入库。
    let full_rescan = saved_state.is_none() || !effort_synced;
    let saved_sessions = if full_rescan {
        BTreeMap::new()
    } else {
        saved_state.map(|state| state.sessions).unwrap_or_default()
    };

    let mut scan = StoreScan::new(db, db_path, &key, mtime, size);
    let scan_outcome = (|| -> Result<(), AppError> {
        let mut next_seqs: HashMap<String, i64> = HashMap::new();
        let mut levels: HashMap<String, Option<String>> = HashMap::new();

        for session in &current_sessions {
            let session_id = session.session_id.as_str();
            let mut next_seq = if full_rescan {
                0
            } else {
                saved_sessions
                    .get(session_id)
                    .map(|state| state.next_seq)
                    .unwrap_or(0)
            };
            let mut level = if full_rescan {
                None
            } else {
                saved_sessions
                    .get(session_id)
                    .and_then(|state| state.level.clone())
            };
            // 单个 session 的 seq 回退只回退该 session，不触发整库重扫；
            // 旧游标的强度来自可能已被删除的切档事件，必须一起清空。
            if seq_regressed(session.max_seq, next_seq) {
                log::warn!("{LOG_PREFIX} session {session_id} 的 seq 回退，仅该会话从 0 重扫");
                next_seq = 0;
                level = None;
            }
            let max_seen = scan_session(
                &source, &columns, session_id, next_seq, &mut level, &mut scan,
            )?;
            next_seqs.insert(session_id.to_string(), next_seq_after(max_seen, next_seq));
            levels.insert(session_id.to_string(), level);
        }

        let sessions = next_seqs
            .into_iter()
            .map(|(session_id, next_seq)| {
                let level = levels.get(&session_id).cloned().flatten();
                (session_id, SessionState { next_seq, level })
            })
            .collect();
        let state = ParserState {
            v: PARSER_STATE_VERSION,
            ev: EFFORT_RULE_VERSION,
            sessions,
        };
        // 最后一批与游标同事务提交；没有新增事件时也要单独写游标。
        scan.flush(Some(&state))?;
        Ok(())
    })();

    StoreSync {
        result: scan.result,
        backfilled: scan.backfilled,
        error: scan_outcome.err(),
    }
}

fn skip_whole_store(db_path: &Path, error: &rusqlite::Error) -> StoreSync {
    log::warn!(
        "{LOG_PREFIX} 无法读取 OpenClaw 用量库 {}，整库跳过并保留旧游标: {error}",
        db_path.display()
    );
    StoreSync::empty()
}

/// 单个 session 的 seq 是否回退；`next_seq` 异常到无法减一时按回退处理。
fn seq_regressed(max_seq: i64, next_seq: i64) -> bool {
    next_seq
        .checked_sub(1)
        .is_none_or(|previous| max_seq < previous)
}

/// 下一轮从本轮最大 seq + 1 开始；溢出时饱和到 `i64::MAX`，由台账去重兜底。
fn next_seq_after(max_seen: Option<i64>, current: i64) -> i64 {
    max_seen.map_or(current, |seq| seq.saturating_add(1))
}

fn source_error(db_path: &Path, action: &str, error: rusqlite::Error) -> AppError {
    AppError::Database(format!(
        "OpenClaw 用量库 {} {action}失败: {error}",
        db_path.display()
    ))
}

fn open_source(db_path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(5_000))?;
    Ok(conn)
}

fn is_whole_store_error(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::NotADatabase) | Some(rusqlite::ErrorCode::DatabaseCorrupt)
    )
}

fn transcript_events_exists(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master
         WHERE type = 'table' AND name = 'transcript_events')",
        [],
        |row| row.get(0),
    )
}

fn transcript_columns(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare("PRAGMA table_info(transcript_events)")?;
    let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut names = HashSet::new();
    for column in columns {
        names.insert(column?.to_ascii_lowercase());
    }
    Ok(names)
}

/// 列出每个 session 的最大 seq，并按扫描顺序排列：非 fork 的父会话先于 fork
/// 子会话，让共享的继承历史归属父会话；同类按首条事件时间升序，最后按
/// `session_id` 兜底，保证顺序稳定。
fn current_session_max_seq(
    conn: &Connection,
    columns: &HashSet<String>,
) -> rusqlite::Result<Vec<SessionScanOrder>> {
    let mut stmt = conn.prepare(
        "SELECT session_id, MAX(seq), MIN(seq)
         FROM transcript_events GROUP BY session_id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, Option<i64>>(2)?,
        ))
    })?;
    let mut sessions = Vec::new();
    for row in rows {
        let (session_id, max_seq, min_seq) = row?;
        let (is_fork, first_created_at) = match min_seq {
            Some(min_seq) => session_first_event(conn, columns, &session_id, min_seq)?,
            None => (false, None),
        };
        sessions.push(SessionScanOrder {
            session_id,
            max_seq,
            first_created_at,
            is_fork,
        });
    }
    sessions.sort_by(|a, b| {
        a.is_fork
            .cmp(&b.is_fork)
            .then_with(|| a.first_created_at.cmp(&b.first_created_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    Ok(sessions)
}

/// 读取 session 最小 seq 那一行的事件载荷，返回是否为 fork 会话头及首条事件时间；
/// 载荷缺失、行被并发删除或解码失败按非 fork 处理。
fn session_first_event(
    conn: &Connection,
    columns: &HashSet<String>,
    session_id: &str,
    min_seq: i64,
) -> rusqlite::Result<(bool, Option<i64>)> {
    let sql = format!(
        "SELECT {} FROM transcript_events
         WHERE session_id = ?1 AND seq = ?2 LIMIT 1",
        event_payload_select(columns)
    );
    let row = conn
        .query_row(&sql, params![session_id, min_seq], |row| {
            let utf8_bytes: Option<i64> = if columns.contains("event_utf8_bytes") {
                row.get(3)?
            } else {
                None
            };
            Ok((
                raw_column(row, 0)?,
                raw_column(row, 1)?,
                row.get(2)?,
                utf8_bytes,
            ))
        })
        .optional()?;
    let Some((event_json, event_zstd, created_at, utf8_bytes)) = row else {
        return Ok((false, None));
    };
    let decoded = decode_event(
        event_json.as_deref().filter(|bytes| !bytes.is_empty()),
        event_zstd.as_deref().filter(|bytes| !bytes.is_empty()),
        utf8_bytes,
    );
    let is_fork = matches!(decoded, Ok(DecodedEvent::Event(event, _)) if is_fork_header(&event));
    Ok((is_fork, created_at))
}

/// 首条事件是带 `parentSession` 或 `inheritedThrough` 的 `session` 头时视为 fork。
fn is_fork_header(event: &RawEvent) -> bool {
    event.kind.as_deref() == Some("session")
        && (json_non_empty(&event.parent_session) || json_non_empty(&event.inherited_through))
}

/// `null`、空白字符串和空容器都按未设置处理。
fn json_non_empty(value: &Option<Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        Some(_) => true,
    }
}

/// `event_json` / `event_zstd` / `event_utf8_bytes` 列片段；旧库可能没有
/// `event_zstd` 与 `event_utf8_bytes`，缺失时用 `NULL` 占位以保持列序稳定。
fn event_payload_select(columns: &HashSet<String>) -> String {
    let zstd_column = if columns.contains("event_zstd") {
        "event_zstd"
    } else {
        "NULL AS event_zstd"
    };
    let utf8_column = if columns.contains("event_utf8_bytes") {
        ", event_utf8_bytes"
    } else {
        ""
    };
    format!("event_json, {zstd_column}, created_at{utf8_column}")
}

/// 按 session 流式读取 `seq >= next_seq` 的事件，返回本轮见到的最大 seq。
fn scan_session(
    source: &Connection,
    columns: &HashSet<String>,
    session_id: &str,
    next_seq: i64,
    level: &mut Option<String>,
    scan: &mut StoreScan<'_>,
) -> Result<Option<i64>, AppError> {
    let sql = format!(
        "SELECT seq, {}
         FROM transcript_events
         WHERE session_id = ?1 AND seq >= ?2
         ORDER BY seq",
        event_payload_select(columns)
    );
    let mut stmt = source
        .prepare(&sql)
        .map_err(|error| source_error(scan.db_path, "准备事件查询", error))?;
    let mut rows = stmt
        .query(params![session_id, next_seq])
        .map_err(|error| source_error(scan.db_path, "查询事件", error))?;

    let mut max_seen: Option<i64> = None;
    while let Some(row) = rows
        .next()
        .map_err(|error| source_error(scan.db_path, "读取事件行", error))?
    {
        let seq: i64 = row
            .get(0)
            .map_err(|error| source_error(scan.db_path, "读取事件 seq", error))?;
        max_seen = Some(max_seen.map_or(seq, |previous| previous.max(seq)));
        let event_json = raw_column(row, 1)
            .map_err(|error| source_error(scan.db_path, "读取 event_json", error))?;
        let event_zstd = raw_column(row, 2)
            .map_err(|error| source_error(scan.db_path, "读取 event_zstd", error))?;
        let created_at: Option<i64> = row
            .get(3)
            .map_err(|error| source_error(scan.db_path, "读取 created_at", error))?;
        let utf8_bytes: Option<i64> = if columns.contains("event_utf8_bytes") {
            row.get(4)
                .map_err(|error| source_error(scan.db_path, "读取 event_utf8_bytes", error))?
        } else {
            None
        };

        let decoded = match decode_event(
            event_json.as_deref().filter(|bytes| !bytes.is_empty()),
            event_zstd.as_deref().filter(|bytes| !bytes.is_empty()),
            utf8_bytes,
        ) {
            Ok(decoded) => decoded,
            Err(reason) => {
                scan.result.skipped += 1;
                scan.warn.warn(
                    WarnKind::Decode,
                    format!("跳过无法解码的事件 session={session_id} seq={seq}: {reason}"),
                );
                continue;
            }
        };

        let DecodedEvent::Event(event, fingerprint) = decoded else {
            scan.result.skipped += 1;
            scan.warn.warn(
                WarnKind::Decode,
                format!("跳过冷归档事件 session={session_id} seq={seq}: 两种载荷都为空"),
            );
            continue;
        };

        // 切档事件先于改写过滤处理：被重新追加的 `thinking_level_change`
        // 仍要更新强度，fork 子会话才能继承父会话的当前档位。
        if event.kind.as_deref() == Some("thinking_level_change") {
            if let Some(next_level) = thinking_level_from_event(&event) {
                *level = next_level;
            }
            continue;
        }

        // 改写副本（上下文截断、签名修复、消息编辑）沿用原事件的用量，跳过以免重复计费。
        if event
            .supersedes_entry_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
        {
            scan.result.skipped += 1;
            continue;
        }

        let (message, event_level, is_compaction) = match event.kind.as_deref() {
            Some("message") => match event.message.as_ref() {
                Some(message) if message.role.as_deref() == Some("assistant") => {
                    (Cow::Borrowed(message), level.as_deref(), false)
                }
                _ => continue,
            },
            Some("custom")
                if event.custom_type.as_deref() == Some("openclaw.compaction-attempt") =>
            {
                let Some(data) = event.data.as_ref() else {
                    scan.result.skipped += 1;
                    scan.warn.warn(
                        WarnKind::Decode,
                        format!("跳过缺少 data 的压缩回执 session={session_id} seq={seq}"),
                    );
                    continue;
                };
                let Ok(data) = serde_json::from_value::<RawMessage>(data.clone()) else {
                    scan.result.skipped += 1;
                    scan.warn.warn(
                        WarnKind::Decode,
                        format!("跳过无法解析的压缩回执 session={session_id} seq={seq}"),
                    );
                    continue;
                };
                (Cow::Owned(data), None, true)
            }
            _ => continue,
        };

        match parse_assistant_event(
            BillingEvent {
                event: &event,
                message,
                is_compaction,
            },
            fingerprint,
            session_id,
            created_at,
            event_level,
            &mut scan.warn,
        ) {
            Some(pending) => scan.push(pending)?,
            None => scan.result.skipped += 1,
        }
    }
    Ok(max_seen)
}

/// 按原始字节读取 TEXT/BLOB 载荷；不能用 `Vec<u8>` 直接接 TEXT，
/// 否则非法 UTF-8 会在读取阶段变成整行错误，而不是可跳过的解码失败。
fn raw_column(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<Vec<u8>>> {
    use rusqlite::types::ValueRef;

    match row.get_ref(index)? {
        ValueRef::Null => Ok(None),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => Ok(Some(bytes.to_vec())),
        other => Err(rusqlite::Error::InvalidColumnType(
            index,
            "event payload".to_string(),
            other.data_type(),
        )),
    }
}

fn decode_event(
    event_json: Option<&[u8]>,
    event_zstd: Option<&[u8]>,
    utf8_bytes: Option<i64>,
) -> Result<DecodedEvent, &'static str> {
    let raw: std::borrow::Cow<[u8]> = if let Some(json) = event_json {
        if json.len() as u64 > MAX_TEXT_BYTES {
            return Err("明文事件超过 32 MiB 上限");
        }
        std::borrow::Cow::Borrowed(json)
    } else if let Some(zstd) = event_zstd {
        if utf8_bytes.is_some_and(|bytes| bytes > MAX_ZSTD_EVENT_BYTES as i64) {
            return Err("zstd 事件超过 4 MiB 上限");
        }
        let mut decoded = Vec::new();
        zstd::stream::read::Decoder::new(zstd)
            .map_err(|_| "zstd 解码器创建失败")?
            .take(MAX_ZSTD_EVENT_BYTES as u64 + 1)
            .read_to_end(&mut decoded)
            .map_err(|_| "zstd 解码失败")?;
        if decoded.len() > MAX_ZSTD_EVENT_BYTES {
            return Err("zstd 事件超过 4 MiB 上限");
        }
        std::borrow::Cow::Owned(decoded)
    } else {
        return Ok(DecodedEvent::Archived);
    };

    let text = std::str::from_utf8(&raw).map_err(|_| "非法 UTF-8")?;
    let event: RawEvent = serde_json::from_str(text).map_err(|_| "JSON 解析失败")?;
    let fingerprint = event
        .id
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty)
        .then(|| sha256_hex(&raw));
    Ok(DecodedEvent::Event(Box::new(event), fingerprint))
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn decode_parser_state(raw: Option<&str>) -> Option<ParserState> {
    let state: ParserState = serde_json::from_str(raw?).ok()?;
    (state.v == PARSER_STATE_VERSION && state.ev == EFFORT_RULE_VERSION).then_some(state)
}

fn sibling_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// 解析一条 assistant 事件；返回 `None` 表示按规则跳过。
fn parse_assistant_event(
    billing: BillingEvent<'_>,
    fingerprint: Option<String>,
    session_id: &str,
    source_created_at: Option<i64>,
    level: Option<&str>,
    warn: &mut WarnBudget,
) -> Option<PendingEvent> {
    let BillingEvent {
        event,
        message,
        is_compaction,
    } = billing;
    let message = &*message;
    let provider_id = message.provider.as_deref().map(str::trim).unwrap_or("");
    if provider_id.is_empty() || provider_id == "openclaw" {
        if !provider_id.is_empty() {
            log::debug!("{LOG_PREFIX} 跳过 openclaw 内部合成事件 session={session_id}");
        } else {
            warn.warn(
                WarnKind::Provider,
                format!("跳过 provider 缺失的 assistant 事件 session={session_id}"),
            );
        }
        return None;
    }

    let model = message
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .unwrap_or("unknown")
        .to_string();
    let (usage, totals_consistent) = parse_usage(message.usage.as_ref(), warn);
    let source_costs = parse_source_costs(message.usage.as_ref());
    if !totals_consistent {
        warn.warn(
            WarnKind::Data,
            format!("usage.totalTokens 与四项分量不一致，按分量入库 session={session_id}"),
        );
    }

    let stop_reason = if is_compaction {
        None
    } else {
        message.stop_reason.as_deref()
    };
    if !is_compaction && !is_known_stop_reason(stop_reason) {
        warn.warn(
            WarnKind::Data,
            format!("未知 stopReason，按 200 兜底 session={session_id}"),
        );
    }
    let status_code = status_to_code(stop_reason);
    let error_message = if status_code == 200 {
        None
    } else {
        redact_error_message(message.error_message.as_deref())
            .or_else(|| stop_reason.map(str::to_string))
    };

    let measured_duration = message
        .duration_ms
        .as_ref()
        .and_then(duration_value_ms)
        .or_else(|| event.duration_ms.as_ref().and_then(duration_value_ms));

    // 压缩回执的 `data.timestamp` 是记录/完成时刻，顶层 timestamp 只是追加时刻；
    // 普通 assistant 消息则用顶层 timestamp 作为完成时刻、message.timestamp 作为开始时刻。
    let completion_ms = if is_compaction {
        let completion = message
            .timestamp
            .as_ref()
            .and_then(timestamp_value_ms)
            .filter(|milliseconds| *milliseconds > 0);
        if completion.is_none() {
            warn.warn(
                WarnKind::Timestamp,
                format!("压缩回执缺少 data.timestamp，改用源列 created_at session={session_id}"),
            );
        }
        completion
    } else {
        match event.timestamp.as_deref() {
            Some(timestamp) => match parse_iso_ms(timestamp) {
                Some(milliseconds) if milliseconds > 0 => Some(milliseconds),
                _ => {
                    warn.warn(
                        WarnKind::Timestamp,
                        format!(
                            "顶层 timestamp 无法解析，改用源列 created_at session={session_id}"
                        ),
                    );
                    None
                }
            },
            None => None,
        }
    };

    // 有单调耗时时，message.timestamp 只用于 started_at，不再参与耗时估算，
    // 因此缺失或非法时不应再提示“耗时记 0”。
    let start_ms = if is_compaction {
        None
    } else if measured_duration.is_some() {
        message.timestamp.as_ref().and_then(timestamp_value_ms)
    } else {
        match message.timestamp.as_ref() {
            Some(value) => match timestamp_value_ms(value) {
                Some(milliseconds) => Some(milliseconds),
                None => {
                    warn.warn(
                        WarnKind::Timestamp,
                        format!("message.timestamp 无法解析，耗时记 0 session={session_id}"),
                    );
                    None
                }
            },
            None => {
                warn.warn(
                    WarnKind::Timestamp,
                    format!("message.timestamp 缺失，耗时记 0 session={session_id}"),
                );
                None
            }
        }
    };

    let latency_ms = if is_compaction {
        measured_duration.unwrap_or(0)
    } else {
        match measured_duration {
            Some(duration) => duration,
            None => match measured_latency(completion_ms, start_ms) {
                Some(latency) => latency,
                None => {
                    if completion_ms.is_some() && start_ms.is_some() {
                        warn.warn(
                            WarnKind::Timestamp,
                            format!("耗时异常，记 0 session={session_id}"),
                        );
                    }
                    0
                }
            },
        }
    };

    let created_at = completion_ms
        .map(|milliseconds| milliseconds / 1000)
        .or_else(|| {
            source_created_at
                .filter(|milliseconds| *milliseconds > 0)
                .map(|milliseconds| milliseconds / 1000)
        });
    let Some(created_at) = created_at else {
        let missing_timestamp = if is_compaction {
            "data.timestamp"
        } else {
            "顶层 timestamp"
        };
        warn.warn(
            WarnKind::Timestamp,
            format!("{missing_timestamp} 与源列 created_at 都缺失，跳过 session={session_id}"),
        );
        return None;
    };

    let (request_id, has_entry_id) = match event
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(id) => (format!("{CURSOR_PREFIX}{id}"), 1),
        None => {
            let fingerprint = fingerprint?;
            (format!("{CURSOR_PREFIX}{fingerprint}"), 0)
        }
    };

    Some(PendingEvent {
        request_id,
        has_entry_id,
        provider_id: provider_id.to_string(),
        model,
        usage,
        source_costs,
        status_code,
        error_message,
        session_id: session_id.to_string(),
        created_at,
        latency_ms,
        started_at: start_ms.filter(|milliseconds| *milliseconds > 0),
        reasoning_effort: level.map(str::to_string),
    })
}

fn parse_usage(usage: Option<&RawUsage>, warn: &mut WarnBudget) -> (TokenUsage, bool) {
    let value = |field: Option<&Value>| field.and_then(token_value);
    let input = value(usage.and_then(|usage| usage.input.as_ref())).unwrap_or(0);
    let output = value(usage.and_then(|usage| usage.output.as_ref())).unwrap_or(0);
    let cache_read = value(usage.and_then(|usage| usage.cache_read.as_ref())).unwrap_or(0);
    let cache_write = value(usage.and_then(|usage| usage.cache_write.as_ref())).unwrap_or(0);
    let total = value(usage.and_then(|usage| usage.total_tokens.as_ref()));
    let sum = input
        .saturating_add(output)
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    let consistent = total.is_none_or(|total| total == sum);
    (
        TokenUsage {
            input_tokens: clamp_u32(input, "input", warn),
            output_tokens: clamp_u32(output, "output", warn),
            cache_read_tokens: clamp_u32(cache_read, "cacheRead", warn),
            cache_creation_tokens: clamp_u32(cache_write, "cacheWrite", warn),
            cache_creation_1h_tokens: 0,
            model: None,
            message_id: None,
        },
        consistent,
    )
}

/// OpenClaw 在 `usage.cost.total` 记录用户为私有模型配置的显式费用。
/// 只有正数 total 才视为源端计费；缺失、0 或负数回退到模型定价。
fn parse_source_costs(usage: Option<&RawUsage>) -> Option<[Decimal; 5]> {
    let cost = usage?.cost.as_ref()?;
    let total = parse_decimal(cost.get("total")?)?;
    if total <= Decimal::ZERO {
        return None;
    }
    let component = |key: &str| {
        cost.get(key)
            .and_then(parse_decimal)
            .unwrap_or(Decimal::ZERO)
            .max(Decimal::ZERO)
    };
    Some([
        component("input"),
        component("output"),
        component("cacheRead"),
        component("cacheWrite"),
        total,
    ])
}

fn parse_decimal(value: &Value) -> Option<Decimal> {
    let raw = match value {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.trim().to_string(),
        _ => return None,
    };
    Decimal::from_str(&raw)
        .or_else(|_| Decimal::from_scientific(&raw))
        .ok()
}

fn token_value(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().map(|value| value.max(0) as u64))
            .or_else(|| number.as_f64().map(|value| value.max(0.0) as u64)),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn clamp_u32(value: u64, field: &str, warn: &mut WarnBudget) -> u32 {
    if value > u64::from(u32::MAX) {
        warn.warn(
            WarnKind::Data,
            format!("token 字段 {field} 超过 u32 上限，已截断"),
        );
        u32::MAX
    } else {
        value as u32
    }
}

fn timestamp_value_ms(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64)),
        Value::String(text) => parse_iso_ms(text),
        _ => None,
    }
}

/// 单调时钟耗时；只接受正数且不超过 24 小时，避免异常值污染耗时。
fn duration_value_ms(value: &Value) -> Option<i64> {
    let duration = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    if !duration.is_finite() || duration <= 0.0 {
        return None;
    }
    let rounded = duration.round();
    if rounded <= 0.0 || rounded > MAX_LATENCY_MS as f64 {
        return None;
    }
    Some(rounded as i64)
}

fn parse_iso_ms(timestamp: &str) -> Option<i64> {
    let timestamp = timestamp.trim();
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(timestamp) {
        return Some(parsed.timestamp_millis());
    }
    chrono::NaiveDateTime::parse_from_str(timestamp, "%Y-%m-%dT%H:%M:%S%.f")
        .ok()
        .map(|parsed| parsed.and_utc().timestamp_millis())
}

fn status_to_code(stop_reason: Option<&str>) -> i64 {
    match stop_reason {
        Some("error") => 500,
        Some("aborted") => 499,
        Some("timeout") => 504,
        _ => 200,
    }
}

/// 顶层完成时刻减请求开始时刻；缺失、负值或超过 24 小时都视为不可用。
fn measured_latency(completion_ms: Option<i64>, start_ms: Option<i64>) -> Option<i64> {
    let latency = completion_ms?.checked_sub(start_ms?)?;
    (0..=MAX_LATENCY_MS).contains(&latency).then_some(latency)
}

fn is_known_stop_reason(stop_reason: Option<&str>) -> bool {
    matches!(
        stop_reason,
        Some("stop" | "toolUse" | "length" | "error" | "aborted" | "timeout")
    )
}

/// 按 PRD FR-5 的顺序执行：先去空白，再用主干规则替换密钥样片段，最后按字符截断到 300。
fn redact_error_message(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    crate::services::usage_export::redact_error_message(Some(text))
        .map(|redacted| redacted.chars().take(300).collect())
}

fn thinking_level_from_event(event: &RawEvent) -> Option<Option<String>> {
    if let Some(level) = event.thinking_level.as_deref() {
        return Some(normalize_thinking_level(level));
    }
    event.level.as_deref().map(normalize_thinking_level)
}

fn normalize_thinking_level(level: &str) -> Option<String> {
    let level = level.trim().to_lowercase();
    match level.as_str() {
        "off" | "none" => Some("none".to_string()),
        "minimal" | "low" | "medium" | "high" | "xhigh" | "adaptive" | "max" | "ultra"
        | "persistent" => Some(level),
        _ => None,
    }
}

fn write_event(
    conn: &Connection,
    event: &PendingEvent,
    pricing_cache: &mut HashMap<String, (Option<String>, Option<ModelPricing>)>,
) -> Result<WriteOutcome, Failure> {
    let changed = conn.prepare_cached(DEDUP_INSERT_SQL).and_then(|mut stmt| {
        stmt.execute(params![
            OPENCLAW_DATA_SOURCE,
            event.request_id,
            event.has_entry_id
        ])
    })?;
    if changed == 0 {
        return Ok(if backfill_effort(conn, event)? {
            WriteOutcome::Backfilled
        } else {
            WriteOutcome::Skipped
        });
    }

    // 台账未命中但明细已存在：补写台账后跳过，避免把存量明细当成新导入。
    let detail_exists = conn
        .prepare_cached(DETAIL_EXISTS_SQL)
        .and_then(|mut stmt| stmt.query_row([&event.request_id], |row| row.get::<_, bool>(0)))?;
    if detail_exists {
        return Ok(if backfill_effort(conn, event)? {
            WriteOutcome::Backfilled
        } else {
            WriteOutcome::Skipped
        });
    }

    match insert_detail(conn, event, pricing_cache) {
        Ok(true) => Ok(WriteOutcome::Inserted),
        Ok(false) => Ok(WriteOutcome::Skipped),
        Err(error) => Err(error),
    }
}

fn backfill_effort(conn: &Connection, event: &PendingEvent) -> Result<bool, Failure> {
    let Some(effort) = event.reasoning_effort.as_deref() else {
        return Ok(false);
    };
    backfill_reasoning_effort_on_conn(conn, &event.request_id, OPENCLAW_DATA_SOURCE, Some(effort))
        .map(|updated| updated > 0)
        .map_err(Failure::Transient)
}

/// 与 DSH 同规则：原样能查到定价时不改；否则仅当 `<路由>:<模型>` 的路由前缀
/// 不含 `/` 和 `.`、且去掉前缀后的名字能命中定价表时才改写，避免把
/// `openrouter/...:free`、`qwen3:32b` 这类后缀当成计价模型。
fn resolve_pricing_model(conn: &Connection, model: &str) -> Option<String> {
    if find_model_pricing(conn, model).is_some() {
        return None;
    }
    let (prefix, stripped) = model.split_once(':')?;
    if prefix.is_empty() || stripped.is_empty() || prefix.contains('/') || prefix.contains('.') {
        return None;
    }
    find_model_pricing(conn, stripped)
        .is_some()
        .then(|| stripped.to_string())
}

fn insert_detail(
    conn: &Connection,
    event: &PendingEvent,
    pricing_cache: &mut HashMap<String, (Option<String>, Option<ModelPricing>)>,
) -> Result<bool, Failure> {
    let (pricing_model, pricing) = if let Some(entry) = pricing_cache.get(&event.model) {
        entry.clone()
    } else {
        let pricing_model = resolve_pricing_model(conn, &event.model);
        let pricing = {
            let priced_as = pricing_model.as_deref().unwrap_or(&event.model);
            find_model_pricing(conn, priced_as)
        };
        let entry = (pricing_model, pricing);
        pricing_cache.insert(event.model.clone(), entry.clone());
        entry
    };
    let priced_as = pricing_model.as_deref().unwrap_or(&event.model);
    let pricing = pricing.as_ref();
    let [input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost] = event
        .source_costs
        .map(|costs| costs.map(|cost| cost.to_string()))
        .unwrap_or_else(|| cost_columns(OPENCLAW_APP_TYPE, &event.usage, pricing, Decimal::ONE));
    let inserted = conn
        .prepare_cached(
            "INSERT OR IGNORE INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model, pricing_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_token_semantics,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                total_cost_usd, latency_ms, first_token_ms, duration_ms, status_code,
                error_message, session_id, provider_type, is_streaming, cost_multiplier,
                created_at, data_source, reasoning_effort
            ) VALUES (
                :request_id, :provider_id, :app_type, :model, :model, :pricing_model,
                :input_tokens, :output_tokens, :cache_read_tokens, :cache_creation_tokens,
                :input_token_semantics,
                :input_cost, :output_cost, :cache_read_cost, :cache_creation_cost,
                :total_cost, :latency_ms, NULL, :duration_ms, :status_code,
                :error_message, :session_id, :provider_type, 1, '1.0',
                :created_at, :data_source, :reasoning_effort
            )",
        )
        .and_then(|mut stmt| {
            stmt.execute(rusqlite::named_params! {
                ":request_id": event.request_id,
                ":provider_id": event.provider_id,
                ":app_type": OPENCLAW_APP_TYPE,
                ":model": event.model,
                ":pricing_model": pricing_model,
                ":input_tokens": event.usage.input_tokens,
                ":output_tokens": event.usage.output_tokens,
                ":cache_read_tokens": event.usage.cache_read_tokens,
                ":cache_creation_tokens": event.usage.cache_creation_tokens,
                ":input_token_semantics": INPUT_TOKEN_SEMANTICS_FRESH,
                ":input_cost": input_cost,
                ":output_cost": output_cost,
                ":cache_read_cost": cache_read_cost,
                ":cache_creation_cost": cache_creation_cost,
                ":total_cost": total_cost,
                ":latency_ms": event.latency_ms,
                ":duration_ms": (event.latency_ms > 0).then_some(event.latency_ms),
                ":status_code": event.status_code,
                ":error_message": event.error_message,
                ":session_id": event.session_id,
                ":provider_type": OPENCLAW_PROVIDER_TYPE,
                ":created_at": event.created_at,
                ":data_source": OPENCLAW_DATA_SOURCE,
                ":reasoning_effort": event.reasoning_effort,
            })
        })?;
    if inserted == 0 {
        return Ok(false);
    }
    if event.source_costs.is_none() {
        Database::apply_session_peak_pricing(
            conn,
            &event.request_id,
            priced_as,
            None,
            event.started_at.map(|milliseconds| milliseconds / 1000),
        )
        .map_err(Failure::Transient)?;
    }
    Ok(true)
}

fn write_cursor(
    conn: &Connection,
    key: &str,
    mtime: i64,
    size: i64,
    state: &ParserState,
) -> Result<(), AppError> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let parser_state = serde_json::to_string(state)
        .map_err(|error| AppError::Config(format!("序列化 OpenClaw parser_state 失败: {error}")))?;
    conn.prepare_cached(CURSOR_UPSERT_SQL)
        .and_then(|mut stmt| stmt.execute(params![key, mtime, size, now, parser_state]))
        .map_err(|error| AppError::Database(format!("写入 OpenClaw 同步游标失败: {error}")))?;
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod acceptance_tests;
