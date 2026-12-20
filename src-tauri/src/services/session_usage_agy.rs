//! Exact counters exported by agy; absent models remain unknown (never use today's provider).
//! Amounts are the matching Gemini API prices, like every other session-log import.
use super::{
    session_usage::{metadata_modified_nanos, SessionSyncResult},
    sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH,
};
use crate::app_config::AppType;
use crate::live::engine::DeviceStore;
use crate::proxy::usage::calculator::{CostCalculator, ModelPricing};
use crate::proxy::usage::parser::TokenUsage;
use crate::{
    database::{lock_conn, Database},
    error::AppError,
    session_manager::providers::agy::{self, model_from_settings_change},
};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

mod native_models;

#[cfg(test)]
mod orchestrator_tests;

struct AgySyncCursorUpdate<'a> {
    key: &'a str,
    modified: i64,
    size: i64,
    native_state: &'a str,
    recheck_prompts: bool,
}

#[cfg(test)]
pub(crate) fn sync_agy_usage(db: &Database) -> Result<SessionSyncResult, AppError> {
    sync_agy_usage_with_cursors(db, &crate::services::session_usage::load_sync_cursors(db)?)
}

pub(crate) fn sync_agy_usage_with_cursors(
    db: &Database,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let mut files = agy::transcript_files();
    // Prefer the transcript and its companion database when both exist.
    let mut seen: HashSet<_> = files.iter().map(|(session, _)| session.clone()).collect();
    files.extend(
        agy::native_usage_files()
            .into_iter()
            .filter(|(session, _)| seen.insert(session.clone())),
    );
    sync_agy_usage_from_files_with_cursors(db, files, cursors)
}

#[cfg(test)]
fn sync_agy_usage_from_files(
    db: &Database,
    files: Vec<(String, PathBuf)>,
) -> Result<SessionSyncResult, AppError> {
    sync_agy_usage_from_files_with_cursors(
        db,
        files,
        &crate::services::session_usage::load_sync_cursors(db)?,
    )
}

fn sync_agy_usage_from_files_with_cursors(
    db: &Database,
    files: Vec<(String, PathBuf)>,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    if files.is_empty() {
        return Ok(result);
    }
    for (session_id, path) in files {
        result.files_scanned += 1;
        let cursor_key = format!("agy:{}", path.to_string_lossy());
        let cursor = cursors.get(&cursor_key);
        let metadata = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) => {
                result
                    .errors
                    .push(format!("Cannot read Antigravity transcript: {e}"));
                continue;
            }
        };
        let modified = metadata_modified_nanos(&metadata);
        let size = metadata.len() as i64;
        // Revisit unchanged transcripts once to correct model attribution from user prompts.
        let native_state = native_models::native_state_fingerprint(&path);
        const PARSER_VERSION: &str = "v9:";
        let parser_state = format!("{PARSER_VERSION}{native_state}");
        if cursor.is_some_and(|c| {
            c.last_modified == modified
                && c.last_byte_offset == Some(size)
                && c.parser_state.as_deref() == Some(parser_state.as_str())
        }) {
            continue;
        }
        let transcript = (path.extension().is_none_or(|ext| ext != "db")).then_some(path.as_path());
        let rows = match transcript.map(agy::records).transpose() {
            Ok(rows) => rows.unwrap_or_default(),
            Err(error) => {
                result.errors.push(error);
                continue;
            }
        };
        // Transcripts written before 2026-10-10 carry no token counts, so a completed
        // response without any is recovered from the native database like a missing one.
        let counted = rows
            .iter()
            .filter(|row| !is_response(row) || row_tokens(row) != [0; 4])
            .filter_map(|row| row["step_index"].as_u64())
            .collect();
        let native = native_models::native_database_path(&path).and_then(|database| {
            database
                .map(|database| native_models::missing_usage(&database, &session_id, &counted))
                .transpose()
        });
        let (usage, stable) = match native {
            Ok(usage) if native_state == native_models::native_state_fingerprint(&path) => {
                (usage.unwrap_or_default(), true)
            }
            Ok(_) => {
                result.deferred_files += 1;
                (Default::default(), false)
            }
            Err(error) => {
                log::debug!("Antigravity {session_id}: cannot recover native usage: {error}");
                result.deferred_files += 1;
                (Default::default(), false)
            }
        };
        let sync_cursor = stable.then_some(AgySyncCursorUpdate {
            key: &cursor_key,
            modified,
            size,
            native_state: &parser_state,
            recheck_prompts: !cursor
                .and_then(|c| c.parser_state.as_deref())
                .is_some_and(|state| state.starts_with(PARSER_VERSION)),
        });
        match import_records_with_cursor(db, &session_id, &rows, transcript, usage, sync_cursor) {
            Ok((imported, skipped)) => {
                result.imported += imported;
                result.skipped += skipped;
            }
            Err(e) => result.errors.push(format!("Antigravity {session_id}: {e}")),
        }
    }
    Ok(result)
}

fn is_response(row: &Value) -> bool {
    row["type"] == "PLANNER_RESPONSE" && row["status"] == "DONE"
}

/// Input, output, cache-read and cache-write counts of a transcript row; absent ones are 0.
fn row_tokens(row: &Value) -> [i64; 4] {
    [
        "input_tokens",
        "output_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
    ]
    .map(|name| {
        row[name]
            .as_u64()
            .and_then(|v| i64::try_from(v).ok())
            .unwrap_or(0)
    })
}

