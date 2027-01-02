//! ZCode 会话日志使用追踪
//!
//! 从 `~/.zcode/cli/db/db.sqlite` (SQLite) 的 `model_usage` 表中提取精确的
//! token 使用数据，映射到统一的 `proxy_request_logs` 表。
//!
//! ## 数据流
//! ```text
//! ~/.zcode/cli/db/db.sqlite
//!   → model_usage 表（每行一次推理请求，含 tokens / duration / status）
//!   → 过滤 status != 'running' 的已完成记录
//!   → proxy_request_logs 表
//! ```
//!
//! ## WAL 模式说明
//! ZCode 的数据库运行在 WAL 模式：新提交先落在 `-wal` 文件里，主库文件
//! 只有在 checkpoint 时才更新。因此必须同时考虑 `-wal` 的 mtime，否则
//! 会在 checkpoint 之前漏掉刚写入的记录。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::calculator::ModelPricing;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::session_usage::{
    backfill_reasoning_effort_on_conn, cost_columns, metadata_modified_nanos,
    update_sync_state_on_conn, SessionSyncResult, SyncCursors,
};
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH;
use crate::services::usage_stats::{find_model_pricing, proxy_request_id_exists};
use crate::zcode_config::get_zcode_usage_db_path;
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

const ZCODE_DATA_SOURCE: &str = "zcode_session";
/// 强度取值规则的代次，存进游标的 `parser_state`。规则变了就换一个值，存量明细会再补录一次。
/// v4.0.64 没写这个值，那时还不认 `disabled` / `nothink`。
const ZCODE_EFFORT_STATE: &str = "effort-v2";
const ZCODE_DEDUP_EXISTS_SQL: &str =
    "SELECT EXISTS(SELECT 1 FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2)";
const ZCODE_DEDUP_INSERT_SQL: &str = "INSERT OR IGNORE INTO session_usage_dedup
     (data_source, request_id, semantic_id, has_entry_id)
     VALUES (?1, ?2, ?2, 1)";

/// 从 ZCode model_usage 表中提取的单条使用记录
struct ZCodeUsageRow {
    id: String,
    provider_id: Option<String>,
    model_id: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    reasoning_tokens: i64,
    reasoning_effort: Option<String>,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    duration_ms: Option<i64>,
    time_to_first_token_ms: Option<i64>,
    status: String,
    started_at: Option<i64>,
    session_id: Option<String>,
    error_type: Option<String>,
    error_code: Option<String>,
    error_message: Option<String>,
}

/// 同步 ZCode 使用数据（复用 `sync_all_unlocked` 预取的游标快照）
pub(crate) fn sync_zcode_usage_with_cursors(
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let db_path = get_zcode_usage_db_path();
    sync_zcode_usage_from_path_with_cursors(db, &db_path, cursors)
}

#[cfg(test)]
fn sync_zcode_usage_from_path(
    db: &Database,
    db_path: &Path,
) -> Result<SessionSyncResult, AppError> {
    let cursors = crate::services::session_usage::load_sync_cursors(db)?;
    sync_zcode_usage_from_path_with_cursors(db, db_path, &cursors)
}

fn sync_zcode_usage_from_path_with_cursors(
    db: &Database,
    db_path: &Path,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    if !db_path.exists() {
        return Ok(SessionSyncResult {
            imported: 0,
            skipped: 0,
            files_scanned: 0,
            suspected_duplicates: 0,
            deferred_files: 0,
            errors: vec![],
        });
    }

    let db_path_str = db_path.to_string_lossy().to_string();

    // 检查文件修改时间（含 -wal 侧车文件，原因见模块文档）
    let metadata = fs::metadata(db_path)
        .map_err(|e| AppError::Config(format!("无法读取 ZCode db.sqlite 元数据: {e}")))?;
    let mut file_modified = metadata_modified_nanos(&metadata);

    let wal_path = db_path.with_extension("sqlite-wal");
    if let Ok(wal_meta) = fs::metadata(&wal_path) {
        file_modified = file_modified.max(metadata_modified_nanos(&wal_meta));
    }

    let cursor = cursors.get(&db_path_str);
    let unchanged = cursor.is_some_and(|c| c.last_modified == file_modified);
    let effort_synced = cursor.is_some_and(|c| {
        c.reasoning_effort_synced && c.parser_state.as_deref() == Some(ZCODE_EFFORT_STATE)
    });

    // 旧游标即使文件未变也要补录一次强度。只比较时间是否相同，不比较先后：
    // 系统时间曾被调快时，游标会晚于之后的所有 mtime（#10889）。
    if unchanged && effort_synced {
        return Ok(SessionSyncResult {
            imported: 0,
            skipped: 0,
            files_scanned: 1,
            suspected_duplicates: 0,
            deferred_files: 0,
            errors: vec![],
        });
    }

    // 打开 ZCode 的 SQLite 数据库（只读，并设置 busy_timeout 以配合活跃 WAL 写入）
    let zcode_conn =
        rusqlite::Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| AppError::Database(format!("无法打开 ZCode db.sqlite: {e}")))?;
    zcode_conn
        .busy_timeout(Duration::from_millis(5_000))
        .map_err(|e| AppError::Database(format!("设置 ZCode SQLite busy_timeout 失败: {e}")))?;

    let mut result = SessionSyncResult {
        imported: 0,
        skipped: 0,
        files_scanned: 1,
        suspected_duplicates: 0,
        deferred_files: 0,
        errors: vec![],
    };

    if !model_usage_table_exists(&zcode_conn)? {
        log::debug!("[ZCODE-SYNC] model_usage 表不存在，当前 ZCode 版本没有可导入的用量");
        return Ok(result);
    }

    // 表存在后的任何查询/解码错误都必须上抛；SQLITE_BUSY、损坏库或 schema
    // 漂移不能伪装成“旧版 ZCode 没有用量”。
    let has_running = has_running_model_usage(&zcode_conn)?;
    if has_running {
        result.deferred_files = 1;
    }
    let rows = query_model_usage(&zcode_conn)?;
    drop(zcode_conn);

    if rows.is_empty() && has_running {
        return Ok(result);
    }

    // 单次持锁 + 单层外围事务批量入库，内部每行用 SAVEPOINT 保证细粒度原子性：
    // 一行失败只回滚该行，不连累同批其余记录；未推进游标前不丢后续重试机会。
    let conn = lock_conn!(db.conn);
    let mut tx = conn
        .unchecked_transaction()
        .map_err(|error| AppError::Database(format!("启动 ZCode 批量用量导入事务失败: {error}")))?;

    let mut pricing_cache: HashMap<String, Option<ModelPricing>> = HashMap::new();

    let mut has_error = false;
    let mut backfilled = 0_u32;
    for row in &rows {
        if is_skippable_empty_row(row) {
            result.skipped += 1;
            continue;
        }
        let request_id = format!("{ZCODE_DATA_SOURCE}:{}", row.id);
        // 文件未变时只补存量明细，不能重新导入已汇总清理的请求。
        let backfill_only = unchanged || is_zcode_request_seen(&tx, &request_id)?;
        if backfill_only && (effort_synced || row.reasoning_effort.is_none()) {
            result.skipped += 1;
            continue;
        }

        let sp = tx.savepoint().map_err(|error| {
            AppError::Database(format!("创建 ZCode 用量保存点失败 {}: {error}", row.id))
        })?;
        let outcome = if backfill_only {
            backfill_zcode_effort(&sp, row, &request_id)
        } else {
            insert_zcode_usage_on_conn(&sp, row, &request_id, &mut pricing_cache)
        };
        match outcome {
            Ok(write) => {
                sp.commit().map_err(|error| {
                    AppError::Database(format!("提交 ZCode 用量保存点失败 {}: {error}", row.id))
                })?;
                match write {
                    ZCodeWrite::Inserted => result.imported += 1,
                    ZCodeWrite::Backfilled => backfilled += 1,
                    ZCodeWrite::Skipped => result.skipped += 1,
                }
            }
            Err(e) => {
                drop(sp);
                let msg = format!("ZCode 用量同步失败 {}: {e}", row.id);
                log::warn!("[ZCODE-SYNC] {msg}");
                result.errors.push(msg);
                result.skipped += 1;
                has_error = true;
            }
        }
    }

    // 仅在本轮无错误且没有处于 running 状态的请求时推进游标；
    // 否则保留下次扫描入口，避免进行中的请求在完成后因 mtime 边界被跳过。
    if !has_error && !has_running {
        update_sync_state_on_conn(&tx, &db_path_str, file_modified, 0)?;
        // 上面的游标更新会清空 parser_state，所以每次都要重新写上。
        tx.execute(
            "UPDATE session_log_sync SET parser_state = ?2, reasoning_effort_synced = 1
             WHERE file_path = ?1",
            rusqlite::params![db_path_str, ZCODE_EFFORT_STATE],
        )?;
    }

    tx.commit()
        .map_err(|error| AppError::Database(format!("提交 ZCode 批量用量导入事务失败: {error}")))?;

    // 有新增时由 notify_sync_result 统一通知；仅补录时也要在事务提交后刷新用量页。
    if backfilled > 0 && result.imported == 0 {
        crate::usage_events::notify_log_recorded();
    }
    if result.imported > 0 || backfilled > 0 {
        log::info!(
            "[ZCODE-SYNC] 同步完成: 导入 {} 条, 补录 {} 条, 跳过 {} 条",
            result.imported,
            backfilled,
            result.skipped
        );
    }

    Ok(result)
}

