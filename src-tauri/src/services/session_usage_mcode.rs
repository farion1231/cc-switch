//! Import MCode's committed token-usage projection without modifying its database.
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH;
use crate::services::{
    session_usage::{cost_columns, SessionSyncResult},
    usage_stats::find_model_pricing,
};
use crate::session_manager::providers::mcode;
use rusqlite::{params, OptionalExtension};
use rust_decimal::Decimal;
use std::collections::HashMap;

pub fn sync_mcode_usage(db: &Database) -> Result<SessionSyncResult, AppError> {
    if !mcode::database_path().exists() {
        return Ok(SessionSyncResult::default());
    }
    let source = mcode::open_database()?;
    let key = format!("mcode:{}", mcode::database_path().display());
    let mut result = sync_from_database(db, &source, &key)?;
    // 顾问（advisor）的用量不在 local_runtime_token_usage 里，单独从消息行补一遍
    let advisor_key = format!("mcode-advisor:{}", mcode::database_path().display());
    let advisor = sync_advisor_from_database(db, &source, &advisor_key)?;
    result.imported += advisor.imported;
    result.skipped += advisor.skipped;
    result.errors.extend(advisor.errors);
    Ok(result)
}

fn sync_from_database(
    db: &Database,
    source: &rusqlite::Connection,
    key: &str,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    let mut cursor = tx.query_row(
        "SELECT COALESCE(MAX(last_line_offset), 0) FROM session_log_sync WHERE file_path = ?1",
        [&key],
        |row| row.get::<_, i64>(0),
    )?;
    let mut query = source.prepare(
        "SELECT id, session_id, model, ts, input_tokens,
                output_tokens, reasoning_tokens, cache_read_tokens, cache_write_tokens, cost_usd
         FROM local_runtime_token_usage WHERE id > ?1 ORDER BY id",
    )?;
    let mut history = HistoryModels::prepare(source);
    let mut rows = query.query([cursor])?;
    result.files_scanned = 1;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let session_id: String = row.get(1)?;
        let ts: i64 = row.get(3)?;
        let native_model: Option<String> = row.get(2)?;
        let model = match native_model.as_deref() {
            Some(native) => native
                .split_once('/')
                .map_or(native, |(_, model)| model)
                .to_string(),
            None => history
                .lookup(&session_id, ts)
                .unwrap_or_else(|| "unknown".into()),
        };
        let model = model.as_str();
        let usage = TokenUsage {
            input_tokens: row.get(4)?,
            output_tokens: row.get::<_, u32>(5)?.saturating_add(row.get(6)?),
            cache_read_tokens: row.get(7)?,
            cache_creation_tokens: row.get(8)?,
            cache_creation_1h_tokens: 0,
            model: Some(model.into()),
            message_id: None,
        };
        let native_cost: Option<f64> = row.get(9)?;
        // MCode 对所有本地解析的模型都把模型价目写死为 0（LocalModelResolver
        // 构造的 model.cost 恒为四项 0），所以原生 0 不是「免费」，而是「没记价」。
        // 只信 > 0 的原生成本；0 视为缺失，交给 CC Switch 的定价表算。
        let native_cost = native_cost.filter(|cost| cost.is_finite() && *cost > 0.0);
        let cost = match native_cost {
            Some(cost) => cost.to_string(),
            None => {
                let [.., total] = cost_columns(
                    "mcode",
                    &usage,
                    find_model_pricing(&tx, model).as_ref(),
                    Decimal::ONE,
                );
                total
            }
        };
        let request_id = format!("mcode:{session_id}:{id}");
        let changed = tx.execute(
            "INSERT OR IGNORE INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                total_cost_usd, latency_ms, status_code, session_id, provider_type,
                is_streaming, cost_multiplier, created_at, data_source, input_token_semantics
             ) VALUES (?1, '_mcode_session', 'mcode', ?2, ?2, ?3, ?4, ?5, ?6,
                       '0', '0', '0', '0', ?7, 0, 200, ?8, 'mcode_session', 1, '1', ?9, 'mcode_session', ?10)",
            params![request_id, model, usage.input_tokens, usage.output_tokens,
                usage.cache_read_tokens, usage.cache_creation_tokens, cost, session_id,
                ts / 1000, INPUT_TOKEN_SEMANTICS_FRESH],
        )?;
        // MCode 不认识的模型报 0（用户加的供应商都是），之后会按价格表回填，所以也要记下档位
        if changed > 0 && native_cost.is_none() {
            // 用户加的供应商写成 `custom_provider:<供应商 ID>/<模型>`
            let provider = native_model
                .as_deref()
                .and_then(|native| native.strip_prefix("custom_provider:"))
                .and_then(|native| native.split_once('/'))
                .map(|(provider, _)| provider);
            Database::apply_session_peak_pricing(
                &tx,
                &request_id,
                model,
                provider,
                Some(ts / 1000),
            )?;
        }
        result.imported += changed as u32;
        result.skipped += u32::from(changed == 0);
        cursor = id;
    }
    drop(rows);
    // Commit the watermark with the imported rows; pruned logs must never be reimported.
    save_watermark(&tx, key, cursor)?;
    fill_from_messages(&tx, source, key, cursor)?;
    tx.commit()?;
    Ok(result)
}

/// 顾问（advisor）请求不写 `local_runtime_token_usage`：MCode 只把用量记在
/// `advisor` / `advisor_review` 消息行的 `tool_call_result_data.details` 里。这里单独导入
/// 这些行，来源标成 `mcode_advisor`，和主对话的用量分开。
///
/// 消息行可能还在流式补全，所以只导入 [`ADVISOR_SETTLE_MS`] 之前的行，水位也只推到那个
/// 时间点；旧版没有消息行表时直接跳过。
const ADVISOR_SETTLE_MS: i64 = 2 * 60 * 1000;