/// agy 记下的是显示名（`Gemini 3.8 Flash (High)`）；换成 `agy models` 第一列那样的 ID
/// （`gemini-3.8-flash-high`）才能对上定价表，查价时档位后缀会被剥掉。已经是 ID 的原样返回。
fn model_id_of(display: &str) -> String {
    if !display.contains(' ') {
        return display.to_string();
    }
    display
        .to_ascii_lowercase()
        .replace(" (", "-")
        .replace(['(', ')'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
}

/// Multi-model modes, not evidence of the model used for an individual response.
/// Display name and native alias of the same mode map to the same planner.
fn orchestrator_mode(model: &str) -> Option<&'static str> {
    match model_id_of(model.trim()).to_ascii_lowercase().as_str() {
        "orchestrator-carbon" | "gemini-pro-orchestrator" => Some("carbon"),
        "orchestrator-argon"
        | "gemini-pro-orchestrator-argon"
        | "gemini-pro-orchestrator-g1-pro" => Some("argon"),
        "orchestrator-neon" | "gemini-pro-orchestrator-neon" => Some("neon"),
        _ => None,
    }
}

fn is_orchestrator(model: &str) -> bool {
    orchestrator_mode(model).is_some()
}

/// Per-step alias exported by Antigravity (`agy` CLI and Desktop 2.33+) on Orchestrator worker
/// generations (`MODEL_PLACEHOLDER_M669`). Unlike `orchestrator_mode`, this already identifies the
/// Hydrogen worker role even without `conversations/<id>.db`, while still preferring native
/// field-21 display/tier metadata when present.
fn is_orchestrator_worker(model: &str) -> bool {
    model_id_of(model.trim()).eq_ignore_ascii_case("gemini-flash-worker-agy")
}

/// Mode names, role aliases, and generic labels that do not name a concrete worker model/tier.
fn is_unresolved_worker_target(model: &str) -> bool {
    let id = model_id_of(model.trim());
    id.is_empty()
        || id.eq_ignore_ascii_case("unknown")
        || is_orchestrator(&id)
        || is_orchestrator_worker(&id)
        || id == "gemini-flash"
}

// Match the old parser's exact display name only when its source was a prompt.
// This is evidence for clearing a stale attribution, never for assigning a model.
fn legacy_prompt_model(content: &str) -> Option<&str> {
    let (_, prompt) = content.split_once("<USER_REQUEST>")?;
    let (prompt, _) = prompt.split_once("</USER_REQUEST>")?;
    let (_, rest) = prompt.split_once("Model Selection")?;
    let (_, tail) = rest.split_once(" to ")?;
    let end = tail
        .find(". ")
        .or_else(|| tail.find('\n'))
        .or_else(|| tail.find('`'))
        .unwrap_or(tail.len());
    let model = tail[..end].trim().trim_matches('.').trim();
    (!model.is_empty() && !model.eq_ignore_ascii_case("none")).then_some(model)
}

/// 五个金额（输入、输出、缓存读、缓存写、合计）；查不到价格的记 0。
fn costs(
    conn: &rusqlite::Connection,
    pricing_cache: &mut HashMap<String, Option<ModelPricing>>,
    model: &str,
    tokens: [i64; 4],
) -> [String; 5] {
    let [input, output, cache_read, cache_write] =
        tokens.map(|v| u32::try_from(v).unwrap_or(u32::MAX));
    let usage = TokenUsage {
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: cache_read,
        cache_creation_tokens: cache_write,
        cache_creation_1h_tokens: 0,
        model: Some(model.to_string()),
        message_id: None,
    };
    let pricing = pricing_cache
        .entry(model.to_string())
        .or_insert_with(|| crate::services::usage_stats::find_model_pricing(conn, model));
    let Some(pricing) = pricing.as_ref() else {
        return std::array::from_fn(|_| "0".to_string());
    };
    // 会话日志里的输入不含缓存（行也标成 fresh）。不能按 app_type 算：agy 的代理行是含缓存的
    // 口径（`sql_helpers::CACHE_INCLUSIVE_APP_TYPES`），按它算会把缓存从输入里再扣一遍。
    let cost = CostCalculator::calculate_with_cache_semantics(
        &usage,
        pricing,
        rust_decimal::Decimal::ONE,
        false,
    );
    [
        cost.input_cost,
        cost.output_cost,
        cost.cache_read_cost,
        cost.cache_creation_cost,
        cost.total_cost,
    ]
    .map(|value| value.to_string())
}

#[cfg(test)]
fn import_records(
    db: &Database,
    session: &str,
    rows: &[Value],
    transcript: Option<&Path>,
) -> Result<(u32, u32), AppError> {
    import_records_with_cursor(db, session, rows, transcript, Default::default(), None)
}

fn import_records_with_cursor(
    db: &Database,
    session: &str,
    rows: &[Value],
    transcript: Option<&Path>,
    usage: native_models::NativeUsage,
    sync_cursor: Option<AgySyncCursorUpdate<'_>>,
) -> Result<(u32, u32), AppError> {
    // step_index 顺序决定模型归属：先按顺序扫一遍切换事件，再给每个响应打上当时的模型。
    let mut ordered: Vec<&Value> = rows.iter().collect();
    ordered.sort_by_key(|row| row["step_index"].as_u64().unwrap_or(u64::MAX));
    let mut current_model: Option<String> = None;
    let recheck_prompts = sync_cursor.as_ref().is_some_and(|c| c.recheck_prompts);
    let mut prompt_model = None;
    let mut prompt_by_step = HashMap::new();
    let mut model_by_step = HashMap::new();
    for row in &ordered {
        let Some(step) = row["step_index"].as_u64() else {
            continue;
        };
        if row["type"] == "USER_INPUT" {
            if let Some(model) = row["content"].as_str().and_then(model_from_settings_change) {
                current_model = Some(model);
            } else if recheck_prompts && current_model.is_none() {
                prompt_model = row["content"]
                    .as_str()
                    .and_then(legacy_prompt_model)
                    .or(prompt_model);
            }
        } else if row["type"] == "PLANNER_RESPONSE" {
            if let Some(model) = &current_model {
                model_by_step.entry(step).or_insert_with(|| model.clone());
            } else if let Some(model) = prompt_model {
                prompt_by_step.insert(step, model);
            }
        }
    }

    // 子代理通常没有 Model Selection；Orchestrator 的选择只代表模式，需逐次读取实际模型。
    // 耗时和首字也只在原生库里有（transcript 的时间戳只到秒、没有完成时间）。
    let responses: HashSet<u64> = rows
        .iter()
        .filter(|row| is_response(row))
        .filter_map(|row| row["step_index"].as_u64())
        .collect();
    let native_models::NativeUsage {
        recovered,
        mut foreign_steps,
    } = usage;
    let mut timing_by_step = std::collections::HashMap::new();
    let mut native_model_by_step = HashMap::new();
    let mut native_ok = true;
    if let Some(transcript) = transcript {
        let response_steps: Vec<u64> = responses.iter().copied().collect();
        match native_models::foreign_steps_for_transcript(transcript, session, &response_steps) {
            Ok(foreign) => foreign_steps.extend(foreign),
            Err(error) => {
                native_ok = false;
                log::debug!("Antigravity {session}: cannot read forked steps: {error}");
            }
        }
        let (settled, pruned) = steps_with_timing(db, session, &ordered)?;
        let wanted: Vec<u64> = ordered
            .iter()
            .filter(|row| row["type"] == "PLANNER_RESPONSE" && row["status"] == "DONE")
            .filter_map(|row| {
                let step = row["step_index"].as_u64()?;
                if foreign_steps.contains(&step) {
                    return None;
                }
                let selected =
                    known_model(row).or_else(|| model_by_step.get(&step).map(String::as_str));
                // Pruned steps can never be updated again, so their model is moot.
                let needs_model = selected
                    .is_none_or(|m| is_orchestrator(m) || is_orchestrator_worker(m))
                    && !pruned.contains(&step);
                (needs_model || !settled.contains(&step)).then_some(step)
            })
            .collect();
        if !wanted.is_empty() {
            match native_models::generations_for_transcript(transcript, &wanted) {
                Ok(generations) => {
                    for (step, generation) in generations {
                        if let Some(model) = generation.model {
                            native_model_by_step.insert(step, model);
                        }
                        if let Some(timing) = generation.timing {
                            timing_by_step.insert(step, timing);
                        }
                    }
                }
                Err(error) => {
                    native_ok = false;
                    log::debug!("Antigravity {session}: cannot read native models: {error}");
                }
            }
        }
    }

    timing_by_step.extend(
        recovered
            .iter()
            .filter_map(|step| Some((step.index, step.generation.timing?))),
    );
    let recovered_by_step: HashMap<u64, &native_models::RecoveredStep> =
        recovered.iter().map(|step| (step.index, step)).collect();
    let exported = rows
        .iter()
        .filter(|row| is_response(row))
        .filter_map(|row| {
            let step = row["step_index"].as_u64()?;
            if foreign_steps.contains(&step) {
                return None;
            }
            let mut tokens = row_tokens(row);
            // The transcript wins whenever it has any count; native counters only fill empty rows.
            if tokens == [0; 4] {
                if let Some(native) = recovered_by_step.get(&step) {
                    tokens = native.tokens.map(|tokens| tokens as i64);
                }
            }
            Some((
                step,
                tokens,
                known_model(row),
                agy::timestamp(row).unwrap_or(0) / 1000,
                false,
            ))
        });
    let native_only = recovered
        .iter()
        .filter(|step| !responses.contains(&step.index))
        .map(|step| {
            (
                step.index,
                step.tokens.map(|tokens| tokens as i64),
                step.generation.model.as_deref(),
                step.timestamp_ms / 1000,
                true,
            )
        });

    // 聚合模式的 key 登记簿：key 永不改指向，按它认出 `ccs-<key>--<模型>` 是哪家的。
    let stack_keys = crate::mode::state::stack(&DeviceStore::for_device(), AppType::Agy.as_str())
        .map(|stack| stack.keys)
        .unwrap_or_default();
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    let mut removed = 0u32;
    for &step in &foreign_steps {
        let id = format!("agy:{session}:{step}");
        removed += tx
            .prepare_cached(
                "DELETE FROM proxy_request_logs WHERE request_id=?1 AND data_source='agy_session'",
            )?
            .execute([&id])? as u32;
        // Keep or record a durable tombstone so confirmed foreign steps are never resurrected
        // if conversations/<id>.db is later removed and a `none` fingerprint forces a rescan.
        tx.prepare_cached(
            "INSERT OR IGNORE INTO session_usage_dedup(data_source,request_id,semantic_id,has_entry_id)
             VALUES ('agy_session',?1,?1,1)",
        )?
        .execute([&id])?;
    }
    let mut pricing_cache = HashMap::new();
    let (mut imported, mut skipped) = (0, 0);
    for (step, [input, output, cache, write], recorded_model, created_at, recovered_only) in
        exported.chain(native_only)
    {
        if input == 0 && output == 0 && cache == 0 && write == 0 {
            continue;
        }
        let id = format!("agy:{session}:{step}");
        // Persist a tombstone with the row so retention never imports pruned history again.
        let fresh = tx
            .prepare_cached("INSERT OR IGNORE INTO session_usage_dedup(data_source,request_id,semantic_id,has_entry_id) VALUES ('agy_session',?1,?1,1)")?
            .execute([&id])?;
        // `model` 存 ID（对得上定价和其它应用的统计），`request_model` 留显示名。
        let display = recorded_model
            .map(str::to_string)
            .or_else(|| model_by_step.get(&step).cloned())
            .or_else(|| native_model_by_step.get(&step).cloned())
            .or_else(|| recovered_by_step.get(&step)?.generation.model.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let native_worker_model = native_model_by_step
            .get(&step)
            .map(String::as_str)
            .filter(|model| !is_unresolved_worker_target(model));
        let worker_without_native =
            is_orchestrator_worker(&display) && native_worker_model.is_none();
        let actual = if is_orchestrator(&display) {
            native_model_by_step
                .get(&step)
                .map(String::as_str)
                .unwrap_or(&display)
        } else if is_orchestrator_worker(&display) {
            native_worker_model.unwrap_or("gemini-4-hydrogen")
        } else {
            &display
        };
        // 路由下选的推理强度变体（`gemini-3.5-flash@effort-high`，旧版是 `@high`），agy 记的是带标记的 ID：`model`
        // 存去掉标记的（和代理记的、定价表对得上），`request_model` 留着标记，看得出选了哪档。
        //
        // 聚合模式的模型（`ccs-<key>--<模型>`）同理：`model` 存上游名，供应商按 key 记成那家
        // （openai 的成功请求只靠导入，不这样就看不出是哪家）。
        let model = model_id_of(actual);
        let (model, provider_id) = match crate::mode::stack::decode(&AppType::Agy, &model) {
            crate::mode::stack::Decoded::Stack { key, model, .. } => (
                model.to_string(),
                stack_keys
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| "_agy_session".to_string()),
            ),
            _ => (model.clone(), "_agy_session".to_string()),
        };
        let model = crate::live::project::agy::split_effort_marker(&model)
            .map_or(model.clone(), |(base, _)| base.to_string());
        // 原生库暂时不可读时，保留已恢复的模型；Token 仍按最新日志更新。
        let (model, display) = if (model == "unknown"
            || is_orchestrator(&model)
            || worker_without_native)
            && fresh == 0
            && !recovered_only
        {
            let previous = tx
                .prepare_cached(
                    "SELECT model, COALESCE(request_model, model) FROM proxy_request_logs
                  WHERE request_id=?1 AND model!='unknown' AND data_source='agy_session'",
                )?
                .query_row([&id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .optional()?;
            match previous {
                Some((_, old_display))
                    if model == "unknown"
                        && native_ok
                        && prompt_by_step.get(&step).copied() == Some(old_display.as_str()) =>
                {
                    (model, display)
                }
                Some((old_model, old_display)) if model == "unknown" => (old_model, old_display),
                Some((old_model, old_display))
                    if worker_without_native
                        && ((is_orchestrator_worker(&old_display)
                            && !is_unresolved_worker_target(&old_model))
                            || (is_orchestrator(&old_display)
                                && old_model.starts_with("gemini-4-hydrogen"))) =>
                {
                    (old_model, display)
                }
                Some((old_model, old_display))
                    if !worker_without_native
                        && !is_orchestrator(&old_model)
                        && !is_orchestrator_worker(&old_model)
                        && orchestrator_mode(&old_display) == orchestrator_mode(&display) =>
                {
                    (old_model, old_display)
                }
                _ => (model, display),
            }
        } else {
            (model, display)
        };
        // 原生库记的是精确值；读不到时耗时记 0、首字记 NULL，和其它会话日志一样表示「没有计时」。
        let timing = timing_by_step.get(&step);
        let latency_ms = timing.map_or(0, |t| t.latency_ms);
        let first_token_ms = timing.map(|t| t.first_token_ms);
        // Fill missing attribution before pricing either source. Native generations
        // have stricter timing and model checks in backfill_native_generation.
        let metadata_changed = if fresh == 0 {
            let export = (!recovered_only).then_some(&display);
            let exported_timing = timing.filter(|_| !recovered_only);
            tx.prepare_cached(
                "UPDATE proxy_request_logs SET
                    provider_id=CASE WHEN provider_id='_agy_session' AND ?2!='' THEN ?2 ELSE provider_id END,
                    created_at=CASE WHEN created_at=0 AND ?3>0 THEN ?3 ELSE created_at END,
                    request_model=COALESCE(?4,request_model),
                    latency_ms=CASE WHEN ?5>0 THEN ?5 ELSE latency_ms END,
                    first_token_ms=COALESCE(?6,first_token_ms)
                 WHERE request_id=?1 AND data_source='agy_session' AND (
                    (provider_id='_agy_session' AND ?2 NOT IN ('','_agy_session'))
                    OR (created_at=0 AND ?3>0) OR (?4 IS NOT NULL AND request_model IS NOT ?4)
                    OR (?5>0 AND latency_ms!=?5) OR (?6 IS NOT NULL AND first_token_ms IS NOT ?6))",
            )?
            .execute(params![
                id, provider_id, created_at, export,
                exported_timing.map(|t| t.latency_ms),
                exported_timing.map(|t| t.first_token_ms),
            ])? > 0
        } else {
            false
        };
        if fresh == 0 && recovered_only {
            let changed =
                backfill_native_generation(&tx, &mut pricing_cache, &id, &model, &display, timing)?
                    || metadata_changed;
            imported += u32::from(changed);
            skipped += u32::from(!changed);
            continue;
        }
        let [input_cost, output_cost, cache_cost, write_cost, total_cost] = costs(
            &tx,
            &mut pricing_cache,
            &model,
            [input, output, cache, write],
        );
        if fresh == 0 {
            // A missing price must not zero the bill for unchanged usage.
            let priced = pricing_cache.get(&model).is_some_and(Option::is_some);
            let retained_start = tx
                .prepare_cached(
                    "UPDATE proxy_request_logs SET model=?2,
                        input_tokens=?3, output_tokens=?4, cache_read_tokens=?5, cache_creation_tokens=?6,
                        input_cost_usd=?7, output_cost_usd=?8, cache_read_cost_usd=?9,
                        cache_creation_cost_usd=?10, total_cost_usd=?11
                     WHERE request_id=?1 AND data_source='agy_session' AND (
                        model!=?2 OR input_tokens!=?3 OR output_tokens!=?4
                        OR cache_read_tokens!=?5 OR cache_creation_tokens!=?6
                        OR (?12 AND pricing_tier IS NULL AND total_cost_usd!=?11))
                     RETURNING created_at",
                )?
                .query_row(
                    params![
                        id, model, input, output, cache, write, input_cost, output_cost,
                        cache_cost, write_cost, total_cost, priced,
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(started_at) = retained_start {
                Database::apply_session_peak_pricing(&tx, &id, &model, None, Some(started_at))?;
            }
            let changed = metadata_changed || retained_start.is_some();
            imported += u32::from(changed);
            skipped += u32::from(!changed);
            continue;
        }
        // Native agy was verified with a local mock: input excludes cache, output includes
        // thinking. Never subtract cache or add thinking a second time. Missing historical
        // models remain unknown and unpriced; never fall back to the active provider.
        // 路由模式下代理可能已经用同一个 ID 记了这一步（genai 请求，见 `proxy::providers::agy::
        // session_usage_id`）：以代理那份为准，这里不插；上面的 UPDATE 也只改会话导入的行。
        let inserted = tx.prepare_cached("INSERT OR IGNORE INTO proxy_request_logs (
            request_id,provider_id,app_type,model,request_model,input_tokens,output_tokens,
            cache_read_tokens,cache_creation_tokens,input_cost_usd,output_cost_usd,
            cache_read_cost_usd,cache_creation_cost_usd,total_cost_usd,latency_ms,first_token_ms,status_code,
            session_id,provider_type,is_streaming,cost_multiplier,created_at,data_source,input_token_semantics
        ) VALUES (?1,?18,'agy',?2,?10,?3,?4,?5,?6,?11,?12,?13,?14,?15,?16,?17,200,?7,'agy_session',1,'1',?8,'agy_session',?9)")?
        .execute(params![id, model, input, output, cache, write, session, created_at, INPUT_TOKEN_SEMANTICS_FRESH, display, input_cost, output_cost, cache_cost, write_cost, total_cost, latency_ms, first_token_ms, provider_id])?;
        if inserted > 0 {
            Database::apply_session_peak_pricing(&tx, &id, &model, None, Some(created_at))?;
        }
        imported += inserted as u32;
        skipped += u32::from(inserted == 0);
    }
    if let Some(cursor) = sync_cursor {
        let parser_state = native_ok.then_some(cursor.native_state);
        tx.prepare_cached(
            "INSERT OR REPLACE INTO session_log_sync
                 (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, parser_state)
             VALUES (?1, ?2, 0, unixepoch(), ?3, ?4)",
        )?
        .execute(params![
            cursor.key,
            cursor.modified,
            cursor.size,
            parser_state,
        ])?;
    }
    tx.commit()?;
    if removed > 0 && imported == 0 {
        crate::usage_events::notify_log_recorded();
    }
    Ok((imported, skipped))
}

/// A generation can arrive after its step, even after the export is gone. Only fill
/// missing evidence on retained session rows; the stored counts may come from JSONL.
fn backfill_native_generation(
    conn: &rusqlite::Connection,
    pricing_cache: &mut HashMap<String, Option<ModelPricing>>,
    id: &str,
    model: &str,
    display: &str,
    timing: Option<&native_models::Timing>,
) -> Result<bool, AppError> {
    // Zero is valid for the first token. Keep partial timings internally consistent.
    let mut timed = false;
    if let Some(timing) = timing {
        timed = conn
            .prepare_cached(
                "UPDATE proxy_request_logs SET
                    latency_ms=CASE WHEN latency_ms=0 THEN ?2 ELSE latency_ms END,
                    first_token_ms=COALESCE(first_token_ms,?3)
                 WHERE request_id=?1 AND data_source='agy_session'
                   AND (latency_ms=0 OR first_token_ms IS NULL)
                   AND (latency_ms=0 OR latency_ms>=?3)
                   AND (first_token_ms IS NULL OR first_token_ms<=?2)",
            )?
            .execute(params![id, timing.latency_ms, timing.first_token_ms])?
            > 0;
    }
    if is_unresolved_worker_target(model) {
        return Ok(timed);
    }
    // A timing-only change must not reprice an already identified response.
    let retained = conn
        .prepare_cached(
            "SELECT input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens,
                    input_cost_usd='0' AND output_cost_usd='0' AND cache_read_cost_usd='0'
                    AND cache_creation_cost_usd='0' AND total_cost_usd='0', created_at
             FROM proxy_request_logs
             WHERE request_id=?1 AND data_source='agy_session' AND model='unknown'",
        )?
        .query_row([id], |r| {
            Ok((
                [r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?],
                r.get::<_, bool>(4)?,
                r.get(5)?,
            ))
        })
        .optional()?;
    let Some((tokens, unpriced, created_at)) = retained else {
        return Ok(timed);
    };
    let [input, output, read, write, total] = if unpriced {
        costs(conn, pricing_cache, model, tokens).map(Some)
    } else {
        Default::default()
    };
    conn.prepare_cached(
        "UPDATE proxy_request_logs SET model=?2,
            request_model=CASE WHEN request_model IS NULL OR request_model='unknown'
                               THEN ?3 ELSE request_model END,
            input_cost_usd=COALESCE(?4,input_cost_usd), output_cost_usd=COALESCE(?5,output_cost_usd),
            cache_read_cost_usd=COALESCE(?6,cache_read_cost_usd),
            cache_creation_cost_usd=COALESCE(?7,cache_creation_cost_usd),
            total_cost_usd=COALESCE(?8,total_cost_usd)
         WHERE request_id=?1 AND data_source='agy_session' AND model='unknown'",
    )?
    .execute(params![
        id, model, display, input, output, read, write, total
    ])?;
    if unpriced {
        Database::apply_session_peak_pricing(conn, id, model, None, Some(created_at))?;
    }
    Ok(true)
}

/// Steps that need nothing more from the native database for timing: imported with a
/// timing already, or imported and since pruned (the tombstone forbids re-importing them).
/// Also returns the pruned subset on its own. Keeps steady-state syncs from reopening
/// every conversation database.
fn steps_with_timing(
    db: &Database,
    session: &str,
    rows: &[&Value],
) -> Result<(HashSet<u64>, HashSet<u64>), AppError> {
    let conn = lock_conn!(db.conn);
    let mut query = conn.prepare(
        "SELECT EXISTS(SELECT 1 FROM session_usage_dedup
                       WHERE data_source='agy_session' AND request_id=?1),
                EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id=?1),
                EXISTS(SELECT 1 FROM proxy_request_logs
                       WHERE request_id=?1 AND latency_ms<=0)",
    )?;
    let (mut settled, mut pruned) = (HashSet::new(), HashSet::new());
    for step in rows
        .iter()
        .filter(|row| row["type"] == "PLANNER_RESPONSE" && row["status"] == "DONE")
        .filter_map(|row| row["step_index"].as_u64())
    {
        let (imported, detail, untimed) =
            query.query_row([format!("agy:{session}:{step}")], |r| {
                Ok((
                    r.get::<_, bool>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })?;
        if imported && !untimed {
            settled.insert(step);
        }
        if imported && !detail {
            pruned.insert(step);
        }
    }
    Ok((settled, pruned))
}

fn known_model(row: &Value) -> Option<&str> {
    row["model"]
        .as_str()
        .filter(|model| !model.trim().is_empty() && !model.eq_ignore_ascii_case("unknown"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[serial_test::serial]
    fn sync_agy_usage_recovers_completed_steps_missing_from_the_export() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let home = crate::test_support::TestHome::new();
        let root = home.path().join(".gemini/antigravity-cli");
        let conversations = root.join("conversations");
        let logs = root.join("brain/partial/.system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(&conversations).unwrap();
        let transcript = logs.join("transcript_full.jsonl");
        let exported = json!({
            "step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
            "input_tokens": 21, "output_tokens": 3
        });
        std::fs::write(&transcript, format!("{exported}\n")).unwrap();

        let native = native_models::write_test_database(
            &conversations.join("partial.db"),
            &[
                (1, 0, "gemini-4-argon"),
                (2, 1, "gemini-4-argon"),
                (3, 2, "gemini-4-argon"),
                (4, 3, "gemini-4-argon"),
                (5, 4, "gemini-4-argon"),
            ],
        );
        for (step, generation, status, origin) in [
            (1, 0, 3, ""),
            (2, 1, 3, ""),
            (3, 2, 2, ""),
            (4, 3, 3, "21b06a6b-4e97-41ba-8b29-84dbc4ee6880"),
            (5, 4, 3, ""),
        ] {
            native_models::set_test_step_usage(&native, step, generation, status, origin);
        }
        drop(native);
        let native_only = native_models::write_test_database(
            &conversations.join("native-only.db"),
            &[(1, 0, "gemini-4-argon")],
        );
        native_models::set_test_step_usage(&native_only, 1, 0, 3, "");
        drop(native_only);

        let db = Database::memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO session_usage_dedup (data_source,request_id,semantic_id,has_entry_id)
             VALUES ('agy_session','agy:partial:5','agy:partial:5',1)",
                [],
            )
            .unwrap();
        let first = sync_agy_usage(&db).unwrap();
        assert_eq!(
            (first.files_scanned, first.imported, first.skipped),
            (2, 3, 1)
        );
        assert!(first.errors.is_empty());
        assert_eq!(first.deferred_files, 0);
        let counts = |id: &str| -> (String, i64, i64, i64, i64) {
            db.conn.lock().unwrap().query_row(
                "SELECT model,input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens
                 FROM proxy_request_logs WHERE request_id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            ).unwrap()
        };
        assert_eq!(counts("agy:partial:1").1, 21);
        let expected = ("gemini-4-argon".into(), 60, 7, 20, 8);
        assert_eq!(counts("agy:partial:2"), expected);
        assert_eq!(counts("agy:native-only:1"), expected);
        assert_eq!(sync_agy_usage(&db).unwrap().imported, 0);

        let late = json!({
            "step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE",
            "input_tokens": 63, "output_tokens": 7
        });
        std::fs::write(&transcript, format!("{exported}\n{late}\n")).unwrap();
        assert_eq!(sync_agy_usage(&db).unwrap().imported, 1);
        assert_eq!(counts("agy:partial:2").1, 63);
        assert_eq!(sync_agy_usage(&db).unwrap().imported, 0);
        let total: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(total, 3);
    }

    #[test]
    fn historical_responses_without_tokens_are_filled_from_their_own_step_counters() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("brain/history/.system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        let transcript = logs.join("transcript_full.jsonl");
        let rows = [
            json!({"step_index":0,"type":"USER_INPUT","content":"<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from None to Gemini 3.8 Flash (High).\n</USER_SETTINGS_CHANGE>"}),
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE"}),
            json!({"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":0,"output_tokens":0}),
            // No native counters: still skipped.
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE"}),
            // Transcript counts win over native counters.
            json!({"step_index":4,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":7,"output_tokens":3}),
            // Copied from another session by a fork: counted there, not here.
            json!({"step_index":5,"type":"PLANNER_RESPONSE","status":"DONE"}),
        ];
        let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
        std::fs::write(&transcript, text).unwrap();
        // Steps 1 and 2 share a generation; each keeps only its own counters.
        let native = native_models::write_test_database(
            &dir.path().join("conversations/history.db"),
            &[
                (1, 0, "gemini-4-argon"),
                (2, 1, "gemini-4-argon"),
                (3, 2, "gemini-4-argon"),
                (4, 3, "gemini-4-argon"),
                (5, 4, "gemini-4-argon"),
            ],
        );
        for (step, generation, origin) in [
            (1, 0, ""),
            (2, 0, ""),
            (4, 3, ""),
            (5, 4, "21b06a6b-4e97-41ba-8b29-84dbc4ee6880"),
        ] {
            native_models::set_test_step_usage(&native, step, generation, 3, origin);
        }
        drop(native);

        let db = Database::memory().unwrap();
        let sync = || {
            sync_agy_usage_from_files(&db, vec![("history".into(), transcript.clone())]).unwrap()
        };
        assert_eq!(sync().imported, 3);
        {
            let conn = db.conn.lock().unwrap();
            let get = |step: u64| -> (String, i64, i64, i64, i64) {
                conn.query_row(
                    "SELECT model,input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens
                     FROM proxy_request_logs WHERE request_id=?1",
                    [format!("agy:history:{step}")],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .unwrap()
            };
            let filled = ("gemini-3.8-flash-high".to_string(), 60, 7, 20, 8);
            assert_eq!(get(1), filled);
            assert_eq!(get(2), filled);
            let kept = get(4);
            assert_eq!((kept.1, kept.2, kept.3, kept.4), (7, 3, 0, 0));
            // A cursor written by the previous parser must not hide the history.
            conn.execute_batch(
                "UPDATE session_log_sync SET parser_state=replace(parser_state,'v9:','v8:');
                 DELETE FROM proxy_request_logs WHERE request_id='agy:history:1';
                 DELETE FROM session_usage_dedup WHERE request_id='agy:history:1';",
            )
            .unwrap();
        }
        assert_eq!(sync().imported, 1);
        assert_eq!(sync().imported, 0);
    }

    #[test]
    fn native_models_backfill_unknown_rows_without_changing_tokens_or_deduplication() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        let source = dir
            .path()
            .join("brain/subagent/.system_generated/logs/transcript_full.jsonl");
        let path = dir.path().join("conversations/subagent.db");
        let db = Database::memory().unwrap();
        let mut rows = vec![
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":80,"output_tokens":12,"cache_read_tokens":20}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","model":"unknown","input_tokens":100,"output_tokens":5}),
        ];
        assert_eq!(
            import_records(&db, "subagent", &rows, Some(&source)).unwrap(),
            (2, 0)
        );
        let native = native_models::write_test_database(
            &path,
            &[(1, 0, "gemini-4-argon"), (3, 7, "gemini-3.8-flash-tiered")],
        );
        assert_eq!(
            import_records(&db, "subagent", &rows, Some(&source)).unwrap(),
            (2, 0)
        );
        assert_eq!(
            import_records(&db, "subagent", &rows, Some(&source)).unwrap(),
            (0, 2)
        );
        {
            let conn = db.conn.lock().unwrap();
            let got = conn
                .query_row(
                    "SELECT model,input_tokens,output_tokens,cache_read_tokens,total_cost_usd
                 FROM proxy_request_logs WHERE request_id='agy:subagent:1'",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, String>(4)?,
                        ))
                    },
                )
                .unwrap();
            assert_eq!(
                (&*got.0, got.1, got.2, got.3),
                ("gemini-4-argon", 80, 12, 20)
            );
            assert!(got.4.parse::<f64>().unwrap() > 0.0);
            let flash: (String, String) = conn.query_row(
                "SELECT model,total_cost_usd FROM proxy_request_logs WHERE request_id='agy:subagent:3'", [],
                |r| Ok((r.get(0)?,r.get(1)?)),
            ).unwrap();
            assert_eq!(
                flash,
                ("gemini-3.8-flash-tiered".into(), "0.00009375".into())
            );
        }
        // A missing native table must not erase recovered names or block newer counters.
        native.execute_batch("DROP TABLE gen_metadata").unwrap();
        rows[0]["input_tokens"] = json!(90);
        assert_eq!(
            import_records(&db, "subagent", &rows, Some(&source)).unwrap(),
            (1, 1)
        );
        {
            let conn = db.conn.lock().unwrap();
            let got: (String, i64) = conn.query_row(
                "SELECT model,input_tokens FROM proxy_request_logs WHERE request_id='agy:subagent:1'", [],
                |r| Ok((r.get(0)?,r.get(1)?)),
            ).unwrap();
            assert_eq!(got, ("gemini-4-argon".into(), 90));
            conn.execute("DELETE FROM proxy_request_logs", []).unwrap();
        }
        assert_eq!(
            import_records(&db, "subagent", &rows, Some(&source)).unwrap(),
            (0, 2)
        );
        assert_eq!(
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn native_only_late_generation_fills_gaps_using_retained_counts() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("late.db");
        let db = Database::memory().unwrap();
        // Steps 2 and 3 were exported before the transcript disappeared.
        let rows = [
            json!({"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":21,"output_tokens":3,"cache_read_tokens":5,"cache_write_tokens":2}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":11,"model":"explicit"}),
        ];
        assert_eq!(import_records(&db, "late", &rows, None).unwrap(), (2, 0));
        let entries: Vec<_> = (1..=5).map(|i| (i, i as u64, "")).collect();
        let native = native_models::write_test_database(&path, &entries);
        for step in 1..=5 {
            // All five steps reference the same generation, initially absent.
            native_models::set_test_step_usage(&native, step, 0, 3, "");
        }
        let sync = || {
            let r = sync_agy_usage_from_files(&db, vec![("late".into(), path.clone())]).unwrap();
            assert!(r.errors.is_empty(), "{:?}", r.errors);
            assert_eq!(r.deferred_files, 0);
            (r.imported, r.skipped)
        };
        // Three new rows and two missing timestamps, even before generation 0 arrives.
        assert_eq!(sync(), (5, 0));
        db.conn.lock().unwrap().execute_batch(
            "UPDATE proxy_request_logs SET latency_ms=900 WHERE request_id='agy:late:2';
             UPDATE proxy_request_logs SET first_token_ms=0,total_cost_usd='1.25' WHERE request_id='agy:late:3';
             UPDATE proxy_request_logs SET data_source='proxy' WHERE request_id='agy:late:4';
             DELETE FROM proxy_request_logs WHERE request_id='agy:late:5';"
        ).unwrap();

        native
            .execute("INSERT INTO gen_metadata VALUES (0, X'')", [])
            .unwrap();
        native_models::set_test_generation(
            &native,
            0,
            "Gemini 4 Argon",
            &native_models::test_timing(200, 300),
        );
        assert_eq!(sync(), (3, 2));
        // Force a second pass even though the generation is unchanged.
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM session_log_sync", [])
            .unwrap();
        assert_eq!(sync(), (0, 5));

        let conn = db.conn.lock().unwrap();
        let detail = |step: i64| -> Option<(String, String, i64, Option<i64>, String)> {
            conn.query_row(
                "SELECT model,request_model,latency_ms,first_token_ms,total_cost_usd
                 FROM proxy_request_logs WHERE request_id=?1",
                [format!("agy:late:{step}")],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .unwrap()
        };
        for (step, tokens, latency) in [(1, [60, 7, 20, 8], 500), (2, [21, 3, 5, 2], 900)] {
            let expected = costs(&conn, &mut HashMap::new(), "gemini-4-argon", tokens);
            assert_ne!(expected[4], "0");
            assert_eq!(
                detail(step).unwrap(),
                (
                    "gemini-4-argon".into(),
                    "Gemini 4 Argon".into(),
                    latency,
                    Some(200),
                    expected[4].clone()
                )
            );
            let counts: [i64; 4] = conn
                .query_row(
                    "SELECT input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens
                 FROM proxy_request_logs WHERE request_id=?1",
                    [format!("agy:late:{step}")],
                    |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
                )
                .unwrap();
            assert_eq!(counts, tokens);
        }
        assert_eq!(
            detail(3).unwrap(),
            (
                "explicit".into(),
                "explicit".into(),
                500,
                Some(0),
                "1.25".into()
            )
        );
        assert_eq!(
            detail(4).unwrap(),
            ("unknown".into(), "unknown".into(), 0, None, "0".into())
        );
        assert_eq!(detail(5), None);
    }

    #[test]
    fn native_models_do_not_replace_explicit_models_or_selection_events() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        let source = dir
            .path()
            .join("brain/session/.system_generated/logs/transcript_full.jsonl");
        native_models::write_test_database(
            &dir.path().join("conversations/session.db"),
            &[
                (1, 0, "gemini-3.8-flash-tiered"),
                (3, 1, "gemini-3.8-flash-tiered"),
            ],
        );
        let db = Database::memory().unwrap();
        let rows = vec![
            json!({"step_index":0,"type":"USER_INPUT","content":"changed setting `Model Selection` from None to Gemini 4 Argon (Medium). No need to comment"}),
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10,"model":"explicit-model"}),
        ];
        assert_eq!(
            import_records(&db, "session", &rows, Some(&source)).unwrap(),
            (2, 0)
        );
        let conn = db.conn.lock().unwrap();
        for (id, expected) in [
            ("agy:session:1", "gemini-4-argon-medium"),
            ("agy:session:3", "explicit-model"),
        ] {
            let model: String = conn
                .query_row(
                    "SELECT model FROM proxy_request_logs WHERE request_id=?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(model, expected);
        }
    }

    #[test]
    fn native_tiered_ids_share_the_model_selection_bucket_and_price() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        let source = dir
            .path()
            .join("brain/acp/.system_generated/logs/transcript_full.jsonl");
        let native = native_models::write_test_database(
            &dir.path().join("conversations/acp.db"),
            &[(1, 0, "gemini-4-argon"), (2, 1, "gemini-4-argon")],
        );
        native_models::set_test_generation(
            &native,
            0,
            "gemini-4-argon",
            &native_models::test_model_id("gemini-4-argon-medium"),
        );
        // Older builds may store the display name in field 21.
        native_models::set_test_generation(
            &native,
            1,
            "gemini-4-argon",
            &native_models::test_model_id("Gemini 4 Argon (Medium)"),
        );
        let db = Database::memory().unwrap();
        let rows = vec![
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":1000}),
            json!({"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":1000}),
        ];
        assert_eq!(
            import_records(&db, "acp", &rows, Some(&source)).unwrap(),
            (2, 0)
        );
        let conn = db.conn.lock().unwrap();
        for (id, request_model) in [
            ("agy:acp:1", "gemini-4-argon-medium"),
            ("agy:acp:2", "Gemini 4 Argon (Medium)"),
        ] {
            let got: (String, String, String) = conn
                .query_row(
                    "SELECT model,request_model,total_cost_usd FROM proxy_request_logs WHERE request_id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!((&*got.0, &*got.1), ("gemini-4-argon-medium", request_model));
            assert!(got.2.parse::<f64>().unwrap() > 0.0);
        }
    }

    #[test]
    fn native_flash_tiered_subagent_generations_are_priced_without_losing_provenance() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        let source = dir
            .path()
            .join("brain/browser-subagent/.system_generated/logs/transcript_full.jsonl");
        let _native = native_models::write_test_database(
            &dir.path().join("conversations/browser-subagent.db"),
            &[
                (1, 0, "gemini-3.8-flash-tiered"),
                (3, 1, "gemini-3.7-flash-tiered"),
                (5, 2, "gemini-3.1-flash-tiered"),
            ],
        );
        let db = Database::memory().unwrap();
        let rows = vec![
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":1_000_000,"output_tokens":100_000,"cache_read_tokens":1_000_000}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":1_000_000,"output_tokens":100_000,"cache_read_tokens":1_000_000}),
            json!({"step_index":5,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":1_000_000,"output_tokens":100_000,"cache_read_tokens":1_000_000}),
        ];
        assert_eq!(
            import_records(&db, "browser-subagent", &rows, Some(&source)).unwrap(),
            (3, 0)
        );
        assert_eq!(
            import_records(&db, "browser-subagent", &rows, Some(&source)).unwrap(),
            (0, 3)
        );
        let conn = db.conn.lock().unwrap();
        for (id, expected_model, expected_cost) in [
            ("agy:browser-subagent:1", "gemini-3.8-flash-tiered", "1.2"),
            ("agy:browser-subagent:3", "gemini-3.7-flash-tiered", "1.2"),
            ("agy:browser-subagent:5", "gemini-3.1-flash-tiered", "0"),
        ] {
            let (model, request_model, cost): (String, String, String) = conn
                .query_row(
                    "SELECT model,request_model,total_cost_usd FROM proxy_request_logs WHERE request_id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(model, expected_model);
            assert_eq!(request_model, expected_model);
            assert_eq!(
                cost.parse::<rust_decimal::Decimal>().unwrap(),
                expected_cost.parse::<rust_decimal::Decimal>().unwrap()
            );
        }
    }

    #[test]
    fn hydrogen_tiered_native_and_explicit_models_are_priced() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        let source = dir
            .path()
            .join("brain/tiered/.system_generated/logs/transcript_full.jsonl");
        let native = native_models::write_test_database(
            &dir.path().join("conversations/tiered.db"),
            &[(1, 0, "gemini-4-hydrogen")],
        );
        native_models::set_test_generation(
            &native,
            0,
            "gemini-4-hydrogen",
            &native_models::test_model_id("gemini-4-hydrogen-tiered-high"),
        );
        let db = Database::memory().unwrap();
        let rows = vec![
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":1_000_000,"output_tokens":100_000,"cache_read_tokens":1_000_000}),
            json!({"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-hydrogen-tiered-high","input_tokens":1_000_000,"output_tokens":100_000,"cache_read_tokens":1_000_000}),
        ];
        assert_eq!(
            import_records(&db, "tiered", &rows, Some(&source)).unwrap(),
            (2, 0)
        );
        assert_eq!(
            import_records(&db, "tiered", &rows, Some(&source)).unwrap(),
            (0, 2)
        );
        let conn = db.conn.lock().unwrap();
        for id in ["agy:tiered:1", "agy:tiered:2"] {
            let row: (String, String, String, i64, i64, i64) = conn
                .query_row(
                    "SELECT model, request_model, total_cost_usd, input_tokens, output_tokens,
                        cache_read_tokens FROM proxy_request_logs WHERE request_id=?1",
                    [id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .unwrap();
            assert_eq!(row.0, "gemini-4-hydrogen-tiered-high");
            assert_eq!(row.1, "gemini-4-hydrogen-tiered-high");
            assert_eq!(
                row.2.parse::<rust_decimal::Decimal>().unwrap(),
                "2.325".parse::<rust_decimal::Decimal>().unwrap()
            );
            assert_eq!((row.3, row.4, row.5), (1_000_000, 100_000, 1_000_000));
        }
    }

    #[test]
    fn native_timing_fills_latency_and_first_token_and_backfills_untimed_rows() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        let source = dir
            .path()
            .join("brain/timed/.system_generated/logs/transcript_full.jsonl");
        let db = Database::memory().unwrap();
        let rows = vec![
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-argon-high","input_tokens":4988,"output_tokens":257}),
            json!({"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-argon-high","input_tokens":2483,"output_tokens":4145}),
        ];
        let timing = |conn: &rusqlite::Connection, step: u64| -> (i64, Option<i64>) {
            conn.query_row(
                "SELECT latency_ms, first_token_ms FROM proxy_request_logs WHERE request_id=?1",
                [format!("agy:timed:{step}")],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        // Imported before the native database existed (or by an older build): no timing.
        assert_eq!(
            import_records(&db, "timed", &rows[..1], Some(&source)).unwrap(),
            (1, 0)
        );
        assert_eq!(timing(&db.conn.lock().unwrap(), 1), (0, None));

        let native = native_models::write_test_database(
            &dir.path().join("conversations/timed.db"),
            &[(1, 0, "gemini-4-argon"), (2, 1, "gemini-4-argon")],
        );
        for (generation, wait, stream) in [(0, 5220, 435), (1, 3100, 41_500)] {
            native_models::set_test_generation(
                &native,
                generation,
                "gemini-4-argon",
                &native_models::test_timing(wait, stream),
            );
        }
        // Step 1 is backfilled, step 2 arrives with its timing; explicit models stay put.
        assert_eq!(
            import_records(&db, "timed", &rows, Some(&source)).unwrap(),
            (2, 0)
        );
        {
            let conn = db.conn.lock().unwrap();
            assert_eq!(timing(&conn, 1), (5655, Some(5220)));
            assert_eq!(timing(&conn, 2), (44_600, Some(3100)));
            let model: String = conn
                .query_row(
                    "SELECT model FROM proxy_request_logs WHERE request_id='agy:timed:2'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(model, "gemini-4-argon-high");
        }
        assert_eq!(
            import_records(&db, "timed", &rows, Some(&source)).unwrap(),
            (0, 2)
        );
        // An unreadable native database never erases stored timing.
        native.execute_batch("DROP TABLE gen_metadata").unwrap();
        let mut rewritten = rows.clone();
        rewritten[0]["output_tokens"] = json!(300);
        assert_eq!(
            import_records(&db, "timed", &rewritten, Some(&source)).unwrap(),
            (1, 1)
        );
        assert_eq!(timing(&db.conn.lock().unwrap(), 1), (5655, Some(5220)));
    }

    #[test]
    fn agy_native_fixture_preserves_fresh_input_and_combined_thinking_output() {
        let db = Database::memory().unwrap();
        let rows = include_str!("../../../tests/fixtures/sessions/agy.jsonl")
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect::<Vec<Value>>();
        assert_eq!(import_records(&db, "fixture", &rows, None).unwrap(), (1, 0));
        let conn = db.conn.lock().unwrap();
        let got=conn.query_row("SELECT input_tokens,output_tokens,cache_read_tokens,input_token_semantics FROM proxy_request_logs",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?))).unwrap();
        assert_eq!(got, (80, 12, 20, INPUT_TOKEN_SEMANTICS_FRESH));
    }

    #[test]
    fn agy_rewritten_counters_update_retained_rows_without_reimporting_pruned_rows() {
        let db = Database::memory().unwrap();
        let mut row =
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10});
        assert_eq!(
            import_records(&db, "s", &[row.clone()], None).unwrap(),
            (1, 0)
        );
        row["input_tokens"] = json!(20);
        assert_eq!(
            import_records(&db, "s", &[row.clone()], None).unwrap(),
            (1, 0)
        );
        assert_eq!(import_records(&db, "s", &[row], None).unwrap(), (0, 1));
        assert_eq!(
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT input_tokens FROM proxy_request_logs", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            20
        );
    }

    #[test]
    fn agy_usage_is_exact_deduplicated_and_survives_retention() {
        let db = Database::memory().unwrap();
        let rows = vec![
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":11830,"output_tokens":137,"cache_read_tokens":25}),
        ];
        assert_eq!(import_records(&db, "session", &rows, None).unwrap(), (1, 0));
        assert_eq!(import_records(&db, "session", &rows, None).unwrap(), (0, 1));
        let conn = db.conn.lock().unwrap();
        let got = conn.query_row("SELECT input_tokens,output_tokens,cache_read_tokens,model FROM proxy_request_logs WHERE app_type='agy'", [], |r| Ok((r.get::<_,i64>(0)?, r.get::<_,i64>(1)?, r.get::<_,i64>(2)?, r.get::<_,String>(3)?))).unwrap();
        assert_eq!(got, (11830, 137, 25, "unknown".into()));
        conn.execute("DELETE FROM proxy_request_logs", []).unwrap();
        drop(conn);
        assert_eq!(import_records(&db, "session", &rows, None).unwrap(), (0, 1));
        assert_eq!(import_records(&db, "other", &rows, None).unwrap(), (1, 0));
    }

    #[test]
    fn effort_variant_steps_store_the_base_model() {
        let db = Database::memory().unwrap();
        // 实测 agy 1.5.20：选了变体，会话日志的 `model` 就是带标记的 ID
        let rows = vec![
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-3.5-flash@high","input_tokens":1000,"output_tokens":7}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","model":"claude-sonnet-4@20250514","input_tokens":1000,"output_tokens":7}),
        ];
        assert_eq!(import_records(&db, "v", &rows, None).unwrap(), (2, 0));
        let conn = db.conn.lock().unwrap();
        let got = conn
            .prepare("SELECT model, request_model FROM proxy_request_logs ORDER BY request_id")
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            got,
            vec![
                (
                    "gemini-3.5-flash".to_string(),
                    "gemini-3.5-flash@high".to_string()
                ),
                // 不是 CC Switch 档位的 `@` 段原样保留
                (
                    "claude-sonnet-4@20250514".to_string(),
                    "claude-sonnet-4@20250514".to_string()
                ),
            ]
        );
    }

    #[test]
    #[serial_test::serial]
    fn late_models_use_the_retained_request_time_for_peak_pricing() {
        let _home = crate::test_support::TestHome::new();
        let db = Database::memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                r#"INSERT INTO providers (id, app_type, name, settings_config, meta)
                   VALUES ('ds','agy','DeepSeek','{"url":"https://api.deepseek.com"}','{}')"#,
            )
            .unwrap();
        let assert_price = |id: &str, expected: &str| {
            let conn = db.conn.lock().unwrap();
            let (tier, cost): (String, String) = conn
                .query_row(
                    "SELECT pricing_tier, total_cost_usd FROM proxy_request_logs WHERE request_id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(tier, "off_peak");
            assert_eq!(
                cost.parse::<rust_decimal::Decimal>().unwrap(),
                expected.parse::<rust_decimal::Decimal>().unwrap()
            );
        };
        let mut row = json!({
            "step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
            "input_tokens": 1_000_000, "created_at": "2026-12-21T08:00:00+08:00"
        });
        let sync = |session, row: &Value| {
            import_records(&db, session, std::slice::from_ref(row), None).unwrap()
        };
        assert_eq!(sync("export", &row), (1, 0));
        assert_eq!(sync("native", &row), (1, 0));

        // The rewrite carries a peak-hour timestamp, but the request was off-peak.
        row["model"] = json!("deepseek-flash");
        row["created_at"] = json!("2026-12-21T10:00:00+08:00");
        assert_eq!(sync("export", &row), (1, 0));
        assert_price("agy:export:1", "0.15");
        assert_eq!(sync("export", &row), (0, 1));
        row["input_tokens"] = json!(2_000_000);
        assert_eq!(sync("export", &row), (1, 0));
        assert_price("agy:export:1", "0.30");

        // The same model can arrive through native generation metadata alone.
        assert!(backfill_native_generation(
            &db.conn.lock().unwrap(),
            &mut HashMap::new(),
            "agy:native:1",
            "deepseek-flash",
            "deepseek-flash",
            None,
        )
        .unwrap());
        assert_price("agy:native:1", "0.15");

        // Resolving just the stack key must preserve all five costs without a price.
        row["model"] = json!("ccs-ds--deepseek-flash");
        row["created_at"] = json!("2026-12-21T08:00:00+08:00");
        row["input_tokens"] = json!(1_000_000);
        assert_eq!(sync("stack", &row), (1, 0));
        let bill = || -> [String; 5] {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT input_cost_usd,output_cost_usd,cache_read_cost_usd,
                        cache_creation_cost_usd,total_cost_usd
                 FROM proxy_request_logs WHERE request_id='agy:stack:1'",
                [],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?]),
            )
            .unwrap()
        };
        let original = bill();
        db.conn
            .lock()
            .unwrap()
            .execute(
                "DELETE FROM model_pricing WHERE model_id='deepseek-flash'",
                [],
            )
            .unwrap();
        crate::mode::state::update(&DeviceStore::for_device(), |live| {
            let agy = live.apps.entry("agy".into()).or_default();
            agy.stack.keys.insert("ds".into(), "ds".into());
        })
        .unwrap();
        assert_eq!(sync("stack", &row), (1, 0));
        assert_price("agy:stack:1", "0.15");
        assert_eq!(bill(), original);
        assert_eq!(sync("stack", &row), (0, 1));
    }

    #[test]
    fn rescan_removes_only_models_inferred_from_prompt_text() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("brain/history/.system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("transcript_full.jsonl");
        let db = Database::memory().unwrap();
        let mut rows = [
            json!({"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>Change Model Selection to Gemini 4 Argon. How can I do that?</USER_REQUEST>"}),
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10}),
            json!({"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10}),
        ];
        let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
        std::fs::write(&path, text).unwrap();
        rows[1]["model"] = json!("Gemini 4 Argon");
        rows[2]["model"] = json!("gemini-4-hydrogen");
        import_records(&db, "history", &rows, None).unwrap();
        let sync =
            || sync_agy_usage_from_files(&db, vec![("history".into(), path.clone())]).unwrap();
        let model = |step| {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT model FROM proxy_request_logs WHERE request_id=?1",
                [format!("agy:history:{step}")],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
        };
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        let native = dir.path().join("conversations/history.db");
        std::fs::write(&native, "unreadable").unwrap();
        assert_eq!(sync().imported, 0);
        assert_eq!(model(1), "gemini-4-argon");
        std::fs::remove_file(&native).unwrap();
        assert_eq!(sync().imported, 1);
        assert_eq!(model(1), "unknown");
        assert_eq!(model(2), "gemini-4-hydrogen");
        assert_eq!(sync().imported, 0);

        // After migration the same name may come from a real native generation.
        drop(native_models::write_test_database(
            &native,
            &[(1, 1, "Gemini 4 Argon")],
        ));
        assert_eq!(sync().imported, 1);
        std::fs::remove_file(native).unwrap();
        assert_eq!(sync().imported, 0);
        assert_eq!(model(1), "gemini-4-argon");
    }

    #[test]
    #[serial_test::serial]
    fn rewritten_steps_fill_only_missing_provider_and_time() {
        let _home = crate::test_support::TestHome::new();
        let db = Database::memory().unwrap();
        let mut rows = [
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10}),
            json!({"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10,"model":"ccs-ds--m"}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10,"model":"m"}),
        ];
        let sync = |rows: &[Value]| import_records(&db, "late", rows, None).unwrap();
        let register = |provider: &str| {
            crate::mode::state::update(&DeviceStore::for_device(), |live| {
                let agy = live.apps.entry("agy".to_string()).or_default();
                agy.stack.keys.insert("ds".into(), provider.into());
            })
            .unwrap();
        };
        let metadata = |step: u64| -> (String, i64) {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT provider_id, created_at FROM proxy_request_logs WHERE request_id=?1",
                [format!("agy:late:{step}")],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(sync(&rows), (3, 0));
        assert_eq!(metadata(1), ("_agy_session".into(), 0));

        // Two more steps lose their export before the stack key is registered.
        let mut native_rows = rows[..2].to_vec();
        native_rows[0]["step_index"] = json!(4);
        native_rows[1]["step_index"] = json!(5);
        assert_eq!(sync(&native_rows), (2, 0));

        // A new model and time, a newly resolvable key alone, and a time alone.
        register("original");
        rows[0]["model"] = json!("ccs-ds--m");
        rows[0]["created_at"] = json!(1_700_000_000);
        rows[2]["created_at"] = json!(1_700_000_001_000_i64);
        let result = sync(&rows);
        assert_eq!(metadata(1), ("original".into(), 1_700_000_000));
        assert_eq!(metadata(2), ("original".into(), 0));
        assert_eq!(metadata(3), ("_agy_session".into(), 1_700_000_001));
        assert_eq!(result, (3, 0));
        assert_eq!(sync(&rows), (0, 3));

        // Native timestamps and stack keys fill both unknown and known models.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("late.db");
        let native =
            native_models::write_test_database(&path, &[(4, 4, "ccs-ds--m"), (5, 5, "ccs-ds--m")]);
        for step in [4, 5] {
            native_models::set_test_step_usage(&native, step, step as u64, 3, "");
        }
        drop(native);
        let sync_native =
            || sync_agy_usage_from_files(&db, vec![("late".into(), path.clone())]).unwrap();
        assert_eq!(sync_native().imported, 2);
        assert_eq!(metadata(4), ("original".into(), 1_700_000_000));
        assert_eq!(metadata(5), ("original".into(), 1_700_000_000));
        assert_eq!(sync_native().imported, 0);

        // A later registry or timestamp change cannot reassign existing history.
        register("other");
        rows[0]["created_at"] = json!(1_800_000_000);
        rows[0]["input_tokens"] = json!(11);
        assert_eq!(sync(&rows), (1, 2));
        assert_eq!(metadata(1), ("original".into(), 1_700_000_000));
        assert_eq!(metadata(2), ("original".into(), 0));
    }

    /// 聚合模式选的成员模型（`ccs-<key>--<模型>`）：`model` 存上游名，供应商按 key 登记簿记成
    /// 那家（key 永不改指向）；登记簿里没有的 key 照旧记成会话导入。
    #[test]
    #[serial_test::serial]
    fn stacked_steps_are_attributed_to_the_member() {
        let _home = crate::test_support::TestHome::new();
        crate::mode::state::update(&DeviceStore::for_device(), |live| {
            let agy = live.apps.entry("agy".to_string()).or_default();
            agy.stack
                .keys
                .insert("ds".to_string(), "deepseek-row".to_string());
        })
        .unwrap();
        let db = Database::memory().unwrap();
        let rows = vec![
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","model":"ccs-ds--deepseek-flash@effort-max","input_tokens":1000,"output_tokens":7}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","model":"ccs-gone--m","input_tokens":1000,"output_tokens":7}),
        ];
        assert_eq!(import_records(&db, "s", &rows, None).unwrap(), (2, 0));
        let conn = db.conn.lock().unwrap();
        let got = conn
            .prepare("SELECT provider_id, model, request_model FROM proxy_request_logs ORDER BY request_id")
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            got,
            vec![
                (
                    "deepseek-row".to_string(),
                    "deepseek-flash".to_string(),
                    "ccs-ds--deepseek-flash@effort-max".to_string()
                ),
                (
                    "_agy_session".to_string(),
                    "m".to_string(),
                    "ccs-gone--m".to_string()
                ),
            ]
        );
    }

    /// 路由模式下代理和会话导入记的是同一步（`agy:<会话>:<步骤>`）：不论谁先到，都只剩一行，
    /// 以代理那份为准（带着路由那家的供应商），之后的导入也不改它。
    #[test]
    fn proxy_and_session_import_share_one_row_per_step() {
        use crate::proxy::usage::logger::UsageLogger;
        let db = Database::memory().unwrap();
        let proxy_log = |id: &str| {
            UsageLogger::new(&db)
                .log_with_calculation(
                    id.to_string(),
                    "packy".into(),
                    rust_decimal::Decimal::ONE,
                    "agy".into(),
                    "gemini-4-argon".into(),
                    "gemini-4-argon".into(),
                    "gemini-4-argon".into(),
                    TokenUsage {
                        input_tokens: 1000,
                        output_tokens: 50,
                        cache_read_tokens: 400,
                        ..Default::default()
                    },
                    900,
                    Some(300),
                    200,
                    None,
                    None,
                    true,
                )
                .unwrap()
        };
        let rows = vec![
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":600,"output_tokens":50,"cache_read_tokens":400}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":700,"output_tokens":60,"cache_read_tokens":400}),
        ];
        let rows_of = |db: &Database| {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("SELECT request_id, provider_id, data_source, input_tokens FROM proxy_request_logs ORDER BY request_id")
                .unwrap();
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
        };

        // 第 1 步代理先记；第 3 步会话先导入，代理后到
        proxy_log("agy:s:1");
        assert_eq!(import_records(&db, "s", &rows, None).unwrap(), (1, 1));
        proxy_log("agy:s:3");
        let expected = vec![
            (
                "agy:s:1".to_string(),
                "packy".to_string(),
                "proxy".to_string(),
                1000,
            ),
            (
                "agy:s:3".to_string(),
                "packy".to_string(),
                "proxy".to_string(),
                1000,
            ),
        ];
        assert_eq!(rows_of(&db), expected);

        // 会话日志改写了计数（重新导入）也不碰代理的行
        let mut rewritten = rows.clone();
        rewritten[0]["output_tokens"] = json!(99);
        rewritten[1]["output_tokens"] = json!(99);
        import_records(&db, "s", &rewritten, None).unwrap();
        assert_eq!(rows_of(&db), expected);
    }

    #[test]
    fn model_selection_change_labels_later_responses() {
        let db = Database::memory().unwrap();
        let rows = [
            json!({"step_index":0,"type":"USER_INPUT","status":"DONE","content":"The user changed setting `Model Selection` from None to Gemini 3.8 Flash (High). No need to comment"}),
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10,"output_tokens":5}),
        ];
        assert_eq!(import_records(&db, "models", &rows, None).unwrap(), (1, 0));
        let conn = db.conn.lock().unwrap();
        let model: String = conn
            .query_row(
                "SELECT model FROM proxy_request_logs WHERE app_type='agy'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(model, "gemini-3.8-flash-high");
    }

    #[test]
    fn model_selection_in_a_prompt_does_not_change_usage_attribution() {
        let db = Database::memory().unwrap();
        let rows = [
            json!({"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>Change Model Selection to Gemini 4 Hydrogen (XHigh).</USER_REQUEST>\n<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from None to Gemini 4 Carbon (High). No need to comment.\n</USER_SETTINGS_CHANGE>"}),
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10,"output_tokens":5}),
            json!({"step_index":2,"type":"USER_INPUT","content":"<USER_REQUEST>Explain Model Selection to me.</USER_REQUEST>"}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":10,"output_tokens":5}),
            json!({"step_index":4,"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-3.8-flash","input_tokens":10,"output_tokens":5}),
        ];
        assert_eq!(
            import_records(&db, "selection", &rows, None).unwrap(),
            (3, 0)
        );
        let conn = db.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT model, request_model FROM proxy_request_logs ORDER BY request_id")
            .unwrap();
        let records = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let selected = (
            "gemini-4-carbon-high".to_string(),
            "Gemini 4 Carbon (High)".to_string(),
        );
        let explicit = "gemini-3.8-flash".to_string();
        assert_eq!(
            records,
            vec![selected.clone(), selected, (explicit.clone(), explicit)]
        );
    }

    #[test]
    fn display_names_map_to_priced_model_ids() {
        assert_eq!(
            model_id_of("Gemini 3.8 Flash (High)"),
            "gemini-3.8-flash-high"
        );
        assert_eq!(model_id_of("Gemini 4 Argon (Low)"), "gemini-4-argon-low");
        assert_eq!(
            model_id_of("Claude Opus 4.6 (Thinking)"),
            "claude-opus-4.6-thinking"
        );
        assert_eq!(model_id_of("gemini-3.8-flash"), "gemini-3.8-flash");
        assert_eq!(model_id_of("unknown"), "unknown");

        let db = Database::memory().unwrap();
        let rows = [
            json!({"step_index":0,"type":"USER_INPUT","status":"DONE","content":"The user changed setting `Model Selection` from None to Gemini 3.8 Flash (High). No need to comment"}),
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":1_000_000,"output_tokens":0}),
            json!({"step_index":2,"type":"PLANNER_RESPONSE","status":"DONE","model":"Gemini 3.1 Pro (High)","input_tokens":1_000_000}),
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","model":"Mystery Model","input_tokens":5}),
            json!({"step_index":4,"type":"PLANNER_RESPONSE","status":"DONE","model":"Claude Opus 4.6 (Thinking)","input_tokens":1_000_000}),
        ];
        assert_eq!(import_records(&db, "priced", &rows, None).unwrap(), (4, 0));
        let conn = db.conn.lock().unwrap();
        let price = |model: &str| -> (String, String) {
            conn.query_row(
                "SELECT request_model, total_cost_usd FROM proxy_request_logs WHERE model=?1",
                [model],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        let (display, flash) = price("gemini-3.8-flash-high");
        assert_eq!(display, "Gemini 3.8 Flash (High)");
        assert!(flash.parse::<f64>().unwrap() > 0.0, "{flash}");
        let (_, pro) = price("gemini-3.1-pro-high");
        assert!(pro.parse::<f64>().unwrap() > 0.0, "{pro}");
        // Claude Opus 4.6 input is $5 / 1M, the same as the base Opus 4.6 row.
        let (display, opus) = price("claude-opus-4.6-thinking");
        assert_eq!(display, "Claude Opus 4.6 (Thinking)");
        assert_eq!(opus.parse::<f64>().unwrap(), 5.0, "{opus}");
        assert_eq!(price("mystery-model").1, "0");
    }

    #[test]
    fn agy_incomplete_steps_do_not_consume_dedup_ids() {
        let db = Database::memory().unwrap();
        let mut row =
            json!({"step_index":0,"type":"PLANNER_RESPONSE","status":"RUNNING","input_tokens":10});
        assert_eq!(
            import_records(&db, "s", &[row.clone()], None).unwrap(),
            (0, 0)
        );
        row["status"] = json!("DONE");
        assert_eq!(import_records(&db, "s", &[row], None).unwrap(), (1, 0));
    }

    #[test]
    fn sync_agy_usage_skips_unchanged_transcripts_and_reimports_on_native_or_transcript_update() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path().join("brain");
        let convs = dir.path().join("conversations");
        std::fs::create_dir_all(&convs).unwrap();
        let logs = brain.join("sess-1/.system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        let transcript = logs.join("transcript_full.jsonl");
        std::fs::write(
            &transcript,
            "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"input_tokens\":80,\"output_tokens\":12}\n",
        )
        .unwrap();

        let db = Database::memory().unwrap();
        let roots = [brain.clone()];

        // 1. Initial sync imports step 1 and records a cursor in session_log_sync.
        let r1 = sync_agy_usage_from_files(&db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!((r1.files_scanned, r1.imported, r1.skipped), (1, 1, 0));

        // 2. Steady-state sync with unchanged transcript and native DB skips re-parsing/updating.
        let r2 = sync_agy_usage_from_files(&db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!((r2.files_scanned, r2.imported, r2.skipped), (1, 0, 0));

        // 3. Creating the companion native DB invalidates the cursor and backfills model + timing.
        let native = native_models::write_test_database(
            &convs.join("sess-1.db"),
            &[(1, 0, "gemini-4-argon")],
        );
        native_models::set_test_generation(
            &native,
            0,
            "gemini-4-argon",
            &native_models::test_timing(1200, 800),
        );
        drop(native);

        let r3 = sync_agy_usage_from_files(&db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!((r3.files_scanned, r3.imported, r3.skipped), (1, 1, 0));
        {
            let conn = db.conn.lock().unwrap();
            let got: (String, i64, Option<i64>) = conn
                .query_row(
                    "SELECT model, latency_ms, first_token_ms FROM proxy_request_logs WHERE request_id='agy:sess-1:1'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(got, ("gemini-4-argon".into(), 2000, Some(1200)));
        }

        // 4. Subsequent steady-state sync is skipped again.
        let r4 = sync_agy_usage_from_files(&db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!((r4.files_scanned, r4.imported, r4.skipped), (1, 0, 0));

        // 5. Appending a new step to transcript_full.jsonl invalidates the cursor and imports step 2.
        std::fs::write(
            &transcript,
            "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"input_tokens\":80,\"output_tokens\":12}\n\
             {\"step_index\":2,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"model\":\"gemini-4-argon-high\",\"input_tokens\":50,\"output_tokens\":25}\n",
        )
        .unwrap();
        let r5 = sync_agy_usage_from_files(&db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!((r5.files_scanned, r5.imported, r5.skipped), (1, 1, 1));
    }

    #[test]
    fn sync_agy_usage_imports_subagent_transcripts_excluded_from_session_list() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("brain");
        for (id, lines) in [
            (
                "main-1",
                concat!(
                    "{\"step_index\":0,\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>\\nhello\\n</USER_REQUEST>\"}\n",
                    "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"input_tokens\":40,\"output_tokens\":10}\n",
                ),
            ),
            (
                "subagent-1",
                concat!(
                    "{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"content\":\"subagent task\"}\n",
                    "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"input_tokens\":120,\"output_tokens\":30}\n",
                ),
            ),
        ] {
            let logs = root.join(id).join(".system_generated/logs");
            std::fs::create_dir_all(&logs).unwrap();
            std::fs::write(logs.join("transcript_full.jsonl"), lines).unwrap();
        }
        let db = Database::memory().unwrap();
        let files = agy::transcript_files_in_roots(&[root]);
        let res = sync_agy_usage_from_files(&db, files).unwrap();
        assert_eq!(res.files_scanned, 2);
        assert_eq!(res.imported, 2);
        assert!(res.errors.is_empty());
        let conn = db.conn.lock().unwrap();
        let total_input: i64 = conn
            .query_row(
                "SELECT SUM(input_tokens) FROM proxy_request_logs WHERE app_type='agy'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(total_input, 160);
    }

    #[test]
    #[serial_test::serial]
    fn sync_agy_usage_imports_t3_code_acp_sessions_with_native_timing_and_dedup() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let home = crate::test_support::TestHome::new();
        let acp_root = home
            .path()
            .join(".t3/userdata/providers/antigravity/inst-hash-1/antigravity-acp");
        let logs = acp_root.join("brain/acp-sess-1/.system_generated/logs");
        let convs = acp_root.join("conversations");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(&convs).unwrap();

        let transcript = logs.join("transcript_full.jsonl");
        std::fs::write(
            &transcript,
            concat!(
                "{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-11-21T10:00:00Z\",\"content\":\"<USER_REQUEST>\\n<t3_code_instructions>\\nrules\\n</t3_code_instructions>\\n\\n<user_request>\\ncheck usage\\n</user_request>\\n</USER_REQUEST>\"}\n",
                "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"2026-11-21T10:00:05Z\",\"model\":\"gemini-4-neon-xhigh\",\"input_tokens\":500,\"output_tokens\":80,\"cache_read_tokens\":100}\n",
            ),
        )
        .unwrap();
        let native = native_models::write_test_database(
            &convs.join("acp-sess-1.db"),
            &[(1, 0, "gemini-4-neon")],
        );
        native_models::set_test_generation(
            &native,
            0,
            "gemini-4-neon",
            &native_models::test_timing(900, 1500),
        );
        drop(native);

        let db = Database::memory().unwrap();
        let first = sync_agy_usage(&db).unwrap();
        assert_eq!(
            (first.files_scanned, first.imported, first.skipped),
            (1, 1, 0)
        );
        assert!(first.errors.is_empty());

        // Second sync skips unchanged transcript + native DB via cursor.
        let second = sync_agy_usage(&db).unwrap();
        assert_eq!(
            (second.files_scanned, second.imported, second.skipped),
            (1, 0, 0)
        );

        // Even if sync cursors are cleared, session_usage_dedup prevents duplicate billing.
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM session_log_sync", [])
            .unwrap();
        let third = sync_agy_usage(&db).unwrap();
        assert_eq!(
            (third.files_scanned, third.imported, third.skipped),
            (1, 0, 1)
        );

        let conn = db.conn.lock().unwrap();
        let row: (String, i64, i64, i64, i64, Option<i64>, i64) = conn
            .query_row(
                "SELECT model, input_tokens, output_tokens, cache_read_tokens, latency_ms, first_token_ms,
                    (SELECT COUNT(*) FROM proxy_request_logs WHERE app_type='agy')
                 FROM proxy_request_logs WHERE request_id='agy:acp-sess-1:1'",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "gemini-4-neon-xhigh".into(),
                500,
                80,
                100,
                2400,
                Some(900),
                1
            )
        );
    }

    /// Orca moves a conversation into the chat's own slot when it is resumed there.
    #[test]
    #[serial_test::serial]
    fn sync_agy_usage_counts_a_conversation_moved_into_an_orca_slot_once() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let home = crate::test_support::TestHome::new();
        let app_data = match std::env::consts::OS {
            "macos" => "Library/Application Support",
            "windows" => "AppData/Roaming",
            _ => ".config",
        };
        let cli = home.path().join(".gemini/antigravity-cli");
        let slot = home
            .path()
            .join(app_data)
            .join("orca/agy-sessions/0123456789abcdef0123456789abcdef");
        let write = |app: &Path, steps: u64| {
            let logs = app.join("brain/moved/.system_generated/logs");
            std::fs::create_dir_all(&logs).unwrap();
            let rows: String = (1..=steps)
                .map(|step| {
                    let row = json!({
                        "step_index": step, "type": "PLANNER_RESPONSE", "status": "DONE",
                        "created_at": "2026-12-07T10:00:00Z", "model": "gemini-4-neon",
                        "input_tokens": 100, "output_tokens": 10
                    });
                    format!("{row}\n")
                })
                .collect();
            std::fs::write(logs.join("transcript_full.jsonl"), rows).unwrap();
            // Step 9 exists only in the conversation database.
            let conversations = app.join("conversations");
            std::fs::create_dir_all(&conversations).unwrap();
            let path = conversations.join("moved.db");
            if !path.exists() {
                let native = native_models::write_test_database(&path, &[(9, 0, "gemini-4-neon")]);
                native_models::set_test_step_usage(&native, 9, 0, 3, "");
            }
        };
        let db = Database::memory().unwrap();
        let sync = || {
            let result = sync_agy_usage(&db).unwrap();
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert_eq!(result.files_scanned, 1);
            result.imported
        };

        write(&cli, 2);
        assert_eq!(sync(), 3);
        // The staged copy next to the original, then new steps while the original is still there.
        write(&slot, 2);
        assert_eq!(sync(), 0);
        write(&slot, 3);
        assert_eq!(sync(), 1);
        std::fs::remove_dir_all(&cli).unwrap();
        assert_eq!(sync(), 0);

        let rows: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 4);
    }

    #[test]
    fn native_only_fork_self_heals_only_confirmed_session_rows() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let parent = "4739ab0b-6e95-4e41-9104-07bbbb50549a";
        let fork = "70cef75b-edce-47b6-8ab2-d9bf3283bed9";
        let db = Database::memory().unwrap();
        let rows: Vec<_> = (1..=7)
            .map(|step| json!({"step_index":step,"type":"PLANNER_RESPONSE","status":"DONE","input_tokens":60}))
            .collect();
        // The export arrived first. Step 5 is now owned by the proxy, and 6 was pruned.
        assert_eq!(import_records(&db, parent, &rows[..1], None).unwrap().0, 1);
        assert_eq!(import_records(&db, fork, &rows[..6], None).unwrap().0, 6);
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "UPDATE proxy_request_logs SET data_source='proxy' WHERE request_id=?1",
                [format!("agy:{fork}:5")],
            )
            .unwrap();
            conn.execute(
                "DELETE FROM proxy_request_logs WHERE request_id=?1",
                [format!("agy:{fork}:6")],
            )
            .unwrap();
        }

        // Only the native database remains. Step 7 is a previously unseen copied step.
        let path = dir.path().join(format!("{fork}.db"));
        let entries: Vec<_> = (1..=7).map(|i| (i, i as u64, "gemini-4-argon")).collect();
        let native = native_models::write_test_database(&path, &entries);
        for (i, origin) in [parent, fork, "", "invalid", parent, fork, parent]
            .into_iter()
            .enumerate()
        {
            native_models::set_test_step_usage(&native, i as i64 + 1, i as u64 + 1, 3, origin);
        }
        drop(native);
        // An unchanged database may already have a cursor from before native fork repair.
        let sync = || sync_agy_usage_from_files(&db, vec![(fork.into(), path.clone())]).unwrap();
        let result = sync();
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.deferred_files, 0);
        let details = || {
            let conn = db.conn.lock().unwrap();
            let mut query = conn
                .prepare(
                    "SELECT request_id, data_source FROM proxy_request_logs ORDER BY request_id",
                )
                .unwrap();
            query
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let expected = vec![
            (format!("agy:{parent}:1"), "agy_session".to_string()),
            (format!("agy:{fork}:2"), "agy_session".to_string()),
            (format!("agy:{fork}:3"), "agy_session".to_string()),
            (format!("agy:{fork}:4"), "agy_session".to_string()),
            (format!("agy:{fork}:5"), "proxy".to_string()),
        ];
        assert_eq!(details(), expected);

        // Simulate an old cursor and an already counted foreign step, with no file changes.
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "UPDATE session_log_sync SET parser_state=replace(parser_state, ':native2:', ':')",
            )
            .unwrap();
            conn.execute(
                "DELETE FROM session_usage_dedup WHERE request_id=?1",
                [format!("agy:{fork}:1")],
            )
            .unwrap();
        }
        assert_eq!(import_records(&db, fork, &rows[..1], None).unwrap().0, 1);
        assert!(sync().errors.is_empty());
        assert_eq!(details(), expected);
        assert_eq!(sync().skipped, 0);

        // If the export returns alone, neither copied step nor the pruned one can reappear.
        assert_eq!(import_records(&db, fork, &rows, None).unwrap().0, 0);
        assert_eq!(details(), expected);
    }

    #[test]
    fn forked_transcript_steps_with_exported_tokens_are_skipped_and_self_healed() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path().join("brain");
        let convs = dir.path().join("conversations");
        std::fs::create_dir_all(&convs).unwrap();

        let parent_id = "4739ab0b-6e95-4e41-9104-07bbbb50549a";
        let fork_id = "70cef75b-edce-47b6-8ab2-d9bf3283bed9";

        let parent_logs = brain.join(parent_id).join(".system_generated/logs");
        let fork_logs = brain.join(fork_id).join(".system_generated/logs");
        std::fs::create_dir_all(&parent_logs).unwrap();
        std::fs::create_dir_all(&fork_logs).unwrap();

        let parent_transcript = parent_logs.join("transcript_full.jsonl");
        std::fs::write(
            &parent_transcript,
            concat!(
                "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"model\":\"gemini-4-neon-xhigh\",\"input_tokens\":1000,\"cache_read_tokens\":5000,\"output_tokens\":200}\n",
                "{\"step_index\":2,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"model\":\"gemini-4-neon-xhigh\",\"input_tokens\":800,\"cache_read_tokens\":6000,\"output_tokens\":150}\n",
            ),
        )
        .unwrap();

        let fork_transcript = fork_logs.join("transcript_full.jsonl");
        std::fs::write(
            &fork_transcript,
            concat!(
                "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"model\":\"gemini-4-neon-xhigh\",\"input_tokens\":1000,\"cache_read_tokens\":5000,\"output_tokens\":200}\n",
                "{\"step_index\":2,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"model\":\"gemini-4-neon-xhigh\",\"input_tokens\":800,\"cache_read_tokens\":6000,\"output_tokens\":150}\n",
                "{\"step_index\":3,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"model\":\"gemini-4-carbon-high\",\"input_tokens\":400,\"cache_read_tokens\":6800,\"output_tokens\":90}\n",
            ),
        )
        .unwrap();

        let db = Database::memory().unwrap();
        let roots = [brain.clone()];

        // 1. Simulate a pre-v7 database (or transcript flushed before conversations/<fork>.db):
        //    fork steps 1..3 were imported before native source_session metadata was available.
        let r_initial =
            sync_agy_usage_from_files(&db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!(r_initial.imported, 5);

        // 2. Write the companion native conversation DBs marking fork steps 1 & 2 as originating
        //    from `parent_id` and step 3 as originating from `fork_id`.
        let parent_native = native_models::write_test_database(
            &convs.join(format!("{parent_id}.db")),
            &[(1, 0, "gemini-4-neon"), (2, 1, "gemini-4-neon")],
        );
        native_models::set_test_step_usage(&parent_native, 1, 0, 3, parent_id);
        native_models::set_test_step_usage(&parent_native, 2, 1, 3, parent_id);
        drop(parent_native);

        let fork_native = native_models::write_test_database(
            &convs.join(format!("{fork_id}.db")),
            &[
                (1, 0, "gemini-4-neon"),
                (2, 1, "gemini-4-neon"),
                (3, 2, "gemini-4-carbon"),
            ],
        );
        native_models::set_test_step_usage(&fork_native, 1, 0, 3, parent_id);
        native_models::set_test_step_usage(&fork_native, 2, 1, 3, parent_id);
        native_models::set_test_step_usage(&fork_native, 3, 2, 3, fork_id);
        drop(fork_native);

        let assert_three_unique_rows = |target_db: &Database| {
            let conn = target_db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("SELECT request_id FROM proxy_request_logs ORDER BY request_id")
                .unwrap();
            let ids: Vec<String> = stmt
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(
                ids,
                vec![
                    format!("agy:{parent_id}:1"),
                    format!("agy:{parent_id}:2"),
                    format!("agy:{fork_id}:3"),
                ]
            );
            let dedup_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source='agy_session'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(dedup_count, 5);
        };

        // 3. Re-sync self-heals the duplicated fork prefix (removing fork steps 1 & 2) while
        //    retaining their dedup tombstones and keeping parent steps 1 & 2 + fork step 3 intact.
        sync_agy_usage_from_files(&db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_three_unique_rows(&db);

        // 4. Fresh database sync with native DBs already present imports only the 3 unique steps
        //    and backfills dedup tombstones for the 2 skipped foreign steps.
        let fresh_db = Database::memory().unwrap();
        let r_fresh =
            sync_agy_usage_from_files(&fresh_db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!(r_fresh.imported, 3);
        assert_three_unique_rows(&fresh_db);
        let r_steady =
            sync_agy_usage_from_files(&fresh_db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!((r_steady.imported, r_steady.skipped), (0, 0));

        // 5. Remove the forked conversation's native `.db` while keeping `transcript_full.jsonl`.
        //    The native fingerprint flips to `none` and triggers a rescan with empty `foreign_steps`,
        //    but the durable dedup tombstones must prevent fork steps 1 & 2 from resurrecting.
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(convs.join(format!("{fork_id}.db{suffix}")));
        }
        let r_rescan_healed =
            sync_agy_usage_from_files(&db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!(r_rescan_healed.imported, 0);
        assert_three_unique_rows(&db);

        let r_rescan_fresh =
            sync_agy_usage_from_files(&fresh_db, agy::transcript_files_in_roots(&roots)).unwrap();
        assert_eq!(r_rescan_fresh.imported, 0);
        assert_three_unique_rows(&fresh_db);
    }
}