fn is_zcode_request_seen(conn: &rusqlite::Connection, request_id: &str) -> Result<bool, AppError> {
    conn.prepare_cached(ZCODE_DEDUP_EXISTS_SQL)
        .and_then(|mut stmt| {
            stmt.query_row(rusqlite::params![ZCODE_DATA_SOURCE, request_id], |r| {
                r.get(0)
            })
        })
        .map_err(|e| AppError::Database(format!("查询 ZCode 去重台账失败: {e}")))
}

fn record_zcode_dedup(
    conn: &rusqlite::Connection,
    request_id: &str,
    context: &str,
) -> Result<(), AppError> {
    conn.prepare_cached(ZCODE_DEDUP_INSERT_SQL)
        .and_then(|mut stmt| stmt.execute(rusqlite::params![ZCODE_DATA_SOURCE, request_id]))
        .map_err(|e| AppError::Database(format!("{context}: {e}")))?;
    Ok(())
}

fn model_usage_table_exists(conn: &rusqlite::Connection) -> Result<bool, AppError> {
    conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'model_usage'
         )",
        [],
        |row| row.get(0),
    )
    .map_err(|error| AppError::Database(format!("检查 model_usage 表失败: {error}")))
}

fn has_running_model_usage(conn: &rusqlite::Connection) -> Result<bool, AppError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM model_usage WHERE status = 'running')",
        [],
        |row| row.get(0),
    )
    .map_err(|error| AppError::Database(format!("检查 ZCode 进行中请求失败: {error}")))
}

fn model_usage_columns(conn: &rusqlite::Connection) -> Result<HashSet<String>, AppError> {
    let mut stmt = conn
        .prepare("PRAGMA table_info(model_usage)")
        .map_err(|e| AppError::Database(format!("读取 model_usage 列信息失败: {e}")))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| AppError::Database(format!("遍历 model_usage 列信息失败: {e}")))?;
    let mut names = HashSet::new();
    for col in cols {
        names.insert(
            col.map_err(|e| AppError::Database(format!("解码 model_usage 列名失败: {e}")))?,
        );
    }
    Ok(names)
}