fn sync_advisor_from_database(
    db: &Database,
    source: &rusqlite::Connection,
    key: &str,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    let Ok(mut query) = source.prepare(
        "SELECT id, COALESCE(session_id, ''), COALESCE(msg_id, ''),
                COALESCE(created_at_ms, 0), COALESCE(data_json, '')
         FROM local_runtime_message_rows
         WHERE id > ?1 AND id <= ?2 AND data_json LIKE '%advisor%'
         ORDER BY id",
    ) else {
        return Ok(result);
    };
    let settled_before = chrono::Utc::now().timestamp_millis() - ADVISOR_SETTLE_MS;
    // 水位只推到第一条还没稳定的行之前：回填的行时间戳可能和 id 顺序不一致，
    // 直接取 MAX(id) 会把夹在中间的近期行永久跳过。
    let settled_mark: i64 = source.query_row(
        "SELECT CASE
            WHEN EXISTS (SELECT 1 FROM local_runtime_message_rows
                         WHERE COALESCE(created_at_ms, 0) >= ?1)
            THEN (SELECT COALESCE(MIN(id), 1) - 1 FROM local_runtime_message_rows
                  WHERE COALESCE(created_at_ms, 0) >= ?1)
            ELSE (SELECT COALESCE(MAX(id), 0) FROM local_runtime_message_rows)
         END",
        [settled_before],
        |row| row.get::<_, i64>(0),
    )?;
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    let cursor = tx.query_row(
        "SELECT COALESCE(MAX(last_line_offset), 0) FROM session_log_sync WHERE file_path = ?1",
        [key],
        |row| row.get::<_, i64>(0),
    )?;
    let mark = settled_mark.max(cursor);
    result.files_scanned = 1;
    if mark > cursor {
        let mut rows = query.query(params![cursor, mark])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let session_id: String = row.get(1)?;
            let message_id: String = row.get(2)?;
            let created_at_ms: i64 = row.get(3)?;
            let data_json: String = row.get(4)?;
            for usage in advisor_usages(&data_json, &session_id, &message_id, id) {
                if already_recorded_in_usage_table(source, &session_id, &usage, created_at_ms) {
                    continue;
                }
                let changed = insert_advisor_usage(&tx, &session_id, &usage, created_at_ms)?;
                result.imported += changed;
                result.skipped += u32::from(changed == 0);
            }
        }
        drop(rows);
    }
    save_watermark(&tx, key, mark)?;
    tx.commit()?;
    Ok(result)
}

/// 旧版 MCode 有时把顾问用量也写进 `local_runtime_token_usage`（同一会话、同一模型、
/// 同样的计数）。这些行已经由主导入算过一次，不能再按顾问重复导入。顾问请求的
/// `ts` 是开始时间，消息行的 `created_at_ms` 是结束时间，所以回看一段时长。
const ADVISOR_DEDUP_LOOKBACK_MS: i64 = 10 * 60 * 1000;
const ADVISOR_DEDUP_FORWARD_MS: i64 = 60 * 1000;

fn already_recorded_in_usage_table(
    source: &rusqlite::Connection,
    session_id: &str,
    usage: &AdvisorUsage,
    created_at_ms: i64,
) -> bool {
    let model = match usage.provider_id.as_deref() {
        Some(provider) => format!("{provider}/{}", usage.model),
        None => return false,
    };
    // 用量表的 input_tokens 不含缓存，details 的 inputTokens 是含缓存的合计，
    // 只能拿合计比；缓存字段缺失时按 0 参与，旧版数据自然对得上。
    source
        .query_row(
            "SELECT 1 FROM local_runtime_token_usage
              WHERE session_id = ?1 AND model = ?2
                AND input_tokens + cache_read_tokens + COALESCE(cache_write_tokens, 0) = ?3
                AND output_tokens + reasoning_tokens = ?4
                AND ts BETWEEN ?5 AND ?6 LIMIT 1",
            params![
                session_id,
                model,
                usage.input_total_tokens,
                usage.output_tokens,
                created_at_ms - ADVISOR_DEDUP_LOOKBACK_MS,
                created_at_ms + ADVISOR_DEDUP_FORWARD_MS,
            ],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .is_ok_and(|found| found.is_some())
}

/// 一条顾问咨询：`advisor` 工具或主动 `advisor_review` 的结算用量。
struct AdvisorUsage {
    request_id: String,
    provider_id: Option<String>,
    model: String,
    /// 纯输入（已扣掉缓存读 / 缓存写），入库与计费都用它。
    input_tokens: u32,
    /// MCode 写的 inputTokens 合计，只用来跟旧版用量表比对去重。
    input_total_tokens: u32,
    output_tokens: u32,
    cache_read_tokens: u32,
    latency_ms: i64,
}

/// 从一条消息行的 `data_json` 里取出所有顾问用量。`tool_call_result_data` 是嵌套的
/// JSON 字符串，解析失败、没有 `details` 或三个计数都是 0（失败且没消耗）的行跳过。
fn advisor_usages(
    data_json: &str,
    session_id: &str,
    message_id: &str,
    row_id: i64,
) -> Vec<AdvisorUsage> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(data_json) else {
        return Vec::new();
    };
    let Some(calls) = value
        .get("tool_calls")
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    calls
        .iter()
        .filter_map(|call| {
            let name = call.get("tool_name").and_then(serde_json::Value::as_str)?;
            if !matches!(name, "advisor" | "advisor_review") {
                return None;
            }
            let raw = call
                .get("tool_call_result_data")
                .and_then(serde_json::Value::as_str)?;
            let result: serde_json::Value = serde_json::from_str(raw).ok()?;
            let details = result.get("details")?;
            let model = details
                .get("modelId")
                .and_then(serde_json::Value::as_str)
                .filter(|model| !model.trim().is_empty())?;
            // MCode 写进 details 的 inputTokens 是「输入 + 缓存读（+ 缓存写）」的合计，
            // 不是纯输入。原样当纯输入存，缓存读会既按输入全价、又按缓存价各算一次。
            let input_total = token_count(details.get("inputTokens"));
            let output_tokens = token_count(details.get("outputTokens"));
            // 0.8.8 起才有 cacheReadTokens，旧版没有这个字段，按 0 处理。
            let cache_read_tokens = token_count(details.get("cacheReadTokens"));
            let cache_write_tokens = token_count(details.get("cacheWriteTokens"));
            let input_tokens = input_total
                .saturating_sub(cache_read_tokens)
                .saturating_sub(cache_write_tokens);
            if input_tokens == 0 && output_tokens == 0 && cache_read_tokens == 0 {
                return None;
            }
            let request_id = match call.get("tool_call_id").and_then(|id| id.as_str()) {
                Some(tool_call_id) => format!("mcode-advisor:{tool_call_id}"),
                None => format!("mcode-advisor:{session_id}:{message_id}:{row_id}"),
            };
            Some(AdvisorUsage {
                request_id,
                provider_id: details
                    .get("providerId")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string),
                model: model.to_string(),
                input_tokens,
                input_total_tokens: input_total,
                output_tokens,
                cache_read_tokens,
                latency_ms: details
                    .get("durationMs")
                    .and_then(|ms| ms.as_f64())
                    .filter(|ms| ms.is_finite() && *ms > 0.0)
                    .map(|ms| ms.round() as i64)
                    .unwrap_or(0),
            })
        })
        .collect()
}