/// 查询所有已完成的 model_usage 记录（status != 'running'）
fn query_model_usage(conn: &rusqlite::Connection) -> Result<Vec<ZCodeUsageRow>, AppError> {
    let cols = model_usage_columns(conn)?;
    let error_type_expr = if cols.contains("error_type") {
        "error_type"
    } else {
        "NULL"
    };
    let error_code_expr = if cols.contains("error_code") {
        "error_code"
    } else {
        "NULL"
    };
    let error_message_expr = if cols.contains("error_message") {
        "error_message"
    } else {
        "NULL"
    };
    // ZCode 把请求档位记在 variant；不能把自定义变体或推理 token 数当作强度。
    // 关闭思考的 disabled（旧版 nothink）记成 none，与本地路由一致。
    let effort_expr = if cols.contains("variant") {
        "CASE WHEN lower(trim(variant)) IN ('disabled', 'nothink') THEN 'none'
              WHEN lower(trim(variant)) IN
            ('default', 'off', 'none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max')
         THEN lower(trim(variant)) END"
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT id, provider_id, model_id,
                COALESCE(input_tokens, 0), COALESCE(output_tokens, 0),
                COALESCE(reasoning_tokens, 0),
                COALESCE(cache_read_input_tokens, 0),
                COALESCE(cache_creation_input_tokens, 0),
                duration_ms, time_to_first_token_ms,
                COALESCE(status, 'completed'), started_at, session_id,
                {error_type_expr}, {error_code_expr}, {error_message_expr}, {effort_expr}
         FROM model_usage
         WHERE status IS NULL OR status != 'running'"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| AppError::Database(format!("准备 model_usage 查询失败: {e}")))?;

    let rows = stmt
        .query_map([], |row| {
            Ok(ZCodeUsageRow {
                id: row.get(0)?,
                provider_id: row.get(1)?,
                model_id: row.get(2)?,
                input_tokens: row.get(3)?,
                output_tokens: row.get(4)?,
                reasoning_tokens: row.get(5)?,
                cache_read_tokens: row.get(6)?,
                cache_creation_tokens: row.get(7)?,
                duration_ms: row.get(8)?,
                time_to_first_token_ms: row.get(9)?,
                status: row.get(10)?,
                started_at: row.get(11)?,
                session_id: row.get(12)?,
                error_type: row.get(13)?,
                error_code: row.get(14)?,
                error_message: row.get(15)?,
                reasoning_effort: row.get(16)?,
            })
        })
        .map_err(|e| AppError::Database(format!("查询 model_usage 失败: {e}")))?;

    let mut result = Vec::new();
    for row in rows {
        result.push(row.map_err(|e| AppError::Database(format!("读取 model_usage 行失败: {e}")))?);
    }

    Ok(result)
}

/// 将 status 文本映射为 HTTP 风格的 status_code
fn status_to_code(status: &str) -> i64 {
    match status {
        "completed" => 200,
        "error" => 500,
        "cancelled" => 499,
        // running 已在查询中过滤，兜底按成功处理
        _ => 200,
    }
}

fn clamp_u32(val: i64) -> u32 {
    val.clamp(0, u32::MAX as i64) as u32
}

fn format_error_message(row: &ZCodeUsageRow) -> Option<String> {
    // ZCode 会在最终成功（重试恢复）的记录上保留瞬时限流等 error_type/error_message，
    // 已完成的请求不应被标记为错误消息。
    if row.status == "completed" {
        return None;
    }
    if let Some(msg) = row
        .error_message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(msg.to_string());
    }
    let err_type = row
        .error_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let err_code = row
        .error_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (err_type, err_code) {
        (Some(t), Some(c)) => Some(format!("{t} ({c})")),
        (Some(t), None) => Some(t.to_string()),
        (None, Some(c)) => Some(c.to_string()),
        (None, None) => None,
    }
}

fn is_skippable_empty_row(row: &ZCodeUsageRow) -> bool {
    // 跳过非错误类的全零 token 空记录；失败请求（status = 'error'）即使 token 为 0 也应保留错误信息
    row.status != "error"
        && row.input_tokens == 0
        && row.output_tokens == 0
        && row.reasoning_tokens == 0
        && row.cache_read_tokens == 0
        && row.cache_creation_tokens == 0
}

enum ZCodeWrite {
    Inserted,
    Backfilled,
    Skipped,
}

fn backfill_zcode_effort(
    conn: &rusqlite::Connection,
    row: &ZCodeUsageRow,
    request_id: &str,
) -> Result<ZCodeWrite, AppError> {
    let updated = backfill_reasoning_effort_on_conn(
        conn,
        request_id,
        ZCODE_DATA_SOURCE,
        row.reasoning_effort.as_deref(),
    )?;
    Ok(if updated > 0 {
        ZCodeWrite::Backfilled
    } else {
        ZCodeWrite::Skipped
    })
}

/// 插入单条 ZCode 用量记录到 proxy_request_logs（单行测试入口）
#[cfg(test)]
fn insert_zcode_usage(db: &Database, row: &ZCodeUsageRow) -> Result<bool, AppError> {
    if is_skippable_empty_row(row) {
        return Ok(false);
    }

    let conn = lock_conn!(db.conn);
    let tx = conn
        .unchecked_transaction()
        .map_err(|error| AppError::Database(format!("启动 ZCode 用量导入事务失败: {error}")))?;
    let request_id = format!("{ZCODE_DATA_SOURCE}:{}", row.id);
    if is_zcode_request_seen(&tx, &request_id)? {
        return Ok(false);
    }
    let mut pricing_cache = HashMap::new();
    let write = insert_zcode_usage_on_conn(&tx, row, &request_id, &mut pricing_cache)?;
    tx.commit()
        .map_err(|error| AppError::Database(format!("提交 ZCode 用量导入事务失败: {error}")))?;
    Ok(matches!(write, ZCodeWrite::Inserted))
}

fn insert_zcode_usage_on_conn(
    conn: &rusqlite::Connection,
    row: &ZCodeUsageRow,
    request_id: &str,
    pricing_cache: &mut HashMap<String, Option<ModelPricing>>,
) -> Result<ZCodeWrite, AppError> {
    let model_id = row
        .model_id
        .clone()
        .unwrap_or_else(|| "unknown".to_string());

    // created_at：ZCode 的 started_at 是毫秒级时间戳，转成秒
    let created_at = row
        .started_at
        .filter(|t| *t > 0)
        .map(|t| t / 1000)
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        });

    // ZCode 的 input_tokens 是总输入：普通输入 + 缓存写入 + 缓存命中都算在内，
    // cache_read / cache_creation 只是它的拆分（ZCode docs/design/v2/model/token-usage.md）。
    // cc-switch 账本是 Anthropic 语义（input = 未命中缓存的新增输入，缓存读写单列），
    // 所以两部分都要从 input 里扣掉，否则总量和费用会把缓存读写再算一遍。
    let fresh_input_tokens =
        (row.input_tokens - row.cache_read_tokens - row.cache_creation_tokens).max(0);

    // 去重必须同时查 session_usage_dedup 台账：proxy_request_logs 里 30 天前
    // 的明细会被 rollup_and_prune 删掉，只查它的话旧行会被重新导入并再次
    // 滚入日汇总，历史总量无限膨胀。台账在清理时保留，参见 Pi 导入器。
    // 只用 request_id 精确判重：model_usage.id 唯一，不走指纹去重——
    // created_at 是秒级精度，同一秒内完成、token 完全相同的两次调用
    // （典型：并行 subagent）会被误判为重复，导致真实记录被永久跳过。
    // 调用方已用 `is_zcode_request_seen` 过滤已记账行；此处补齐存量明细缺失的台账记录。
    if proxy_request_id_exists(conn, request_id)? {
        let write = backfill_zcode_effort(conn, row, request_id)?;
        record_zcode_dedup(conn, request_id, "补写 ZCode 用量去重账本失败")?;
        return Ok(write);
    }

    // ZCode 不提供费用，使用 cc-switch 自带的模型定价计算
    let usage = TokenUsage {
        input_tokens: clamp_u32(fresh_input_tokens),
        // reasoning_tokens 是 output 的子集（ZCode 归一化里
        // outputTokenDetails.reasoningTokens），已含在 output_tokens 内：
        // 真实库中 provider_total = input + output 恒成立，叠加会把 output
        // 和按输出计价的费用虚高约四成
        output_tokens: clamp_u32(row.output_tokens),
        cache_read_tokens: clamp_u32(row.cache_read_tokens),
        cache_creation_tokens: clamp_u32(row.cache_creation_tokens),
        cache_creation_1h_tokens: 0,
        model: Some(model_id.clone()),
        message_id: None,
    };

    if !pricing_cache.contains_key(&model_id) {
        pricing_cache.insert(model_id.clone(), find_model_pricing(conn, &model_id));
    }
    let pricing = pricing_cache.get(&model_id).and_then(|p| p.as_ref());
    let [input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost] =
        cost_columns("zcode", &usage, pricing, Decimal::ONE);

    let provider_id = row
        .provider_id
        .clone()
        .unwrap_or_else(|| "_zcode_session".to_string());

    let status_code = status_to_code(&row.status);
    let error_message = format_error_message(row);

    let inserted_rows = conn
        .prepare_cached(
            "INSERT OR IGNORE INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_token_semantics,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, first_token_ms, duration_ms, status_code, error_message, session_id,
                provider_type, is_streaming, cost_multiplier, created_at, data_source, reasoning_effort
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27)",
        )
        .and_then(|mut stmt| {
            stmt.execute(rusqlite::params![
                request_id,
                provider_id,
                "zcode",              // app_type
                model_id,
                model_id,             // request_model = model
                fresh_input_tokens,
                row.output_tokens,
                row.cache_read_tokens,
                row.cache_creation_tokens,
                INPUT_TOKEN_SEMANTICS_FRESH,
                input_cost,
                output_cost,
                cache_read_cost,
                cache_creation_cost,
                total_cost,
                row.duration_ms.unwrap_or(0),
                row.time_to_first_token_ms,
                row.duration_ms,
                status_code,
                error_message,
                row.session_id,
                Some(ZCODE_DATA_SOURCE),// provider_type
                1i64,                   // is_streaming
                "1.0",                  // cost_multiplier
                created_at,
                ZCODE_DATA_SOURCE,      // data_source
                row.reasoning_effort,
            ])
        })
        .map_err(|e| AppError::Database(format!("插入 ZCode 会话日志失败: {e}")))?;

    // 同步记账到去重台账：proxy_request_logs 里 30 天前的明细会被清理，
    // 台账不清理，保证旧行不会被再次导入并重复滚入日汇总。
    record_zcode_dedup(conn, request_id, "写入 ZCode 用量去重账本失败")?;
    if inserted_rows > 0 {
        Database::apply_session_peak_pricing(conn, request_id, &model_id, None, Some(created_at))?;
        Ok(ZCodeWrite::Inserted)
    } else {
        Ok(ZCodeWrite::Skipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session_usage::load_sync_cursors;

    fn sample_row(id: &str) -> ZCodeUsageRow {
        ZCodeUsageRow {
            id: id.to_string(),
            provider_id: Some("bigmodel".to_string()),
            model_id: Some("GLM-5.2".to_string()),
            input_tokens: 1_000,
            output_tokens: 100,
            reasoning_tokens: 0,
            reasoning_effort: None,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            duration_ms: Some(1_200),
            time_to_first_token_ms: Some(300),
            status: "completed".to_string(),
            started_at: Some(1_700_000_000_000),
            session_id: Some("s1".to_string()),
            error_type: None,
            error_code: None,
            error_message: None,
        }
    }

    #[test]
    fn test_status_to_code_mapping() {
        assert_eq!(status_to_code("completed"), 200);
        assert_eq!(status_to_code("error"), 500);
        assert_eq!(status_to_code("cancelled"), 499);
        // unknown / running (filtered upstream) fall back to 200
        assert_eq!(status_to_code("running"), 200);
        assert_eq!(status_to_code("something_else"), 200);
    }

    #[test]
    fn test_query_model_usage_skips_running() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE model_usage (
                id TEXT, provider_id TEXT, model_id TEXT,
                input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER,
                cache_read_input_tokens INTEGER, cache_creation_input_tokens INTEGER,
                duration_ms INTEGER, time_to_first_token_ms INTEGER,
                status TEXT, started_at INTEGER, session_id TEXT
             );
             INSERT INTO model_usage VALUES
                ('done', 'bigmodel', 'GLM-5.2', 1000, 200, 50, 300, 0, 1200, 300, 'completed', 1700000000000, 's1'),
                ('wip',  'bigmodel', 'GLM-5.2', 500, 0, 0, 0, 0, NULL, NULL, 'running', 1700000001000, 's1');",
        )
        .unwrap();

        let rows = query_model_usage(&conn).unwrap();
        // running 行被过滤，只剩 completed
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "done");
        assert_eq!(rows[0].input_tokens, 1000);
        assert_eq!(rows[0].reasoning_tokens, 50);
        assert_eq!(rows[0].reasoning_effort, None); // 旧版没有 variant，不能从用量猜档位
        assert_eq!(rows[0].cache_read_tokens, 300);
    }

    #[test]
    fn missing_usage_table_is_distinct_from_broken_schema() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        assert!(!model_usage_table_exists(&conn).unwrap());

        conn.execute("CREATE TABLE model_usage (id TEXT)", [])
            .unwrap();
        assert!(model_usage_table_exists(&conn).unwrap());
        assert!(
            query_model_usage(&conn).is_err(),
            "an existing but incompatible table must surface a schema error"
        );
    }

    #[test]
    fn existing_proxy_row_backfills_missing_dedup_ledger() -> Result<(), AppError> {
        let db = crate::database::Database::memory()?;
        let row = sample_row("backfill");
        assert!(insert_zcode_usage(&db, &row)?);

        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "DELETE FROM session_usage_dedup
                 WHERE data_source = 'zcode_session' AND request_id = 'zcode_session:backfill'",
                [],
            )?;
        }

        assert!(!insert_zcode_usage(&db, &row)?);
        let ledger_rows: i64 = {
            let conn = crate::database::lock_conn!(db.conn);
            conn.query_row(
                "SELECT COUNT(*) FROM session_usage_dedup
                 WHERE data_source = 'zcode_session' AND request_id = 'zcode_session:backfill'",
                [],
                |result| result.get(0),
            )?
        };
        assert_eq!(ledger_rows, 1);
        Ok(())
    }

    #[test]
    fn ledger_failure_rolls_back_proxy_detail() -> Result<(), AppError> {
        let db = crate::database::Database::memory()?;
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute_batch(
                "CREATE TRIGGER reject_zcode_dedup
                 BEFORE INSERT ON session_usage_dedup
                 WHEN NEW.data_source = 'zcode_session'
                 BEGIN
                     SELECT RAISE(ABORT, 'forced ledger failure');
                 END;",
            )?;
        }

        let row = sample_row("atomic");
        assert!(insert_zcode_usage(&db, &row).is_err());

        let detail_rows: i64 = {
            let conn = crate::database::lock_conn!(db.conn);
            conn.query_row(
                "SELECT COUNT(*) FROM proxy_request_logs
                 WHERE request_id = 'zcode_session:atomic'",
                [],
                |result| result.get(0),
            )?
        };
        assert_eq!(detail_rows, 0, "detail insert must roll back with ledger");
        Ok(())
    }

    /// 回归测试（维护者审查 P1）：明细清理后，台账必须挡住旧行的重复导入，
    /// 否则每次同步+清理循环都会把同一行再滚入日汇总一次，历史无限膨胀。
    #[test]
    fn old_rows_survive_prune_and_resync_without_reimport() -> Result<(), AppError> {
        let source = rusqlite::Connection::open_in_memory()?;
        source.execute_batch(
            "CREATE TABLE model_usage (
                id TEXT, provider_id TEXT, model_id TEXT,
                input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER,
                cache_read_input_tokens INTEGER, cache_creation_input_tokens INTEGER,
                duration_ms INTEGER, time_to_first_token_ms INTEGER,
                status TEXT, started_at INTEGER, session_id TEXT
             );
             INSERT INTO model_usage VALUES
                ('old', 'bigmodel', 'GLM-5.2', 1000, 100, 0, 0, 0, NULL, NULL, 'completed', 1700000000000, 's1');",
        )?;

        let db = crate::database::Database::memory()?;
        let row = query_model_usage(&source)?.remove(0);

        // 第一轮：导入 + 清理（旧行进入日汇总、明细被删）
        assert!(insert_zcode_usage(&db, &row)?);
        assert_eq!(db.rollup_and_prune(30)?, 1);
        {
            let conn = crate::database::lock_conn!(db.conn);
            let details: i64 =
                conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))?;
            assert_eq!(details, 0, "40 天前的明细应被清理");
        }

        // 第二轮：源行还在（ZCode 侧保留全量），台账必须拒绝重复导入
        let row_again = query_model_usage(&source)?.remove(0);
        assert!(!insert_zcode_usage(&db, &row_again)?);
        assert_eq!(db.rollup_and_prune(30)?, 0);

        // 日汇总仍是一份的量，没有翻倍
        let rolled: i64 = {
            let conn = crate::database::lock_conn!(db.conn);
            conn.query_row(
                "SELECT COALESCE(SUM(input_tokens + output_tokens), 0) FROM usage_daily_rollups",
                [],
                |r| r.get(0),
            )?
        };
        assert_eq!(rolled, 1100, "日汇总不应被重复累计");
        Ok(())
    }

    #[test]
    fn insert_persists_fresh_semantics_and_duration_ms() -> Result<(), AppError> {
        use crate::services::sql_helpers::{fresh_input_sql, real_total_tokens_sql};

        let db = crate::database::Database::memory()?;
        let mut row = sample_row("fresh-sem");
        row.input_tokens = 1_000;
        row.output_tokens = 200;
        row.cache_read_tokens = 300;
        row.duration_ms = Some(1_200);
        assert!(insert_zcode_usage(&db, &row)?);

        let conn = crate::database::lock_conn!(db.conn);
        let fresh_sql = fresh_input_sql("");
        let total_sql = real_total_tokens_sql("");
        let query = format!(
            "SELECT input_tokens, cache_read_tokens, input_token_semantics, duration_ms, {fresh_sql}, {total_sql}
             FROM proxy_request_logs WHERE request_id = 'zcode_session:fresh-sem'"
        );
        let (inp, cr, sem, dur, fresh, total): (i64, i64, i64, Option<i64>, i64, i64) = conn
            .query_row(&query, [], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
        assert_eq!(inp, 700);
        assert_eq!(cr, 300);
        assert_eq!(sem, INPUT_TOKEN_SEMANTICS_FRESH);
        assert_eq!(dur, Some(1_200));
        assert_eq!(fresh, 700);
        assert_eq!(total, 1_200);
        Ok(())
    }

    #[test]
    fn cache_write_is_split_out_of_total_input() -> Result<(), AppError> {
        use crate::services::sql_helpers::real_total_tokens_sql;

        let db = crate::database::Database::memory()?;
        let mut row = sample_row("cache-write");
        // 总输入 1000 = 普通 500 + 缓存写入 200 + 缓存命中 300
        row.input_tokens = 1_000;
        row.output_tokens = 100;
        row.cache_read_tokens = 300;
        row.cache_creation_tokens = 200;
        assert!(insert_zcode_usage(&db, &row)?);

        let conn = crate::database::lock_conn!(db.conn);
        let total_sql = real_total_tokens_sql("");
        let (inp, cw, total): (i64, i64, i64) = conn.query_row(
            &format!(
                "SELECT input_tokens, cache_creation_tokens, {total_sql}
                 FROM proxy_request_logs WHERE request_id = 'zcode_session:cache-write'"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(inp, 500);
        assert_eq!(cw, 200);
        assert_eq!(total, 1_100, "cache write must not be counted twice");
        Ok(())
    }

    #[test]
    fn error_row_with_zero_tokens_is_imported_with_error_message() -> Result<(), AppError> {
        let db = crate::database::Database::memory()?;
        let mut row = sample_row("err-zero");
        row.input_tokens = 0;
        row.output_tokens = 0;
        row.status = "error".to_string();
        row.error_type = Some("server_error".to_string());
        row.error_message = Some("[500][操作失败]".to_string());

        assert!(insert_zcode_usage(&db, &row)?);

        let conn = crate::database::lock_conn!(db.conn);
        let (status_code, err_msg): (i64, Option<String>) = conn.query_row(
            "SELECT status_code, error_message FROM proxy_request_logs
             WHERE request_id = 'zcode_session:err-zero'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(status_code, 500);
        assert_eq!(err_msg.as_deref(), Some("[500][操作失败]"));
        Ok(())
    }

    #[test]
    fn completed_row_with_retry_error_clears_error_message() -> Result<(), AppError> {
        let db = crate::database::Database::memory()?;
        let mut row = sample_row("completed-retry");
        row.status = "completed".to_string();
        row.error_type = Some("rate_limited".to_string());
        row.error_message = Some("[1302][您的账户已达到速率限制]".to_string());

        assert!(insert_zcode_usage(&db, &row)?);

        let conn = crate::database::lock_conn!(db.conn);
        let (status_code, err_msg): (i64, Option<String>) = conn.query_row(
            "SELECT status_code, error_message FROM proxy_request_logs
             WHERE request_id = 'zcode_session:completed-retry'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(status_code, 200);
        assert!(err_msg.is_none());
        Ok(())
    }

    #[test]
    fn running_rows_defer_sync_cursor_and_import_on_completion() -> Result<(), AppError> {
        let dir = tempfile::tempdir().map_err(|e| AppError::Config(e.to_string()))?;
        let db_path = dir.path().join("db.sqlite");
        {
            let source = rusqlite::Connection::open(&db_path)?;
            source.execute_batch(
                "CREATE TABLE model_usage (
                    id TEXT, provider_id TEXT, model_id TEXT,
                    input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER,
                    cache_read_input_tokens INTEGER, cache_creation_input_tokens INTEGER,
                    duration_ms INTEGER, time_to_first_token_ms INTEGER,
                    status TEXT, started_at INTEGER, session_id TEXT,
                    error_type TEXT, error_code TEXT, error_message TEXT
                 );
                 INSERT INTO model_usage VALUES
                    ('r1', 'bigmodel', 'GLM-5.3', 1000, 100, 0, 200, 0, 1500, 400, 'running', 1700000000000, 's1', NULL, NULL, NULL);",
            )?;
        }
        let initial_mtime = fs::metadata(&db_path)
            .map_err(|e| AppError::Config(e.to_string()))?
            .modified()
            .map_err(|e| AppError::Config(e.to_string()))?;

        let db = crate::database::Database::memory()?;
        let first = sync_zcode_usage_from_path(&db, &db_path)?;
        assert_eq!(first.imported, 0);
        assert_eq!(first.deferred_files, 1);

        let path_key = db_path.to_string_lossy().to_string();
        assert!(!load_sync_cursors(&db)?.contains_key(&path_key));

        {
            let source = rusqlite::Connection::open(&db_path)?;
            source.execute(
                "UPDATE model_usage SET status = 'completed' WHERE id = 'r1'",
                [],
            )?;
        }
        // Even if the file mtime stays identical to the first pass, the deferred
        // file must still be re-scanned and imported once running finishes.
        let file_handle = fs::OpenOptions::new()
            .write(true)
            .open(&db_path)
            .map_err(|e| AppError::Config(e.to_string()))?;
        file_handle
            .set_modified(initial_mtime)
            .map_err(|e| AppError::Config(e.to_string()))?;

        let second = sync_zcode_usage_from_path(&db, &db_path)?;
        assert_eq!(second.imported, 1);
        assert_eq!(second.deferred_files, 0);
        assert!(load_sync_cursors(&db)?.contains_key(&path_key));
        Ok(())
    }

    #[test]
    fn uppercase_glm_model_matches_pricing_and_computes_cost() -> Result<(), AppError> {
        let db = crate::database::Database::memory()?;
        let mut row = sample_row("glm53-cost");
        row.model_id = Some("GLM-5.3".to_string());
        row.input_tokens = 1_500_000;
        row.cache_read_tokens = 500_000;
        row.output_tokens = 100_000;

        assert!(insert_zcode_usage(&db, &row)?);

        let conn = crate::database::lock_conn!(db.conn);
        let (input_cost, cache_read_cost, output_cost, total_cost): (
            String,
            String,
            String,
            String,
        ) = conn.query_row(
            "SELECT input_cost_usd, cache_read_cost_usd, output_cost_usd, total_cost_usd
                 FROM proxy_request_logs WHERE request_id = 'zcode_session:glm53-cost'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        assert_eq!(input_cost.parse::<Decimal>().unwrap(), Decimal::new(14, 1));
        assert_eq!(
            cache_read_cost.parse::<Decimal>().unwrap(),
            Decimal::new(13, 2)
        );
        assert_eq!(output_cost.parse::<Decimal>().unwrap(), Decimal::new(44, 2));
        assert_eq!(total_cost.parse::<Decimal>().unwrap(), Decimal::new(197, 2));
        Ok(())
    }

    fn create_zcode_source_db(
        rows_values_sql: &str,
    ) -> Result<(tempfile::TempDir, std::path::PathBuf), AppError> {
        let dir = tempfile::tempdir().map_err(|e| AppError::Config(e.to_string()))?;
        let db_path = dir.path().join("db.sqlite");
        let source = rusqlite::Connection::open(&db_path)?;
        source.execute_batch(&format!(
            "CREATE TABLE model_usage (
                id TEXT, provider_id TEXT, model_id TEXT,
                input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER,
                cache_read_input_tokens INTEGER, cache_creation_input_tokens INTEGER,
                duration_ms INTEGER, time_to_first_token_ms INTEGER,
                status TEXT, started_at INTEGER, session_id TEXT
             );
             INSERT INTO model_usage VALUES {rows_values_sql};"
        ))?;
        Ok((dir, db_path))
    }

    #[test]
    fn reads_only_explicit_effort_variants() -> Result<(), AppError> {
        let (_dir, path) = create_zcode_source_db(
            "('v', 'p', 'm', 100, 20, 10, 0, 0, 100, 50, 'completed', 1700000000000, 's1')",
        )?;
        let source = rusqlite::Connection::open(path)?;
        source.execute("ALTER TABLE model_usage ADD COLUMN variant TEXT", [])?;
        for (variant, expected) in [
            (Some(" HIGH "), Some("high")),
            (Some("none"), Some("none")),
            (Some("Disabled"), Some("none")),
            (Some("nothink"), Some("none")),
            (Some("enabled"), None),
            (Some("fast"), None),
            (Some(" "), None),
            (None, None),
        ] {
            source.execute("UPDATE model_usage SET variant = ?1", [variant])?;
            let rows = query_model_usage(&source)?;
            assert_eq!(rows[0].reasoning_effort.as_deref(), expected);
        }
        Ok(())
    }

    #[test]
    fn sync_backfills_effort_once_without_reimporting_or_overwriting() -> Result<(), AppError> {
        let (_dir, path) = create_zcode_source_db(
            "('kept', 'p', 'm', 100, 20, 0, 0, 0, 100, 50, 'completed', 1700000000000, 's1'),
             ('known', 'p', 'm', 100, 20, 0, 0, 0, 100, 50, 'completed', 1700000001000, 's1'),
             ('pruned', 'p', 'm', 100, 20, 0, 0, 0, 100, 50, 'completed', 1700000002000, 's1')",
        )?;
        rusqlite::Connection::open(&path)?.execute_batch(
            "ALTER TABLE model_usage ADD COLUMN variant TEXT;
             UPDATE model_usage SET variant = 'xhigh';",
        )?;
        let db = Database::memory()?;
        let kept = "zcode_session:kept";
        assert_eq!(sync_zcode_usage_from_path(&db, &path)?.imported, 3);
        let before = db.get_request_detail(kept)?.unwrap();
        assert_eq!(before.reasoning_effort.as_deref(), Some("xhigh"));

        // 模拟升级前的游标和历史明细：源文件未变，去重台账仍包含已清理的请求。
        {
            let conn = lock_conn!(db.conn);
            conn.execute_batch(
                "UPDATE proxy_request_logs SET reasoning_effort = NULL;
                 UPDATE proxy_request_logs SET reasoning_effort = 'low' WHERE request_id = 'zcode_session:known';
                 DELETE FROM proxy_request_logs WHERE request_id = 'zcode_session:pruned';
                 UPDATE session_log_sync SET reasoning_effort_synced = 0;",
            )?;
        }
        let old_cursors = load_sync_cursors(&db)?;
        crate::usage_events::take_test_notify_count();
        let result = sync_zcode_usage_from_path_with_cursors(&db, &path, &old_cursors)?;
        assert!(result.errors.is_empty());
        assert_eq!(result.imported, 0);
        assert_eq!(result.skipped, 2);
        assert_eq!(crate::usage_events::take_test_notify_count(), 1);
        let after = db.get_request_detail(kept)?.unwrap();
        assert_eq!(after.reasoning_effort.as_deref(), Some("xhigh"));
        assert_eq!(after.output_tokens, before.output_tokens);
        assert_eq!(after.total_cost_usd, before.total_cost_usd);
        let known = db.get_request_detail("zcode_session:known")?.unwrap();
        assert_eq!(known.reasoning_effort.as_deref(), Some("low"));
        assert!(db.get_request_detail("zcode_session:pruned")?.is_none());
        let key = path.to_string_lossy().to_string();
        assert!(load_sync_cursors(&db)?[&key].reasoning_effort_synced);
        assert_eq!(sync_zcode_usage_from_path(&db, &path)?.skipped, 0);

        // 用旧游标强制重跑补录，UPDATE 未命中时不应发出刷新通知。
        let replay = sync_zcode_usage_from_path_with_cursors(&db, &path, &old_cursors)?;
        assert!(replay.errors.is_empty());
        assert_eq!(replay.skipped, 3);
        assert_eq!(crate::usage_events::take_test_notify_count(), 0);
        Ok(())
    }

    /// v4.0.64 已经补录过、但还不认 disabled 的库，升级后要再补一次，之后不再重复。
    #[test]
    fn disabled_thinking_is_backfilled_after_the_v4_0_64_pass() -> Result<(), AppError> {
        let (_dir, path) = create_zcode_source_db(
            "('off', 'p', 'm', 100, 20, 0, 0, 0, 100, 50, 'completed', 1700000000000, 's1')",
        )?;
        let source = rusqlite::Connection::open(&path)?;
        source.execute_batch(
            "ALTER TABLE model_usage ADD COLUMN variant TEXT;
             UPDATE model_usage SET variant = 'disabled';",
        )?;
        let db = Database::memory()?;
        assert_eq!(sync_zcode_usage_from_path(&db, &path)?.imported, 1);
        lock_conn!(db.conn).execute_batch(
            "UPDATE proxy_request_logs SET reasoning_effort = NULL;
             UPDATE session_log_sync SET parser_state = NULL, reasoning_effort_synced = 1;",
        )?;

        assert_eq!(sync_zcode_usage_from_path(&db, &path)?.imported, 0);
        let effort = |id: &str| -> Result<Option<String>, AppError> {
            Ok(db.get_request_detail(id)?.unwrap().reasoning_effort)
        };
        assert_eq!(effort("zcode_session:off")?.as_deref(), Some("none"));

        // 有新请求时游标会推进，补录标记要留着，下一轮才会直接跳过。
        source.execute_batch(
            "INSERT INTO model_usage SELECT * FROM model_usage;
             UPDATE model_usage SET id = 'new' WHERE rowid = 2;",
        )?;
        lock_conn!(db.conn).execute("UPDATE session_log_sync SET last_modified = 0", [])?;
        assert_eq!(sync_zcode_usage_from_path(&db, &path)?.imported, 1);
        let key = path.to_string_lossy().to_string();
        let cursor = load_sync_cursors(&db)?.remove(&key).unwrap();
        assert!(cursor.reasoning_effort_synced);
        assert_eq!(cursor.parser_state.as_deref(), Some(ZCODE_EFFORT_STATE));
        assert_eq!(sync_zcode_usage_from_path(&db, &path)?.skipped, 0);
        Ok(())
    }

    #[test]
    fn mixed_import_and_backfill_use_one_sync_notification() -> Result<(), AppError> {
        let (_dir, path) = create_zcode_source_db(
            "('old', 'p', 'm', 100, 20, 0, 0, 0, 100, 50, 'completed', 1700000000000, 's1'),
             ('new', 'p', 'm', 100, 20, 0, 0, 0, 100, 50, 'completed', 1700000001000, 's1')",
        )?;
        rusqlite::Connection::open(&path)?.execute_batch(
            "ALTER TABLE model_usage ADD COLUMN variant TEXT;
             UPDATE model_usage SET variant = 'high';",
        )?;
        let db = Database::memory()?;
        assert!(insert_zcode_usage(&db, &sample_row("old"))?);
        crate::usage_events::take_test_notify_count();
        let result = sync_zcode_usage_from_path(&db, &path)?;
        assert!(result.errors.is_empty());
        assert_eq!(result.imported, 1);
        let old = db.get_request_detail("zcode_session:old")?.unwrap();
        assert_eq!(old.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(crate::usage_events::take_test_notify_count(), 0);
        crate::services::session_usage::notify_sync_result(&result);
        assert_eq!(crate::usage_events::take_test_notify_count(), 1);
        Ok(())
    }

    #[test]
    fn batch_sync_reuses_provided_cursors_and_skips_unchanged_file() -> Result<(), AppError> {
        use crate::services::session_usage::SyncCursor;

        let (_dir, db_path) = create_zcode_source_db(
            "('c1', 'bigmodel', 'GLM-5.3', 1000, 100, 0, 200, 0, 1500, 400, 'completed', 1700000000000, 's1')",
        )?;
        let meta = fs::metadata(&db_path).map_err(|e| AppError::Config(e.to_string()))?;
        let mut cursors = SyncCursors::new();
        cursors.insert(
            db_path.to_string_lossy().to_string(),
            SyncCursor {
                last_modified: metadata_modified_nanos(&meta),
                parser_state: Some(ZCODE_EFFORT_STATE.to_string()),
                reasoning_effort_synced: true,
                ..Default::default()
            },
        );

        let db = crate::database::Database::memory()?;
        let res = sync_zcode_usage_from_path_with_cursors(&db, &db_path, &cursors)?;
        assert_eq!(res.imported, 0);
        assert_eq!(res.files_scanned, 1);

        let conn = crate::database::lock_conn!(db.conn);
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))?;
        assert_eq!(
            count, 0,
            "provided cursor must short-circuit without querying db"
        );
        Ok(())
    }

    #[test]
    fn batch_sync_recovers_after_clock_was_set_ahead() -> Result<(), AppError> {
        // Same failure as OpenCode in #10889: the clock ran ahead while ZCode
        // wrote, so the file cursor is later than every mtime after the fix.
        let (_dir, db_path) = create_zcode_source_db(
            "('before', 'bigmodel', 'GLM-5.3', 1000, 100, 0, 200, 0, 1500, 400, 'completed', 1700000000000, 's1')",
        )?;
        let set_mtime = |time: SystemTime| {
            fs::File::options()
                .write(true)
                .open(&db_path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        let now = SystemTime::now();
        let db = crate::database::Database::memory()?;

        set_mtime(now + Duration::from_secs(12 * 24 * 3600));
        assert_eq!(sync_zcode_usage_from_path(&db, &db_path)?.imported, 1);

        rusqlite::Connection::open(&db_path)?.execute(
            "INSERT INTO model_usage
             SELECT 'after', provider_id, model_id, input_tokens, output_tokens, reasoning_tokens,
                    cache_read_input_tokens, cache_creation_input_tokens, duration_ms,
                    time_to_first_token_ms, status, started_at + 60000, session_id
             FROM model_usage WHERE id = 'before'",
            [],
        )?;
        set_mtime(now);
        let result = sync_zcode_usage_from_path(&db, &db_path)?;
        assert!(result.errors.is_empty());
        assert_eq!(result.imported, 1);
        assert_eq!(sync_zcode_usage_from_path(&db, &db_path)?.imported, 0);
        Ok(())
    }

    #[test]
    fn batch_sync_isolates_single_row_failure_with_savepoint() -> Result<(), AppError> {
        let (_dir, db_path) = create_zcode_source_db(
            "('good1', 'bigmodel', 'GLM-5.3', 1000, 100, 0, 200, 0, 1500, 400, 'completed', 1700000000000, 's1'),
             ('bad1',  'bigmodel', 'GLM-5.3', 1200, 150, 0, 300, 0, 1800, 500, 'completed', 1700000001000, 's1'),
             ('good2', 'bigmodel', 'GLM-5.3', 1400, 180, 0, 250, 0, 1900, 450, 'completed', 1700000002000, 's1')",
        )?;

        let db = crate::database::Database::memory()?;
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute_batch(
                "CREATE TRIGGER reject_bad_zcode_dedup
                 BEFORE INSERT ON session_usage_dedup
                 WHEN NEW.request_id = 'zcode_session:bad1'
                 BEGIN
                     SELECT RAISE(ABORT, 'forced single row dedup failure');
                 END;",
            )?;
        }

        let res = sync_zcode_usage_from_path(&db, &db_path)?;
        assert_eq!(res.imported, 2);
        assert_eq!(res.skipped, 1);
        assert_eq!(res.errors.len(), 1);

        let path_key = db_path.to_string_lossy().to_string();
        assert!(
            !load_sync_cursors(&db)?.contains_key(&path_key),
            "cursor must not advance when any row in batch failed"
        );

        let conn = crate::database::lock_conn!(db.conn);
        let good_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id IN ('zcode_session:good1', 'zcode_session:good2')",
            [],
            |r| r.get(0),
        )?;
        let bad_detail_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = 'zcode_session:bad1'",
            [],
            |r| r.get(0),
        )?;
        let bad_dedup_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id = 'zcode_session:bad1'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            good_count, 2,
            "preceding and subsequent valid rows must commit despite sibling failure"
        );
        assert_eq!(
            bad_detail_count, 0,
            "failing row must roll back from proxy_request_logs"
        );
        assert_eq!(
            bad_dedup_count, 0,
            "failing row must roll back from session_usage_dedup"
        );
        Ok(())
    }

    #[test]
    fn batch_sync_imports_multiple_rows_and_skips_duplicates_on_rescan() -> Result<(), AppError> {
        let (_dir, db_path) = create_zcode_source_db(
            "('m1', 'bigmodel', 'GLM-5.3', 1000, 100, 0, 200, 0, 1500, 400, 'completed', 1700000000000, 's1'),
             ('m2', 'bigmodel', 'GLM-5.3', 2000, 200, 0, 400, 0, 1600, 450, 'completed', 1700000001000, 's1'),
             ('empty', 'bigmodel', 'GLM-5.3', 0, 0, 0, 0, 0, NULL, NULL, 'cancelled', 1700000002000, 's1')",
        )?;

        let db = crate::database::Database::memory()?;
        let first = sync_zcode_usage_from_path(&db, &db_path)?;
        assert_eq!(first.imported, 2);
        assert_eq!(first.skipped, 1);
        assert!(first.errors.is_empty());

        let path_key = db_path.to_string_lossy().to_string();
        assert!(load_sync_cursors(&db)?.contains_key(&path_key));

        // Reset cursor to force a full rescan of already-imported rows
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute("DELETE FROM session_log_sync", [])?;
        }
        let second = sync_zcode_usage_from_path(&db, &db_path)?;
        assert_eq!(second.imported, 0);
        assert_eq!(second.skipped, 3);
        assert!(second.errors.is_empty());
        Ok(())
    }
}