fn token_count(value: Option<&serde_json::Value>) -> u32 {
    value
        .and_then(serde_json::Value::as_i64)
        .filter(|count| *count > 0)
        .unwrap_or(0) as u32
}

fn insert_advisor_usage(
    tx: &rusqlite::Transaction,
    session_id: &str,
    usage: &AdvisorUsage,
    created_at_ms: i64,
) -> Result<u32, AppError> {
    let model = usage.model.as_str();
    let token_usage = TokenUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens: usage.cache_read_tokens,
        cache_creation_tokens: 0,
        cache_creation_1h_tokens: 0,
        model: Some(model.into()),
        message_id: None,
    };
    let [.., total] = cost_columns(
        "mcode",
        &token_usage,
        find_model_pricing(tx, model).as_ref(),
        Decimal::ONE,
    );
    // 咨询失败时也会消耗一部分 token，这里只统计用量，状态统一记成功；
    // 成没成以 MCode 自己的消息行为准。
    let changed = tx.execute(
        "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
            total_cost_usd, latency_ms, status_code, session_id, provider_type,
            is_streaming, cost_multiplier, created_at, data_source, input_token_semantics
         ) VALUES (?1, '_mcode_advisor', 'mcode', ?2, ?2, ?3, ?4, ?5, '0',
                   '0', '0', '0', '0', ?6, ?7, 200, ?8, 'mcode_advisor', 1, '1', ?9, 'mcode_advisor', ?10)",
        params![
            usage.request_id,
            model,
            token_usage.input_tokens,
            token_usage.output_tokens,
            token_usage.cache_read_tokens,
            total,
            usage.latency_ms,
            session_id,
            created_at_ms / 1000,
            INPUT_TOKEN_SEMANTICS_FRESH,
        ],
    )?;
    if changed > 0 {
        let provider = usage
            .provider_id
            .as_deref()
            .and_then(|provider| provider.strip_prefix("custom_provider:"));
        Database::apply_session_peak_pricing(
            tx,
            &usage.request_id,
            model,
            provider,
            Some(created_at_ms / 1000),
        )?;
    }
    Ok(changed as u32)
}

fn save_watermark(tx: &rusqlite::Transaction, key: &str, id: i64) -> Result<(), AppError> {
    tx.execute(
        "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
         VALUES (?1, 0, ?2, unixepoch()) ON CONFLICT(file_path) DO UPDATE SET
         last_line_offset = excluded.last_line_offset, last_synced_at = excluded.last_synced_at",
        params![key, id],
    )?;
    Ok(())
}

/// 消息行可能比用量行晚落盘：这么久以后还对不上的，就当它没有计时和模型，不再回查。
const MESSAGE_SETTLE_MS: i64 = 10 * 60 * 1000;

/// 用量行只有请求开始的时间（ts）。同一轮的 assistant 消息行里，MCode 记了整段请求时长
/// `request_duration_ms` 和首字之后的解码时长 `decode_duration_ms`（首字＝第一个思考 /
/// 正文 / 工具调用片段），首字＝两者之差。按（会话、轮次、输入 / 输出 token）对上那条消息。
///
/// 同一条消息的 `context_usage_telemetry.model` 是这次请求实际用的模型。桌面版的用量行
/// 不写 model、也没有 pi 历史（#8790），导入时只能记成 unknown，在这里补上并重算费用。
///
/// 单独一遍、带自己的水位：新导入的行和升级前已导入、没有补全的行走同一条路；水位只推过
/// 已经对上、或已超过 [`MESSAGE_SETTLE_MS`] 的行，所以每次同步只回查最近几分钟的行。
/// 旧版没有消息行表、没有 turn_id 列或没有这些字段时什么都不做，耗时照旧记 0。
fn fill_from_messages(
    tx: &rusqlite::Transaction,
    source: &rusqlite::Connection,
    key: &str,
    cursor: i64,
) -> Result<(), AppError> {
    let (Ok(mut usage), Ok(mut message)) = (
        source.prepare(
            "SELECT id, session_id, turn_id, ts, input_tokens, output_tokens, cost_usd
             FROM local_runtime_token_usage WHERE id > ?1 AND id <= ?2 ORDER BY id",
        ),
        source.prepare(
            "SELECT json_extract(data_json, '$.usage.request_duration_ms'),
                    json_extract(data_json, '$.usage.decode_duration_ms'),
                    json_extract(data_json, '$.context_usage_telemetry.model')
             FROM local_runtime_message_rows
             WHERE session_id = ?1 AND role = 'assistant' AND (?2 IS NULL OR turn_id = ?2)
               AND created_at_ms >= ?3
               AND json_extract(data_json, '$.usage.input_tokens') = ?4
               AND json_extract(data_json, '$.usage.output_tokens') = ?5
             ORDER BY created_at_ms LIMIT 1",
        ),
    ) else {
        return Ok(());
    };
    // 只补计时的版本用的是 `#timing`；换一个键，让它已经扫过的行再补一次模型。
    let message_key = format!("{key}#message");
    let mut mark = tx.query_row(
        "SELECT COALESCE(MAX(last_line_offset), 0) FROM session_log_sync WHERE file_path = ?1",
        [&message_key],
        |row| row.get::<_, i64>(0),
    )?;
    let settled_before = chrono::Utc::now().timestamp_millis() - MESSAGE_SETTLE_MS;
    let mut settling = true;
    let mut rows = usage.query([mark, cursor])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let session_id: String = row.get(1)?;
        let ts: i64 = row.get(3)?;
        let request_id = format!("mcode:{session_id}:{id}");
        let (request, decode, model) = message
            .query_row(
                params![
                    session_id,
                    row.get::<_, Option<String>>(2)?,
                    ts,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?
                ],
                |found| {
                    Ok((
                        found.get::<_, Option<f64>>(0)?,
                        found.get::<_, Option<f64>>(1)?,
                        found.get::<_, Option<String>>(2).unwrap_or(None),
                    ))
                },
            )
            .optional()?
            .unwrap_or_default();
        let timing = timing_of(request, decode);
        if let Some((latency_ms, first_token_ms)) = timing {
            // 只补没有计时的行；被裁剪掉的明细不存在，更新不到。
            tx.execute(
                "UPDATE proxy_request_logs SET latency_ms = ?2, first_token_ms = ?3
                 WHERE request_id = ?1 AND latency_ms = 0",
                params![request_id, latency_ms, first_token_ms],
            )?;
        }
        if let Some(model) = non_empty(model) {
            let changed = tx.execute(
                "UPDATE proxy_request_logs SET model = ?2, request_model = ?2
                 WHERE request_id = ?1 AND model = 'unknown'",
                params![request_id, model],
            )?;
            // MCode 自己报了费用的行只补模型
            let native_cost: Option<f64> = row.get(6)?;
            if changed > 0 && !native_cost.is_some_and(|cost| cost.is_finite() && cost > 0.0) {
                Database::price_recovered_session_log(tx, &request_id, &model, ts / 1000)?;
            }
        }
        settling &= timing.is_some() || ts < settled_before;
        if settling {
            mark = id;
        }
    }
    save_watermark(tx, &message_key, mark)
}

/// （耗时, 首字）。缺请求时长就没有计时；解码时长不合理时只留耗时。
fn timing_of(request: Option<f64>, decode: Option<f64>) -> Option<(i64, Option<i64>)> {
    let request = request.filter(|ms| ms.is_finite() && *ms > 0.0)?;
    let first_token = decode
        .filter(|ms| ms.is_finite() && (0.0..=request).contains(ms))
        .map(|decode| (request - decode).round() as i64);
    Some((request.round() as i64, first_token))
}

/// MCode 只在本轮带 executionModel 时才写用量行的 model 列，缺了就是 NULL。用量行的 ts
/// 取自产生它的那条 assistant 消息的 timestamp，而 pi 历史里的消息自带 model，按
/// （会话, 时间戳）回查同一条消息。新版历史存在 pi_history_rows：MCode 写行时把消息的
/// timestamp / role 抄进 created_at_ms / role 列，按列匹配，只解析命中的那条。旧版整段
/// 存在 pi_history_json，每个会话只解析一次。哪张表不存在就跳过哪张。
struct HistoryModels<'a> {
    rows: Option<rusqlite::Statement<'a>>,
    legacy: Option<rusqlite::Statement<'a>>,
    legacy_by_session: HashMap<String, HashMap<i64, String>>,
}

impl<'a> HistoryModels<'a> {
    fn prepare(source: &'a rusqlite::Connection) -> Self {
        Self {
            rows: source
                .prepare(
                    "SELECT json_extract(data_json, '$.model') FROM local_runtime_pi_history_rows
                     WHERE session_id = ?1 AND created_at_ms = ?2 AND role = 'assistant'",
                )
                .ok(),
            legacy: source
                .prepare(
                    "SELECT json_extract(message.value, '$.timestamp'),
                            json_extract(message.value, '$.model')
                     FROM local_runtime_messages, json_each(pi_history_json) AS message
                     WHERE session_id = ?1 AND json_extract(message.value, '$.role') = 'assistant'",
                )
                .ok(),
            legacy_by_session: HashMap::new(),
        }
    }

    fn lookup(&mut self, session_id: &str, ts: i64) -> Option<String> {
        self.lookup_rows(session_id, ts)
            .or_else(|| self.lookup_legacy(session_id, ts))
    }

    fn lookup_rows(&mut self, session_id: &str, ts: i64) -> Option<String> {
        let mut rows = self.rows.as_mut()?.query(params![session_id, ts]).ok()?;
        while let Ok(Some(row)) = rows.next() {
            if let Some(model) = non_empty(row.get(0).ok().flatten()) {
                return Some(model);
            }
        }
        None
    }

    fn lookup_legacy(&mut self, session_id: &str, ts: i64) -> Option<String> {
        if !self.legacy_by_session.contains_key(session_id) {
            let mut models = HashMap::new();
            if let Some(statement) = self.legacy.as_mut() {
                if let Ok(mut rows) = statement.query([session_id]) {
                    while let Ok(Some(row)) = rows.next() {
                        let ts = row
                            .get::<_, Option<f64>>(0)
                            .ok()
                            .flatten()
                            .filter(|ts| ts.is_finite());
                        if let (Some(ts), Some(model)) = (ts, non_empty(row.get(1).ok().flatten()))
                        {
                            models.entry(ts as i64).or_insert(model);
                        }
                    }
                }
            }
            self.legacy_by_session
                .insert(session_id.to_string(), models);
        }
        self.legacy_by_session.get(session_id)?.get(&ts).cloned()
    }
}

fn non_empty(model: Option<String>) -> Option<String> {
    model.filter(|model| !model.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mcode_usage_preserves_model_namespaces() {
        let source = rusqlite::Connection::open_in_memory().unwrap();
        source
            .execute_batch(
                "CREATE TABLE local_runtime_token_usage (
            id INTEGER PRIMARY KEY,session_id TEXT,model TEXT,ts INTEGER,input_tokens INTEGER,
            output_tokens INTEGER,reasoning_tokens INTEGER,cache_read_tokens INTEGER,
            cache_write_tokens INTEGER,cost_usd REAL);
            INSERT INTO local_runtime_token_usage VALUES
            (1,'s1','custom_provider:router/vendor/model',100000,1,2,0,0,0,0.25),
            (2,'s1','custom_provider:router/another/model',101000,1,2,0,0,0,0.5);",
            )
            .unwrap();
        let db = Database::memory().unwrap();
        assert_eq!(
            sync_from_database(&db, &source, "namespaces")
                .unwrap()
                .imported,
            2
        );
        let conn = db.conn.lock().unwrap();
        let mut query = conn.prepare("SELECT model, SUM(CAST(total_cost_usd AS REAL)) FROM proxy_request_logs GROUP BY model ORDER BY model").unwrap();
        let costs = query
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            costs,
            vec![("another/model".into(), 0.5), ("vendor/model".into(), 0.25)]
        );
    }
    #[test]
    fn mcode_usage_recovers_missing_model_from_pi_history() {
        let source = rusqlite::Connection::open_in_memory().unwrap();
        source
            .execute_batch(
                r#"CREATE TABLE local_runtime_token_usage (
            id INTEGER PRIMARY KEY,session_id TEXT,model TEXT,ts INTEGER,input_tokens INTEGER,
            output_tokens INTEGER,reasoning_tokens INTEGER,cache_read_tokens INTEGER,
            cache_write_tokens INTEGER,cost_usd REAL);
            CREATE TABLE local_runtime_pi_history_rows (
            id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,created_at_ms INTEGER,data_json TEXT);
            CREATE TABLE local_runtime_messages (
            session_id TEXT PRIMARY KEY,display_messages_json TEXT,pi_history_json TEXT);
            INSERT INTO local_runtime_pi_history_rows VALUES
            (1,'s1','user',100000,'{"role":"user","timestamp":100000}'),
            (2,'s1','assistant',100000,'{"role":"assistant","provider":"minimax","model":"MiniMax-M3","timestamp":100000}');
            INSERT INTO local_runtime_messages VALUES ('s2','[]',
            '[{"role":"user","timestamp":200000},
              {"role":"assistant","model":"vendor/legacy-model","timestamp":200000},
              {"role":"assistant","model":"legacy-next","timestamp":250000}]');
            INSERT INTO local_runtime_token_usage VALUES
            (1,'s1',NULL,100000,1,2,0,0,0,NULL),
            (2,'s2',NULL,200000,1,2,0,0,0,NULL),
            (3,'s2',NULL,250000,1,2,0,0,0,NULL),
            (4,'s1',NULL,300000,1,2,0,0,0,NULL);"#,
            )
            .unwrap();
        let db = Database::memory().unwrap();
        assert_eq!(
            sync_from_database(&db, &source, "history")
                .unwrap()
                .imported,
            4
        );
        let conn = db.conn.lock().unwrap();
        let mut query = conn
            .prepare("SELECT model FROM proxy_request_logs ORDER BY created_at")
            .unwrap();
        let models = query
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        // 旧版 JSON 里的模型名原样保留（不像 model 列那样剥 provider 前缀）；查不到仍记 unknown
        assert_eq!(
            models,
            [
                "MiniMax-M3",
                "vendor/legacy-model",
                "legacy-next",
                "unknown"
            ]
        );
    }

    /// 两家设置不同时按日志里的供应商 ID 认；MCode 给自定义供应商报的费用是 0，照样分时段。
    #[test]
    fn mcode_custom_provider_prefix_picks_the_peak_pricing_setting() {
        let source = rusqlite::Connection::open_in_memory().unwrap();
        // 2026-12-21（周一）北京时间 10:00
        source
            .execute_batch(
                "CREATE TABLE local_runtime_token_usage (
            id INTEGER PRIMARY KEY,session_id TEXT,model TEXT,ts INTEGER,input_tokens INTEGER,
            output_tokens INTEGER,reasoning_tokens INTEGER,cache_read_tokens INTEGER,
            cache_write_tokens INTEGER,cost_usd REAL);
            INSERT INTO local_runtime_token_usage VALUES
            (1,'s1','custom_provider:official/deepseek-v4.1-flash',1797818400000,1000000,0,0,0,0,0),
            (2,'s1','custom_provider:relay/deepseek-v4.1-flash',1797818400000,1000000,0,0,0,0,0);",
            )
            .unwrap();
        let db = Database::memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                r#"INSERT INTO providers (id, app_type, name, settings_config, meta) VALUES
                ('official','mcode','a','{"u":"https://api.deepseek.com","m":"deepseek-v4.1-flash"}','{}'),
                ('relay','mcode','b','{"u":"https://relay.example","m":"deepseek-v4.1-flash"}','{}');"#,
            )
            .unwrap();
        sync_from_database(&db, &source, "mcode-test").unwrap();
        let conn = db.conn.lock().unwrap();
        let tiers: Vec<Option<String>> = conn
            .prepare("SELECT pricing_tier FROM proxy_request_logs ORDER BY request_id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(tiers, [Some("peak".to_string()), None]);
    }

    #[test]
    fn mcode_usage_prices_native_zero_cost_from_pricing_table() {
        let source = rusqlite::Connection::open_in_memory().unwrap();
        source
            .execute_batch(
                "CREATE TABLE local_runtime_token_usage (
            id INTEGER PRIMARY KEY,session_id TEXT,model TEXT,ts INTEGER,input_tokens INTEGER,
            output_tokens INTEGER,reasoning_tokens INTEGER,cache_read_tokens INTEGER,
            cache_write_tokens INTEGER,cost_usd REAL);
            INSERT INTO local_runtime_token_usage VALUES (1,'s1','minimax/MiniMax-M3.1-Flash',100000,1000000,200000,0,500000,0,0);",
            )
            .unwrap();
        let db = Database::memory().unwrap();
        assert_eq!(
            sync_from_database(&db, &source, "mcode-test")
                .unwrap()
                .imported,
            1
        );
        let conn = db.conn.lock().unwrap();
        let total: String = conn
            .query_row(
                "SELECT total_cost_usd FROM proxy_request_logs WHERE app_type='mcode'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let total: f64 = total.parse().unwrap();
        // MiniMax-M3.1-Flash 定价：输入 $0.15/M、输出 $0.60/M、缓存读 $0.015/M
        // 1M×0.15 + 0.2M×0.60 + 0.5M×0.015 = 0.15 + 0.12 + 0.0075
        assert!((total - 0.2775).abs() < 1e-9, "{total}");
    }

    #[test]
    fn mcode_usage_preserves_native_zero_cost_and_does_not_reimport_pruned_rows() {
        let source = rusqlite::Connection::open_in_memory().unwrap();
        source.execute_batch("CREATE TABLE local_runtime_token_usage (
            id INTEGER PRIMARY KEY,session_id TEXT,model TEXT,ts INTEGER,input_tokens INTEGER,
            output_tokens INTEGER,reasoning_tokens INTEGER,cache_read_tokens INTEGER,
            cache_write_tokens INTEGER,cost_usd REAL);
            INSERT INTO local_runtime_token_usage VALUES (1,'s1','custom_provider:test/model',100000,10,20,3,40,5,0);").unwrap();
        let db = Database::memory().unwrap();
        assert_eq!(
            sync_from_database(&db, &source, "mcode-test")
                .unwrap()
                .imported,
            1
        );
        {
            let conn = db.conn.lock().unwrap();
            let values=conn.query_row("SELECT input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens,total_cost_usd FROM proxy_request_logs WHERE app_type='mcode'",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,String>(4)?))).unwrap();
            assert_eq!(values, (10, 23, 40, 5, "0".into()));
            let semantics: i64 = conn
                .query_row(
                    "SELECT input_token_semantics FROM proxy_request_logs WHERE app_type='mcode'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(semantics, INPUT_TOKEN_SEMANTICS_FRESH);
            conn.execute("DELETE FROM proxy_request_logs", []).unwrap();
        }
        assert_eq!(
            sync_from_database(&db, &source, "mcode-test")
                .unwrap()
                .imported,
            0
        );
        source.execute_batch("INSERT INTO local_runtime_token_usage VALUES (2,'s1','custom_provider:test/model',101000,1,2,0,0,0,0.25)").unwrap();
        assert_eq!(
            sync_from_database(&db, &source, "mcode-test")
                .unwrap()
                .imported,
            1
        );
    }

    #[test]
    fn mcode_timing_comes_from_the_matching_assistant_message_and_backfills_late_rows() {
        let now = chrono::Utc::now().timestamp_millis();
        let source = rusqlite::Connection::open_in_memory().unwrap();
        source
            .execute_batch(
                "CREATE TABLE local_runtime_token_usage (
            id INTEGER PRIMARY KEY,session_id TEXT,turn_id TEXT,model TEXT,ts INTEGER,
            input_tokens INTEGER,output_tokens INTEGER,reasoning_tokens INTEGER,
            cache_read_tokens INTEGER,cache_write_tokens INTEGER,cost_usd REAL);
            CREATE TABLE local_runtime_message_rows (
            id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,turn_id TEXT,created_at_ms INTEGER,
            data_json TEXT);",
            )
            .unwrap();
        let usage = |id: i64, turn: &str, ts: i64, input: i64, output: i64| {
            source
                .execute(
                    "INSERT INTO local_runtime_token_usage
                     VALUES (?1,'s1',?2,'custom_provider:p/k3',?3,?4,?5,0,0,0,0)",
                    params![id, turn, ts, input, output],
                )
                .unwrap();
        };
        let message = |turn: &str, end: i64, input: i64, output: i64, durations: &str| {
            source
                .execute(
                    "INSERT INTO local_runtime_message_rows (session_id,role,turn_id,created_at_ms,data_json)
                     VALUES ('s1','assistant',?1,?2,?3)",
                    params![
                        turn,
                        end,
                        format!(r#"{{"usage":{{"input_tokens":{input},"output_tokens":{output}{durations}}}}}"#)
                    ],
                )
                .unwrap();
        };
        // Values from a real `mcode exec` run (0.6.13): one long reply, then a tool-call turn.
        let old = now - 3_600_000;
        usage(1, "t1", old, 12828, 384);
        message(
            "t1",
            old + 16_610,
            12828,
            384,
            r#","decode_duration_ms":14595,"request_duration_ms":16616"#,
        );
        usage(2, "t2", old + 20_000, 797, 62);
        // Same tokens in another turn must not be picked.
        message(
            "t9",
            old + 21_000,
            797,
            62,
            r#","decode_duration_ms":1,"request_duration_ms":1000"#,
        );
        message(
            "t2",
            old + 28_880,
            797,
            62,
            r#","decode_duration_ms":797,"request_duration_ms":8880"#,
        );
        // No durations recorded (older build / no detailed usage): no timing, settles anyway.
        usage(3, "t3", old + 40_000, 354, 160);
        message("t3", old + 43_000, 354, 160, "");
        // Recent row whose message is not written yet.
        usage(4, "t4", now, 238, 130);

        let db = Database::memory().unwrap();
        assert_eq!(
            sync_from_database(&db, &source, "timing").unwrap().imported,
            4
        );
        let timing = |db: &Database| -> Vec<(i64, Option<i64>)> {
            let conn = db.conn.lock().unwrap();
            let mut query = conn
                .prepare(
                    "SELECT latency_ms, first_token_ms FROM proxy_request_logs ORDER BY request_id",
                )
                .unwrap();
            query
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(
            timing(&db),
            [
                (16616, Some(2021)),
                (8880, Some(8083)),
                (0, None),
                (0, None)
            ]
        );

        // The late message is picked up on the next sync without reimporting anything.
        message(
            "t4",
            now + 14_250,
            238,
            130,
            r#","decode_duration_ms":1626,"request_duration_ms":14250"#,
        );
        assert_eq!(
            sync_from_database(&db, &source, "timing").unwrap().imported,
            0
        );
        assert_eq!(timing(&db)[3], (14250, Some(12624)));
        assert_eq!(
            db.conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT last_line_offset FROM session_log_sync WHERE file_path='timing#message'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap(),
            4
        );
    }

    /// #8790：桌面版的用量行没有 model、pi 历史也是空的，模型只在 assistant 消息的遥测里。
    #[test]
    fn mcode_missing_model_comes_from_message_telemetry() {
        let source = rusqlite::Connection::open_in_memory().unwrap();
        source
            .execute_batch(
                r#"CREATE TABLE local_runtime_token_usage (
            id INTEGER PRIMARY KEY,session_id TEXT,turn_id TEXT,model TEXT,ts INTEGER,
            input_tokens INTEGER,output_tokens INTEGER,reasoning_tokens INTEGER,
            cache_read_tokens INTEGER,cache_write_tokens INTEGER,cost_usd REAL);
            CREATE TABLE local_runtime_message_rows (
            id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,turn_id TEXT,created_at_ms INTEGER,
            data_json TEXT);
            INSERT INTO local_runtime_token_usage VALUES
            (1,'s1','t1',NULL,100000,1000000,0,0,0,0,NULL),
            (2,'s1','t1',NULL,101000,2000000,0,0,0,0,0),
            (3,'s1','t2',NULL,102000,1000000,0,0,0,0,0.5),
            (4,'s1','t3',NULL,103000,1000000,0,0,0,0,NULL),
            (5,'s1','t4','minimax/MiniMax-M3',104000,1000000,0,0,0,0,0.5);
            INSERT INTO local_runtime_message_rows (session_id,role,turn_id,created_at_ms,data_json) VALUES
            ('s1','assistant','t1',100500,'{"usage":{"input_tokens":1000000,"output_tokens":0},"context_usage_telemetry":{"model":"MiniMax-M3.1-Flash"}}'),
            ('s1','assistant','t1',101500,'{"usage":{"input_tokens":2000000,"output_tokens":0},"context_usage_telemetry":{"model":"MiniMax-M3"}}'),
            ('s1','assistant','t2',102500,'{"usage":{"input_tokens":1000000,"output_tokens":0},"context_usage_telemetry":{"model":"MiniMax-M3"}}'),
            ('s1','assistant','t3',103500,'{"usage":{"input_tokens":1000000,"output_tokens":0},"context_usage_telemetry":{"model":7}}'),
            ('s1','assistant','t4',104500,'{"usage":{"input_tokens":1000000,"output_tokens":0},"context_usage_telemetry":{"model":"other"}}');"#,
            )
            .unwrap();
        let db = Database::memory().unwrap();
        // Rows an older version already imported and passed with its timing watermark.
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "INSERT INTO session_log_sync (file_path,last_modified,last_line_offset,last_synced_at)
                 VALUES ('telemetry',0,1,0),('telemetry#timing',0,1,0);
                 INSERT INTO proxy_request_logs (
                    request_id,provider_id,app_type,model,request_model,input_tokens,output_tokens,
                    cache_read_tokens,cache_creation_tokens,total_cost_usd,latency_ms,status_code,
                    session_id,created_at,data_source,input_token_semantics)
                 VALUES ('mcode:s1:1','_mcode_session','mcode','unknown','unknown',1000000,0,0,0,
                    '0',0,200,'s1',100,'mcode_session',2);",
            )
            .unwrap();
        }
        assert_eq!(
            sync_from_database(&db, &source, "telemetry")
                .unwrap()
                .imported,
            4
        );
        let conn = db.conn.lock().unwrap();
        let mut query = conn
            .prepare(
                "SELECT model, request_model, CAST(input_cost_usd AS REAL),
                        CAST(total_cost_usd AS REAL)
                 FROM proxy_request_logs ORDER BY request_id",
            )
            .unwrap();
        let rows = query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<Vec<(String, String, f64, f64)>, _>>()
            .unwrap();
        let expected = [
            ("MiniMax-M3.1-Flash", 0.15, 0.15),
            ("MiniMax-M3", 0.6, 0.6),
            // A cost MCode reported itself stays as is.
            ("MiniMax-M3", 0.0, 0.5),
            // Telemetry without a usable model name: still unknown.
            ("unknown", 0.0, 0.0),
            // A model MCode recorded itself wins.
            ("MiniMax-M3", 0.0, 0.5),
        ]
        .map(|(model, input, total)| (model.to_string(), model.to_string(), input, total));
        assert_eq!(rows, expected);
    }

    /// `input` 是 MCode 写的 inputTokens 合计（含缓存读），不是纯输入。
    fn advisor_details(input: i64, output: i64, cache_read: i64) -> serde_json::Value {
        serde_json::json!({
            "providerId": "minimax",
            "modelId": "MiniMax-M3.1-Flash",
            "durationMs": 7886,
            "inputTokens": input,
            "cacheReadTokens": cache_read,
            "outputTokens": output,
            "outcome": "advice",
            "steps": 1,
        })
    }

    fn advisor_message(row_id: i64, created_at_ms: i64, details: serde_json::Value) -> String {
        let result = serde_json::json!({
            "tool_name": "advisor_review",
            "text": "ok",
            "details": details,
        });
        serde_json::json!({
            "msg_id": format!("msg_advisor_review_{row_id}"),
            "role": "assistant",
            "timestamp": created_at_ms,
            "tool_calls": [{
                "tool_name": "advisor_review",
                "tool_call_id": format!("call_adv_{row_id}"),
                "tool_call_status": 2,
                "tool_call_result_data": result.to_string(),
            }],
        })
        .to_string()
    }

    fn advisor_source() -> rusqlite::Connection {
        let source = rusqlite::Connection::open_in_memory().unwrap();
        source
            .execute_batch(
                "CREATE TABLE local_runtime_token_usage (
            id INTEGER PRIMARY KEY,session_id TEXT,model TEXT,ts INTEGER,input_tokens INTEGER,
            output_tokens INTEGER,reasoning_tokens INTEGER,cache_read_tokens INTEGER,
            cache_write_tokens INTEGER,cost_usd REAL);
            CREATE TABLE local_runtime_message_rows (
            id INTEGER PRIMARY KEY,session_id TEXT,msg_id TEXT,role TEXT,turn_id TEXT,
            created_at_ms INTEGER,data_json TEXT);",
            )
            .unwrap();
        source
    }

    #[test]
    fn mcode_advisor_usage_comes_from_message_rows() {
        let source = advisor_source();
        let old = 100_000_i64;
        source
            .execute(
                "INSERT INTO local_runtime_message_rows
                 (session_id,msg_id,role,created_at_ms,data_json)
                 VALUES ('s1','msg_advisor_review_1','assistant',?1,?2)",
                params![
                    old,
                    advisor_message(1, old, advisor_details(28504, 839, 128))
                ],
            )
            .unwrap();
        // 正文里提到 advisor、但没有顾问工具调用的消息不能导入
        source
            .execute(
                "INSERT INTO local_runtime_message_rows
                 (session_id,msg_id,role,created_at_ms,data_json)
                 VALUES ('s1','plain','assistant',?1,
                         '{\"role\":\"assistant\",\"msg_content\":\"advisor\"}')",
                params![old],
            )
            .unwrap();
        let db = Database::memory().unwrap();
        assert_eq!(
            sync_from_database(&db, &source, "advisor-test")
                .unwrap()
                .imported,
            0
        );
        let key = "mcode-advisor:advisor-test";
        assert_eq!(
            sync_advisor_from_database(&db, &source, key)
                .unwrap()
                .imported,
            1
        );
        {
            let conn = db.conn.lock().unwrap();
            let row = conn
                .query_row(
                    "SELECT model, input_tokens, output_tokens, cache_read_tokens, latency_ms,
                            data_source, provider_id, app_type, provider_type
                     FROM proxy_request_logs WHERE request_id='mcode-advisor:call_adv_1'",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, i64>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, String>(6)?,
                            r.get::<_, String>(7)?,
                            r.get::<_, String>(8)?,
                        ))
                    },
                )
                .unwrap();
            assert_eq!(
                row,
                (
                    "MiniMax-M3.1-Flash".into(),
                    // details 的 28504 是含缓存读的合计，纯输入要扣掉 128。
                    28376,
                    839,
                    128,
                    7886,
                    "mcode_advisor".into(),
                    "_mcode_advisor".into(),
                    "mcode".into(),
                    "mcode_advisor".into(),
                )
            );
        }
        // 水位推过之后不重复导入
        assert_eq!(
            sync_advisor_from_database(&db, &source, key)
                .unwrap()
                .imported,
            0
        );
    }

    #[test]
    fn mcode_advisor_skips_recent_and_empty_rows() {
        let source = advisor_source();
        let now = chrono::Utc::now().timestamp_millis();
        // 刚写完的消息行可能还在补全，先等它稳定
        source
            .execute(
                "INSERT INTO local_runtime_message_rows
                 (session_id,msg_id,role,created_at_ms,data_json)
                 VALUES ('s1','msg_advisor_review_1','assistant',?1,?2)",
                params![now, advisor_message(1, now, advisor_details(10, 5, 0))],
            )
            .unwrap();
        let db = Database::memory().unwrap();
        let key = "advisor-settle";
        assert_eq!(
            sync_advisor_from_database(&db, &source, key)
                .unwrap()
                .imported,
            0
        );
        source
            .execute(
                "UPDATE local_runtime_message_rows SET created_at_ms = ?1 WHERE id = 1",
                params![now - 10 * 60 * 1000],
            )
            .unwrap();
        assert_eq!(
            sync_advisor_from_database(&db, &source, key)
                .unwrap()
                .imported,
            1
        );
        // 三个计数都是 0（失败且没消耗）的行跳过，但水位照样推过
        source
            .execute(
                "INSERT INTO local_runtime_message_rows
                 (session_id,msg_id,role,created_at_ms,data_json)
                 VALUES ('s1','msg_advisor_review_2','assistant',?1,?2)",
                params![
                    now - 10 * 60 * 1000,
                    advisor_message(2, now - 10 * 60 * 1000, advisor_details(0, 0, 0))
                ],
            )
            .unwrap();
        assert_eq!(
            sync_advisor_from_database(&db, &source, key)
                .unwrap()
                .imported,
            0
        );
        assert_eq!(
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r
                    .get::<_, i64>(0),)
                .unwrap(),
            1
        );
    }

    #[test]
    fn mcode_advisor_does_not_double_count_usage_table_rows() {
        let source = advisor_source();
        let old = 100_000_i64;
        // 旧版 MCode 已经把这次顾问写进了用量表：主导入算一次，顾问导入不能再算。
        // 用量表的 input_tokens 不含缓存（28376），details 的 inputTokens 是含缓存的合计
        // （28504 = 28376 + 128），去重按合计比；主导入把 reasoning 并进输出，用 800 + 39
        // 对顾问的 839。
        source
            .execute(
                "INSERT INTO local_runtime_token_usage VALUES
                 (1,'s1','minimax/MiniMax-M3.1-Flash',?1,28376,800,39,128,0,0)",
                params![old - 60_000],
            )
            .unwrap();
        source
            .execute(
                "INSERT INTO local_runtime_message_rows
                 (session_id,msg_id,role,created_at_ms,data_json)
                 VALUES ('s1','msg_advisor_review_1','assistant',?1,?2)",
                params![
                    old,
                    advisor_message(1, old, advisor_details(28504, 839, 128))
                ],
            )
            .unwrap();
        let db = Database::memory().unwrap();
        assert_eq!(
            sync_from_database(&db, &source, "advisor-dedup")
                .unwrap()
                .imported,
            1
        );
        assert_eq!(
            sync_advisor_from_database(&db, &source, "mcode-advisor:advisor-dedup")
                .unwrap()
                .imported,
            0
        );
        assert_eq!(
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap(),
            1
        );
    }

    #[test]
    fn mcode_advisor_splits_cache_read_out_of_input() {
        let source = advisor_source();
        let old = 100_000_i64;
        // details 的 inputTokens 100000 里有 90000 是缓存读，纯输入只剩 10000。
        source
            .execute(
                "INSERT INTO local_runtime_message_rows
                 (session_id,msg_id,role,created_at_ms,data_json)
                 VALUES ('s1','msg_advisor_review_1','assistant',?1,?2)",
                params![
                    old,
                    advisor_message(1, old, advisor_details(100_000, 1000, 90_000))
                ],
            )
            .unwrap();
        let db = Database::memory().unwrap();
        assert_eq!(
            sync_advisor_from_database(&db, &source, "advisor-cache")
                .unwrap()
                .imported,
            1
        );
        let conn = db.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT input_tokens, cache_read_tokens, output_tokens, input_token_semantics
                 FROM proxy_request_logs WHERE request_id='mcode-advisor:call_adv_1'",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row, (10_000, 90_000, 1000, INPUT_TOKEN_SEMANTICS_FRESH));
    }

    #[test]
    fn mcode_advisor_does_not_double_count_cache_heavy_rows() {
        let source = advisor_source();
        let old = 100_000_i64;
        // 旧版用量表：纯输入 10000 + 缓存读 90000，正好等于 details 的合计 100000。
        // 只比 input_tokens 会以为这不是同一笔，顾问导入就会重复计费。
        source
            .execute(
                "INSERT INTO local_runtime_token_usage VALUES
                 (1,'s1','minimax/MiniMax-M3.1-Flash',?1,10000,900,100,90000,0,0)",
                params![old - 60_000],
            )
            .unwrap();
        source
            .execute(
                "INSERT INTO local_runtime_message_rows
                 (session_id,msg_id,role,created_at_ms,data_json)
                 VALUES ('s1','msg_advisor_review_1','assistant',?1,?2)",
                params![
                    old,
                    advisor_message(1, old, advisor_details(100_000, 1000, 90_000))
                ],
            )
            .unwrap();
        let db = Database::memory().unwrap();
        assert_eq!(
            sync_from_database(&db, &source, "advisor-cache-dedup")
                .unwrap()
                .imported,
            1
        );
        assert_eq!(
            sync_advisor_from_database(&db, &source, "mcode-advisor:advisor-cache-dedup")
                .unwrap()
                .imported,
            0
        );
        assert_eq!(
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap(),
            1
        );
    }
}

#[cfg(test)]
mod native_validation {
    use super::*;
    #[test]
    #[ignore = "requires the real MCode workflow in an isolated CC_SWITCH_TEST_HOME"]
    fn mcode_reads_real_sessions_and_usage() -> Result<(), AppError> {
        assert!(std::env::var("CC_SWITCH_TEST_HOME").is_ok());
        let sessions = mcode::scan_sessions();
        assert!(!sessions.is_empty());
        let mut messages = 0;
        for session in &sessions {
            messages += mcode::load_messages(session.source_path.as_deref().unwrap())
                .unwrap()
                .len();
        }
        assert!(messages >= 2);
        let db = Database::memory()?;
        let imported = sync_mcode_usage(&db)?;
        assert!(imported.imported > 0);
        assert_eq!(sync_mcode_usage(&db)?.imported, 0);
        let native = mcode::open_database()?;
        let expected=native.query_row("SELECT SUM(input_tokens), SUM(output_tokens + reasoning_tokens), SUM(cache_read_tokens), SUM(cache_write_tokens) FROM local_runtime_token_usage",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?)))?;
        let conn = lock_conn!(db.conn);
        let actual=conn.query_row("SELECT SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens), SUM(cache_creation_tokens) FROM proxy_request_logs WHERE app_type='mcode'",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?)))?;
        assert_eq!(actual, expected);
        Ok(())
    }
}
