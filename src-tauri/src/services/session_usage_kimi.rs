//! Import Kimi Code's committed request usage. Tokens are already normalized to fresh input.
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::kimi_session::{alias_model, timestamp_ms, RequestIndex, RequestInfo};
use crate::proxy::usage::parser::TokenUsage;
use crate::services::{
    session_usage::{
        backfill_reasoning_effort_on_conn, cost_columns, metadata_modified_nanos,
        update_sync_state_on_conn, SessionSyncResult,
    },
    sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH,
    usage_stats::find_model_pricing,
};
use rusqlite::OptionalExtension;
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{BufRead, BufReader},
    path::Path,
};

const KIMI_USAGE_PARSER_STATE: &str = "step-usage-v3";
/// v3 only fills in the thinking level and model name of rows v2 already imported. Details
/// are pruned after 30 days, so wires idle for longer have nothing left to fill in.
const KIMI_USAGE_PREVIOUS_PARSER_STATE: &str = "step-usage-v2";
const KIMI_DETAIL_RETENTION_NANOS: i64 = 31 * 24 * 60 * 60 * 1_000_000_000;
type UsageKey = (u64, u64, u64, u64);

fn usage_key(usage: &Value) -> UsageKey {
    let token = |field| usage[field].as_u64().unwrap_or(0);
    (
        token("inputOther"),
        token("output"),
        token("inputCacheRead"),
        token("inputCacheCreation"),
    )
}

pub(crate) fn sync_kimi_usage(
    db: &Database,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    sync_sessions_with_cursors(
        db,
        &crate::kimi_config::data_dir().join("sessions"),
        cursors,
    )
}

#[cfg(test)]
fn sync_sessions(db: &Database, root: &Path) -> Result<SessionSyncResult, AppError> {
    sync_sessions_with_cursors(
        db,
        root,
        &crate::services::session_usage::load_sync_cursors(db)?,
    )
}

fn sync_sessions_with_cursors(
    db: &Database,
    root: &Path,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    let Ok(workspaces) = fs::read_dir(root) else {
        return Ok(result);
    };
    let oldest_detail =
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0) - KIMI_DETAIL_RETENTION_NANOS;
    for workspace in workspaces.flatten() {
        let Ok(sessions) = fs::read_dir(workspace.path()) else {
            continue;
        };
        for session in sessions.flatten() {
            // The main agent and every subagent (`agents/agent-N`) keep separate wires.
            let Ok(agents) = fs::read_dir(session.path().join("agents")) else {
                continue;
            };
            for agent in agents.flatten() {
                let path = agent.path().join("wire.jsonl");
                if !path.is_file() {
                    continue;
                }
                let modified = fs::metadata(&path)
                    .map(|meta| metadata_modified_nanos(&meta))
                    .unwrap_or(0);
                let key = format!("kimi:{}", path.to_string_lossy());
                // Wires imported before thinking levels were recorded get one more read.
                if cursors.get(&key).is_some_and(|cursor| {
                    cursor.reasoning_effort_synced
                        && cursor.last_modified == modified
                        && cursor.last_line_offset
                            == fs::metadata(&path)
                                .map(|meta| meta.len() as i64)
                                .unwrap_or(-1)
                        && match cursor.parser_state.as_deref() {
                            Some(KIMI_USAGE_PARSER_STATE) => true,
                            Some(KIMI_USAGE_PREVIOUS_PARSER_STATE) => modified < oldest_detail,
                            _ => false,
                        }
                }) {
                    continue;
                }
                match sync_file(
                    db,
                    &path,
                    &agent.file_name().to_string_lossy(),
                    &session.file_name().to_string_lossy(),
                    &key,
                    modified,
                ) {
                    Ok(part) => result.merge(part),
                    Err(error) => result
                        .errors
                        .push(format!("Kimi Code session {}: {error}", path.display())),
                }
            }
        }
    }
    Ok(result)
}

fn sync_file(
    db: &Database,
    path: &Path,
    agent: &str,
    session: &str,
    key: &str,
    modified: i64,
) -> Result<SessionSyncResult, AppError> {
    let file = fs::File::open(path).map_err(|error| AppError::io(path, error))?;
    let mut reader = BufReader::new(file);
    let mut buffer = Vec::new();
    let mut bytes = 0i64;
    let main = agent == "main";
    let mut requests = if main {
        RequestIndex::default()
    } else {
        RequestIndex::for_agent(agent)
    };
    let mut pending = Vec::new();
    let mut usage_models: HashMap<UsageKey, VecDeque<Option<String>>> = HashMap::new();
    let mut result = SessionSyncResult {
        files_scanned: 1,
        ..Default::default()
    };
    loop {
        buffer.clear();
        let size = reader
            .read_until(b'\n', &mut buffer)
            .map_err(|error| AppError::io(path, error))?;
        if size == 0 {
            break;
        }
        // A live writer may have flushed only part of its last record. Retry it next round.
        if buffer.last() != Some(&b'\n') {
            break;
        }
        bytes += size as i64;
        let Ok(record) = serde_json::from_slice::<Value>(&buffer) else {
            continue;
        };
        if record["agentId"].as_str().is_some_and(|id| id != agent) {
            continue;
        }
        // Interrupted steps may never emit step.end. Their usage must not supply
        // a model to a resumed step with identical token counts.
        match record["type"].as_str() {
            Some("agent.switched" | "agent.turn.started") => usage_models.clear(),
            Some("context.append_loop_event") if record["event"]["type"] == "step.begin" => {
                usage_models.clear();
            }
            _ => {}
        }
        if record["type"].as_str() == Some("usage.record") {
            let model = record["model"]
                .as_str()
                .filter(|model| {
                    !model.trim().is_empty() && !matches!(*model, "agent-loop" | "unknown")
                })
                .map(str::to_owned);
            usage_models
                .entry(usage_key(&record["usage"]))
                .or_default()
                .push_back(model);
            continue;
        }
        requests.observe(&record);
        let legacy_main = main
            && matches!(
                record["type"].as_str(),
                Some("agent.message.appended" | "human.agent.message.appended")
            );
        let (meta, usage) = if legacy_main {
            if record
                .pointer("/message/message/role")
                .and_then(Value::as_str)
                != Some("assistant")
            {
                continue;
            }
            let meta = record["message"]["meta"].clone();
            let Some(usage) = meta.get("usage").cloned() else {
                continue;
            };
            (meta, usage)
        } else {
            // Newer wires carry usage on step.end instead of an assistant projection.
            // Keeping the legacy provider and messageId makes a projection and its
            // equivalent step share one permanent receipt when both are present.
            let event = &record["event"];
            if record["type"].as_str() != Some("context.append_loop_event")
                || event["type"].as_str() != Some("step.end")
            {
                continue;
            }
            // Discard every unmatched record even when the step has no usage.
            let mut step_models = std::mem::take(&mut usage_models);
            let Some(usage) = event.get("usage").cloned() else {
                continue;
            };
            let alias = step_models
                .get_mut(&usage_key(&usage))
                .and_then(VecDeque::pop_front)
                .flatten();
            let provider = if main { "agent-loop" } else { "subagent" };
            let meta = serde_json::json!({
                "messageId": event["messageId"],
                "model": {
                    "provider": provider,
                    "model": alias.as_deref().map(alias_model),
                    "alias": alias,
                },
            });
            (meta, usage)
        };
        let Some(created) = timestamp_ms(&record["time"]) else {
            continue;
        };
        let tokens = |field| usage[field].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32;
        let usage = TokenUsage {
            input_tokens: tokens("inputOther"),
            output_tokens: tokens("output"),
            cache_read_tokens: tokens("inputCacheRead"),
            cache_creation_tokens: tokens("inputCacheCreation"),
            cache_creation_1h_tokens: 0,
            model: None,
            message_id: None,
        };
        if usage.input_tokens == 0
            && usage.output_tokens == 0
            && usage.cache_read_tokens == 0
            && usage.cache_creation_tokens == 0
        {
            continue;
        }
        let identity = meta
            .get("messageId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{:x}", Sha256::digest(record.to_string().as_bytes())));
        let provider = meta
            .pointer("/model/provider")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let request = format!("kimi:{provider}:{identity}");
        // Retain only metadata and usage. step.end may appear after the human projection
        // (and after tools); resolve its messageId before taking the database lock.
        pending.push((request, meta, usage, created));
    }
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    for (request, meta, mut usage, created) in pending {
        let model = requests.model(&meta).unwrap_or("unknown");
        usage.model = Some(model.into());
        let info = requests.get(&meta);
        let latency = info.map_or(0, |info| info.latency_ms);
        let first_token = info.and_then(|info| info.first_token_ms);
        let started = info.and_then(|info| info.request_ms);
        let effort = info.and_then(|info| info.reasoning_effort.as_deref());
        // Permanent receipts prevent re-import after wire rewrites, forks, or log pruning.
        if tx.execute("INSERT OR IGNORE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id) VALUES ('kimi_session', ?1, ?1, 1)", [&request])? == 0 {
            // As with Claude imports, enrichment counts as changed data so the normal
            // usage-log-recorded notification refreshes open tables and detail panels.
            let renamed = drop_provider_key(&tx, &request, model)?;
            let refreshed = refresh_existing(&tx, &request, model, &usage, info, created)?;
            if refreshed {
                Database::apply_session_peak_pricing(
                    &tx,
                    &request,
                    model,
                    requests.provider(&meta),
                    None,
                )?;
            }
            let backfilled =
                backfill_reasoning_effort_on_conn(&tx, &request, "kimi_session", effort)? > 0;
            if renamed || refreshed || backfilled {
                result.imported += 1;
            } else {
                result.skipped += 1;
            }
            continue;
        }
        let amounts = costs(&tx, model, &usage, Decimal::ONE);
        tx.execute("INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, session_id, provider_type, is_streaming, cost_multiplier, created_at, data_source, input_token_semantics, reasoning_effort
        ) VALUES (?1, '_kimi_session', 'kimi', ?2, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?15, ?16, 200, ?12, 'kimi_session', 1, '1', ?13, 'kimi_session', ?14, ?17)",
            rusqlite::params![request, model, usage.input_tokens, usage.output_tokens, usage.cache_read_tokens, usage.cache_creation_tokens,
                amounts[0], amounts[1], amounts[2], amounts[3], amounts[4], session, started.map_or(created, |start| completed_ms(start, latency, created))/1000, INPUT_TOKEN_SEMANTICS_FRESH, latency, first_token, effort])?;
        Database::apply_session_peak_pricing(&tx, &request, model, requests.provider(&meta), None)?;
        result.imported += 1;
    }
    update_sync_state_on_conn(&tx, key, modified, bytes)?;
    tx.execute(
        "UPDATE session_log_sync SET parser_state = ?2, reasoning_effort_synced = 1 WHERE file_path = ?1",
        rusqlite::params![key, KIMI_USAGE_PARSER_STATE],
    )?;
    tx.commit()?;
    Ok(result)
}

/// Kimi commits a whole turn's messages at once, so a committed record's own time is the
/// commit, shared by every request in the turn. Date each request by when its model call
/// finished instead, which is also when the proxy records requests.
fn completed_ms(started: i64, latency: i64, committed: i64) -> i64 {
    started.saturating_add(latency).min(committed)
}

fn costs(
    conn: &rusqlite::Connection,
    model: &str,
    usage: &TokenUsage,
    multiplier: Decimal,
) -> [String; 5] {
    cost_columns(
        "kimi",
        usage,
        find_model_pricing(conn, model).as_ref(),
        multiplier,
    )
}

/// Rows imported from wires without request events used to keep the whole `<provider>/<model>`
/// alias. The price is the same either way, so rename them without touching the recorded cost.
fn drop_provider_key(
    conn: &rusqlite::Connection,
    request: &str,
    model: &str,
) -> Result<bool, AppError> {
    let renamed = conn.execute(
        "UPDATE proxy_request_logs SET model = ?2, request_model = ?2
         WHERE request_id = ?1 AND app_type = 'kimi' AND data_source = 'kimi_session'
           AND model <> ?2 AND substr(model, instr(model, '/') + 1) = ?2",
        [request, model],
    )?;
    Ok(renamed > 0)
}

/// Enrich retained details only. A receipt without a detail row belongs to pruned history;
/// recreating it would count the request again on top of its daily rollup.
fn refresh_existing(
    conn: &rusqlite::Connection,
    request: &str,
    model: &str,
    usage: &TokenUsage,
    info: Option<&RequestInfo>,
    committed: i64,
) -> Result<bool, AppError> {
    let latency = info.map_or(0, |info| info.latency_ms);
    let first_token = info.and_then(|info| info.first_token_ms);
    let stored: Option<(String, String, i64, Option<i64>, i64)> = conn
        .query_row(
            "SELECT model, cost_multiplier, latency_ms, first_token_ms, created_at FROM proxy_request_logs
         WHERE request_id = ?1 AND app_type = 'kimi' AND data_source = 'kimi_session'",
            [request],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()?;
    let Some((old_model, multiplier, old_latency, old_first, old_created)) = stored else {
        return Ok(false);
    };
    let model_changed = model != old_model && model != "unknown";
    // Preserve native timing when a copied history contains only timestamp estimates.
    let latency = if latency > 0 && (old_first.is_none() || first_token.is_some()) {
        latency
    } else {
        old_latency
    };
    let first_token = first_token.or(old_first).filter(|first| *first <= latency);
    // Rows imported before their request events were readable carry the commit time.
    let created = info
        .and_then(|info| info.request_ms)
        .map_or(old_created, |start| {
            completed_ms(start, latency, committed) / 1000
        });
    if !model_changed
        && latency == old_latency
        && first_token == old_first
        && created == old_created
    {
        return Ok(false);
    }
    if model_changed {
        let amounts = costs(
            conn,
            model,
            usage,
            multiplier.parse().unwrap_or(Decimal::ONE),
        );
        conn.execute(
            "UPDATE proxy_request_logs SET model = ?2, request_model = ?2,
             input_cost_usd = ?3, output_cost_usd = ?4, cache_read_cost_usd = ?5,
             cache_creation_cost_usd = ?6, total_cost_usd = ?7
             WHERE request_id = ?1 AND app_type = 'kimi' AND data_source = 'kimi_session'",
            rusqlite::params![
                request, model, amounts[0], amounts[1], amounts[2], amounts[3], amounts[4]
            ],
        )?;
    }
    conn.execute(
        "UPDATE proxy_request_logs SET latency_ms = ?2, first_token_ms = ?3, created_at = ?4
         WHERE request_id = ?1 AND app_type = 'kimi' AND data_source = 'kimi_session'",
        rusqlite::params![request, latency, first_token, created],
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(id: &str, time: i64, output: u64) -> Value {
        json!({"type":"agent.message.appended","time":time,"message":{
            "message":{"role":"assistant","content":[{"type":"text","text":"Done"}]},
            "meta":{"messageId":id,"model":{"provider":"agent-loop","model":"agent-loop"},
                "usage":{"inputOther":10,"output":output,"inputCacheRead":30,"inputCacheCreation":40}}
        }})
    }

    fn request(
        id: &str,
        model: &str,
        start: i64,
        first: i64,
        stream: i64,
        output: u64,
    ) -> Vec<Value> {
        vec![
            json!({"type":"context.append_loop_event","time":start-10,"event":{"type":"step.begin","uuid":id,"turnId":"0","step":1}}),
            json!({"type":"llm.request","time":start,"agentId":"main","kind":"loop","turnStep":"0.1","provider":"openai","model":model}),
            json!({"type":"context.append_loop_event","time":start+first+stream,"event":{"type":"content.part","stepUuid":id,"part":{"type":"text","text":"Done"}}}),
            // The human projection can precede step.end while tools are running.
            message(id, start + first + stream, output),
            json!({"type":"context.append_loop_event","time":start+first+stream+100_000,"event":{"type":"tool.call","stepUuid":id}}),
            json!({"type":"context.append_loop_event","time":start+first+stream+200_000,"event":{"type":"step.end","uuid":id,"messageId":id,"llmFirstTokenLatencyMs":first,"llmStreamDurationMs":stream}}),
        ]
    }

    fn write_records(path: &Path, records: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            records
                .iter()
                .map(|record| format!("{record}\n"))
                .collect::<String>(),
        )
        .unwrap();
    }

    /// Kimi's `provider` is the wire protocol; the provider key is the `modelAlias` prefix.
    #[test]
    fn kimi_model_alias_picks_the_peak_pricing_setting() {
        let db = Database::memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                r#"INSERT INTO providers (id, app_type, name, settings_config, meta) VALUES
                ('official','kimi','a','{"u":"https://api.deepseek.com","m":"deepseek-flash"}','{}'),
                ('relay','kimi','b','{"u":"https://relay.example","m":"deepseek-flash"}','{}');"#,
            )
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let mut records = Vec::new();
        for (index, provider) in ["official", "relay"].iter().enumerate() {
            // Monday 2026-12-21, 10:00 Beijing time
            let start = 1_797_818_400_000 + index as i64 * 60_000;
            let mut step = request(provider, "deepseek-flash", start, 100, 200, 5);
            step[1]["modelAlias"] = json!(format!("{provider}/deepseek-flash"));
            records.extend(step);
        }
        write_records(&path, &records);
        sync_file(&db, &path, "main", "session", "file", 1).unwrap();

        let conn = db.conn.lock().unwrap();
        let tiers: Vec<Option<String>> = conn
            .prepare("SELECT pricing_tier FROM proxy_request_logs ORDER BY created_at")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(tiers, [Some("peak".to_string()), None]);
    }

    #[test]
    fn kimi_usage_resolves_actual_models_and_timing_for_detail_and_aggregate_stats() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let mut records = request("one", "model-one", 1_700_000_000_000, 3_500, 6_500, 900);
        records.extend(request(
            "two",
            "model-two",
            1_700_000_300_000,
            1_500,
            18_500,
            600,
        ));
        write_records(&path, &records);
        assert_eq!(
            sync_file(&db, &path, "main", "session", "file", 1)
                .unwrap()
                .imported,
            2
        );
        {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn.prepare("SELECT model,request_model,latency_ms,first_token_ms FROM proxy_request_logs ORDER BY created_at").unwrap();
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(
                rows,
                vec![
                    ("model-one".into(), "model-one".into(), 10_000, Some(3_500)),
                    ("model-two".into(), "model-two".into(), 20_000, Some(1_500))
                ]
            );
        }
        let stats = db
            .get_provider_stats(None, None, Some("kimi"), None, None)
            .unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].request_count, 2);
        assert_eq!(stats[0].est_speed_output_tokens, 1_500);
        assert_eq!(stats[0].est_speed_duration_ms, 30_000);
        assert_eq!(stats[0].est_first_token_median_ms, Some(2_500));
        assert_eq!(
            (
                stats[0].speed_output_tokens,
                stats[0].speed_generation_ms,
                stats[0].first_token_median_ms
            ),
            (0, 0, None)
        );
        let models = db
            .get_model_stats(None, None, Some("kimi"), None, None)
            .unwrap();
        assert_eq!(models.len(), 2);
        assert!(models
            .iter()
            .all(|model| model.model != "agent-loop" && model.est_speed_output_tokens > 0));
    }

    #[test]
    fn kimi_usage_enriches_details_when_step_end_arrives_on_next_sync() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let records = request("live", "real-model", 1_700_000_000_000, 2_000, 8_000, 500);
        write_records(&path, &records[..4]);
        assert_eq!(
            sync_file(&db, &path, "main", "session", "file", 1)
                .unwrap()
                .imported,
            1
        );
        {
            let conn = db.conn.lock().unwrap();
            let row: (String, i64) = conn
                .query_row(
                    "SELECT model,latency_ms FROM proxy_request_logs",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(row, ("unknown".into(), 0));
        }
        write_records(&path, &records);
        assert_eq!(
            sync_file(&db, &path, "main", "session", "file", 2)
                .unwrap()
                .imported,
            1
        );
        let conn = db.conn.lock().unwrap();
        let row: (String, i64, Option<i64>) = conn
            .query_row(
                "SELECT model,latency_ms,first_token_ms FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("real-model".into(), 10_000, Some(2_000)));
        drop(conn);
        // Identical scans and truncated copies must neither trigger refreshes nor erase
        // the native metadata that has already been resolved for this message.
        assert_eq!(
            sync_file(&db, &path, "main", "session", "file", 3)
                .unwrap()
                .imported,
            0
        );
        write_records(&path, &records[..4]);
        assert_eq!(
            sync_file(&db, &path, "main", "fork", "fork", 4)
                .unwrap()
                .imported,
            0
        );
        let conn = db.conn.lock().unwrap();
        let preserved: (String, i64, Option<i64>) = conn
            .query_row(
                "SELECT model,latency_ms,first_token_ms FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(preserved, row);
    }

    #[test]
    fn kimi_usage_dates_batch_committed_messages_by_their_requests() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let commit = 1_700_000_900_000;
        // Kimi commits a turn's messages together, all stamped with the commit time.
        let mut records = Vec::new();
        for (id, start) in [("one", 1_700_000_000_000i64), ("two", 1_700_000_300_000)] {
            let mut step = request(id, "model", start, 1_000, 2_000, 10);
            step.remove(3);
            records.extend(step);
        }
        records.push(message("one", commit, 10));
        records.push(message("two", commit, 10));
        write_records(&path, &records);
        assert_eq!(
            sync_file(&db, &path, "main", "session", "file", 1)
                .unwrap()
                .imported,
            2
        );
        let created = |db: &Database| -> Vec<i64> {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("SELECT created_at FROM proxy_request_logs ORDER BY request_id")
                .unwrap();
            let rows = stmt
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            rows
        };
        assert_eq!(created(&db), vec![1_700_000_003, 1_700_000_303]);
        // Rows imported with the commit time are corrected when the wire is read again.
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE proxy_request_logs SET created_at = ?1",
                [commit / 1000],
            )
            .unwrap();
        assert_eq!(
            sync_file(&db, &path, "main", "session", "file", 2)
                .unwrap()
                .imported,
            2
        );
        assert_eq!(created(&db), vec![1_700_000_003, 1_700_000_303]);
        let receipts: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM session_usage_dedup", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(receipts, 2);
    }

    #[test]
    fn kimi_usage_normalizes_tokens_and_does_not_reimport_pruned_or_forked_history() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let row = json!({"type":"agent.message.appended","time":1700000000000i64,"message":{"message":{"role":"assistant","content":[{"type":"text","text":"Done"}]},"meta":{"messageId":"request-1","model":{"provider":"custom","model":"vendor/model"},"usage":{"inputOther":10,"output":20,"inputCacheRead":30,"inputCacheCreation":40}}}});
        fs::write(&path, format!("{row}\n")).unwrap();
        assert_eq!(
            sync_file(&db, &path, "main", "s1", "first", 1)
                .unwrap()
                .imported,
            1
        );
        assert_eq!(
            sync_file(&db, &path, "main", "fork", "forked", 2)
                .unwrap()
                .imported,
            0
        );
        let conn = db.conn.lock().unwrap();
        let values:(String,i64,i64,i64,i64)=conn.query_row("SELECT model,input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens FROM proxy_request_logs",[],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?))).unwrap();
        assert_eq!(values, ("vendor/model".into(), 10, 20, 30, 40));
        conn.execute("DELETE FROM proxy_request_logs", []).unwrap();
        drop(conn);
        assert_eq!(
            sync_file(&db, &path, "main", "s1", "rewritten", 3)
                .unwrap()
                .imported,
            0
        );
    }

    fn protocol_step(agent: &str, id: &str, model: &str, start: i64, output: u64) -> Vec<Value> {
        let usage =
            json!({"inputOther":10,"output":output,"inputCacheRead":30,"inputCacheCreation":0});
        vec![
            json!({"type":"context.append_loop_event","time":start-10,"agentId":agent,"event":{"type":"step.begin","uuid":id,"turnId":"0","step":1}}),
            json!({"type":"usage.record","time":start+900,"agentId":agent,"model":model,"usage":usage,"usageScope":"turn"}),
            json!({"type":"context.append_loop_event","time":start+1_000,"agentId":agent,"event":{"type":"step.end","uuid":id,"turnId":"0","step":1,"usage":usage,"messageId":id,"llmFirstTokenLatencyMs":200,"llmStreamDurationMs":800}}),
        ]
    }

    #[test]
    fn kimi_usage_imports_protocol_1_5_main_steps_once_with_usage_models() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let mut records = protocol_step("main", "one", "model-one", 1_700_000_000_000, 50);
        records.extend(protocol_step(
            "main",
            "two",
            "model-two",
            1_700_000_002_000,
            50,
        ));
        write_records(&path, &records);
        assert_eq!(
            sync_file(&db, &path, "main", "session", "file", 1)
                .unwrap()
                .imported,
            2
        );
        {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("SELECT request_id,model,latency_ms,first_token_ms FROM proxy_request_logs ORDER BY created_at")
                .unwrap();
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(
                rows,
                vec![
                    (
                        "kimi:agent-loop:one".into(),
                        "model-one".into(),
                        1_000,
                        Some(200)
                    ),
                    (
                        "kimi:agent-loop:two".into(),
                        "model-two".into(),
                        1_000,
                        Some(200)
                    ),
                ]
            );
        }
        assert_eq!(
            sync_file(&db, &path, "main", "session", "rescan", 2)
                .unwrap()
                .imported,
            0
        );
    }

    #[test]
    fn kimi_usage_model_matching_keeps_unknown_records_in_sequence() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let mut records = protocol_step("main", "unknown", "unknown", 1_700_000_000_000, 50);
        records.extend(protocol_step(
            "main",
            "known",
            "real-model",
            1_700_000_002_000,
            50,
        ));
        write_records(&path, &records);
        sync_file(&db, &path, "main", "session", "file", 1).unwrap();
        let conn = db.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT model FROM proxy_request_logs ORDER BY created_at")
            .unwrap();
        let models = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(models, vec!["unknown", "real-model"]);
    }

    #[test]
    fn kimi_usage_discards_abandoned_models_at_step_and_turn_boundaries() {
        for agent in ["main", "agent-0"] {
            for boundary in [
                json!({"type":"context.append_loop_event","agentId":agent,"event":{"type":"step.begin","uuid":"resumed","turnId":"1","step":1}}),
                json!({"type":"agent.turn.started","agentId":agent}),
                json!({"type":"agent.switched","agentId":agent}),
                json!({"type":"context.append_loop_event","agentId":agent,"event":{"type":"step.end","uuid":"abandoned"}}),
            ] {
                let db = Database::memory().unwrap();
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("wire.jsonl");
                let mut records =
                    protocol_step(agent, "abandoned", "old-model", 1_700_000_000_000, 50);
                records.pop();
                records.push(boundary);
                // Omit step.begin to exercise each boundary independently.
                records.extend(
                    protocol_step(agent, "resumed", "new-model", 1_700_000_002_000, 50)
                        .into_iter()
                        .skip(1),
                );
                write_records(&path, &records);
                assert_eq!(
                    sync_file(&db, &path, agent, "session", "file", 1)
                        .unwrap()
                        .imported,
                    1
                );
                let model: String = db
                    .conn
                    .lock()
                    .unwrap()
                    .query_row("SELECT model FROM proxy_request_logs", [], |row| row.get(0))
                    .unwrap();
                assert_eq!(model, "new-model");
                assert_eq!(
                    sync_file(&db, &path, agent, "session", "rescan", 2)
                        .unwrap()
                        .imported,
                    0
                );
            }
        }
    }

    #[test]
    fn kimi_usage_ignores_other_agents_usage_and_boundaries() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let mut records = protocol_step("main", "own", "own-model", 1_700_000_000_000, 50);
        let end = records.pop().unwrap();
        records.push(json!({"type":"agent.turn.started","agentId":"agent-0"}));
        records.push(json!({"type":"agent.switched","agentId":"agent-0"}));
        records.extend(protocol_step(
            "agent-0",
            "other",
            "other-model",
            1_700_000_000_000,
            50,
        ));
        records.push(end);
        write_records(&path, &records);
        assert_eq!(
            sync_file(&db, &path, "main", "session", "file", 1)
                .unwrap()
                .imported,
            1
        );
        let model: String = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT model FROM proxy_request_logs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(model, "own-model");
    }

    #[test]
    fn kimi_usage_enriches_protocol_1_5_subagent_models_without_recounting() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        write_records(
            &path,
            &protocol_step("agent-0", "child", "child-model", 1_700_000_000_000, 70),
        );
        assert_eq!(
            sync_file(&db, &path, "agent-0", "session", "file", 1)
                .unwrap()
                .imported,
            1
        );
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE proxy_request_logs SET model='unknown',request_model='unknown'",
                [],
            )
            .unwrap();
        assert_eq!(
            sync_file(&db, &path, "agent-0", "session", "rescan", 2)
                .unwrap()
                .imported,
            1
        );
        let conn = db.conn.lock().unwrap();
        let row: (i64, String, String) = conn
            .query_row(
                "SELECT COUNT(*),MIN(request_id),MIN(model) FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, (1, "kimi:subagent:child".into(), "child-model".into()));
    }

    #[test]
    fn kimi_usage_deduplicates_legacy_projection_and_protocol_step() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let start = 1_700_000_000_000;
        let mut records = request("shared", "real-model", start, 2_000, 8_000, 500);
        let usage =
            json!({"inputOther":10,"output":500,"inputCacheRead":30,"inputCacheCreation":40});
        let mut end = records.pop().unwrap();
        end["event"]["usage"] = usage.clone();
        records.push(json!({"type":"usage.record","time":start+900,"agentId":"main","model":"usage-model","usage":usage,"usageScope":"turn"}));
        records.push(end);
        write_records(&path, &records);
        let result = sync_file(&db, &path, "main", "session", "file", 1).unwrap();
        assert_eq!((result.imported, result.skipped), (1, 1));
        let conn = db.conn.lock().unwrap();
        let row: (i64, String, String) = conn
            .query_row(
                "SELECT COUNT(*),MIN(request_id),MIN(model) FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            row,
            (1, "kimi:agent-loop:shared".into(), "real-model".into())
        );
    }

    #[test]
    fn kimi_usage_rescans_legacy_cursors_once_for_protocol_backfill() {
        let db = Database::memory().unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = root
            .path()
            .join("wd_project")
            .join("session_one")
            .join("agents")
            .join("main")
            .join("wire.jsonl");
        write_records(
            &path,
            &protocol_step("main", "new-main", "new-model", 1_700_000_000_000, 50),
        );
        let key = format!("kimi:{}", path.to_string_lossy());
        let metadata = fs::metadata(&path).unwrap();
        let modified = metadata_modified_nanos(&metadata);
        {
            let conn = db.conn.lock().unwrap();
            update_sync_state_on_conn(&conn, &key, modified, metadata.len() as i64).unwrap();
        }
        let result = sync_sessions(&db, root.path()).unwrap();
        assert_eq!((result.files_scanned, result.imported), (1, 1));
        assert_eq!(sync_sessions(&db, root.path()).unwrap().files_scanned, 0);
        let conn = db.conn.lock().unwrap();
        let state: String = conn
            .query_row(
                "SELECT parser_state FROM session_log_sync WHERE file_path=?1",
                [&key],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state, KIMI_USAGE_PARSER_STATE);
        // A previous parser generation may have persisted a model from an
        // abandoned step. Rescan unchanged files and refresh the existing row.
        conn.execute(
            "UPDATE session_log_sync SET parser_state='step-usage-v1' WHERE file_path=?1",
            [&key],
        )
        .unwrap();
        conn.execute(
            "UPDATE proxy_request_logs SET model='old-model',request_model='old-model'",
            [],
        )
        .unwrap();
        drop(conn);
        let result = sync_sessions(&db, root.path()).unwrap();
        assert_eq!((result.files_scanned, result.imported), (1, 1));
        assert_eq!(sync_sessions(&db, root.path()).unwrap().files_scanned, 0);
        let row: (i64, String) = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*),MIN(model) FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, (1, "new-model".into()));
    }

    fn subagent_step(agent: &str, id: &str, model: &str, start: i64, output: u64) -> Vec<Value> {
        let usage =
            json!({"inputOther":10,"output":output,"inputCacheRead":30,"inputCacheCreation":0});
        vec![
            json!({"type":"context.append_loop_event","time":start-10,"event":{"type":"step.begin","uuid":id,"turnId":"0","step":1}}),
            json!({"type":"llm.request","time":start,"agentId":agent,"kind":"loop","turnStep":"0.1","provider":"openai","model":model}),
            json!({"type":"usage.record","time":start+900,"agentId":agent,"model":format!("kimi-code/{model}"),"usage":usage,"usageScope":"turn"}),
            json!({"type":"context.append_loop_event","time":start+1_000,"event":{"type":"step.end","uuid":id,"turnId":"0","step":1,"usage":usage,"messageId":id,"llmFirstTokenLatencyMs":200,"llmStreamDurationMs":800}}),
        ]
    }

    #[test]
    fn kimi_usage_records_reasoning_effort_and_backfills_unchanged_wires_once() {
        let db = Database::memory().unwrap();
        let root = tempfile::tempdir().unwrap();
        let mut records = request("step", "model", 1_700_000_000_000, 1_000, 1_000, 50);
        records[1]["thinkingEffort"] = json!("max");
        write_records(
            &root
                .path()
                .join("wd_project/session_one/agents/main/wire.jsonl"),
            &records,
        );
        assert_eq!(sync_sessions(&db, root.path()).unwrap().imported, 1);
        let effort = |db: &Database| -> Option<String> {
            db.conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT reasoning_effort FROM proxy_request_logs",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(effort(&db).as_deref(), Some("max"));

        // Rows imported before the column existed: the unchanged wire is read once more.
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE proxy_request_logs SET reasoning_effort = NULL;
                 UPDATE session_log_sync SET reasoning_effort_synced = 0;",
            )
            .unwrap();
        let result = sync_sessions(&db, root.path()).unwrap();
        assert_eq!((result.imported, result.skipped), (1, 0));
        assert_eq!(effort(&db).as_deref(), Some("max"));
        assert_eq!(sync_sessions(&db, root.path()).unwrap().files_scanned, 0);
    }

    /// Newer wires have no `llm.request`: the thinking level comes from the session settings
    /// and the model from the alias in `usage.record`.
    #[test]
    fn kimi_usage_reads_wires_without_request_events_and_backfills_recent_ones() {
        let db = Database::memory().unwrap();
        // Peak pricing still needs the provider key that the model name no longer carries.
        db.conn
            .lock()
            .unwrap()
            .execute(
                r#"INSERT INTO providers (id, app_type, name, settings_config, meta) VALUES
                ('My DeepSeek','kimi','a','{"u":"https://api.deepseek.com","m":"deepseek-flash"}','{}')"#,
                [],
            )
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = root
            .path()
            .join("wd_project")
            .join("session_one")
            .join("agents")
            .join("main")
            .join("wire.jsonl");
        // Monday 2026-12-21, 10:00 Beijing time
        let start = 1_797_818_400_000;
        let mut records = vec![
            json!({"type":"profile.bind","agentId":"main","modelAlias":"My DeepSeek/deepseek-flash","thinkingEffort":"high","time":start-100}),
            json!({"type":"config.update","agentId":"main","thinkingEffort":"max","time":start-50}),
        ];
        records.extend(protocol_step(
            "main",
            "step",
            "My DeepSeek/deepseek-flash",
            start,
            50,
        ));
        write_records(&path, &records);
        assert_eq!(sync_sessions(&db, root.path()).unwrap().imported, 1);
        type Row = (String, String, Option<String>, Option<String>, String);
        let row = |db: &Database| -> Row {
            db.conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT model, request_model, reasoning_effort, pricing_tier, total_cost_usd
                     FROM proxy_request_logs",
                    [],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
                .unwrap()
        };
        let imported = row(&db);
        assert_eq!(imported.0, "deepseek-flash");
        assert_eq!(imported.1, "deepseek-flash");
        assert_eq!(imported.2.as_deref(), Some("max"));
        assert_eq!(imported.3.as_deref(), Some("peak"));

        // What the previous parser left behind.
        let downgrade = |db: &Database| {
            db.conn
                .lock()
                .unwrap()
                .execute_batch(
                    "UPDATE proxy_request_logs SET model = 'My DeepSeek/deepseek-flash',
                        request_model = 'My DeepSeek/deepseek-flash', reasoning_effort = NULL;
                     UPDATE session_log_sync SET parser_state = 'step-usage-v2';",
                )
                .unwrap();
        };
        downgrade(&db);
        let result = sync_sessions(&db, root.path()).unwrap();
        assert_eq!((result.files_scanned, result.imported), (1, 1));
        assert_eq!(row(&db), imported);
        assert_eq!(sync_sessions(&db, root.path()).unwrap().files_scanned, 0);

        // Wires idle past the detail retention are not read again.
        let idle = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(idle)
            .unwrap();
        sync_sessions(&db, root.path()).unwrap();
        downgrade(&db);
        assert_eq!(sync_sessions(&db, root.path()).unwrap().files_scanned, 0);
    }

    #[test]
    fn kimi_usage_keeps_recorded_cost_when_only_the_provider_key_is_dropped() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        let records = protocol_step(
            "main",
            "one",
            "deepseek/deepseek-flash",
            1_700_000_000_000,
            50,
        );
        write_records(&path, &records);
        sync_file(&db, &path, "main", "session", "file", 1).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE proxy_request_logs SET model = 'deepseek/deepseek-flash', total_cost_usd = '1.5',
                 pricing_tier = 'peak'",
                [],
            )
            .unwrap();
        sync_file(&db, &path, "main", "session", "file", 2).unwrap();
        let row: (String, String) = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT model, total_cost_usd FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, ("deepseek-flash".into(), "1.5".into()));
    }

    #[test]
    fn kimi_usage_imports_subagent_wires_once() {
        let db = Database::memory().unwrap();
        let root = tempfile::tempdir().unwrap();
        let session = root.path().join("wd_project/session_one/agents");
        write_records(
            &session.join("main/wire.jsonl"),
            &[
                request("main-step", "main-model", 1_700_000_000_000, 1_000, 1_000, 50),
                // The parent only records lifecycle events for its subagents.
                vec![json!({"type":"subagent.spawned","subagentId":"agent-0","time":1_700_000_001_000i64})],
            ]
            .concat(),
        );
        let mut child = vec![
            json!({"type":"agent.message.appended","time":1_700_000_001_000i64,"message":{"message":{"role":"user","content":[]},"meta":{}}}),
        ];
        child.extend(subagent_step(
            "agent-0",
            "child-1",
            "child-model",
            1_700_000_002_000,
            70,
        ));
        child.extend(subagent_step(
            "agent-0",
            "child-2",
            "child-model",
            1_700_000_004_000,
            90,
        ));
        // Requests attributed to another agent must not leak into this wire's models.
        child.push(
            json!({"type":"llm.request","agentId":"agent-1","kind":"loop","model":"other-model"}),
        );
        write_records(&session.join("agent-0/wire.jsonl"), &child);

        let result = sync_sessions(&db, root.path()).unwrap();
        assert_eq!((result.files_scanned, result.imported), (2, 3));
        {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("SELECT model, output_tokens, latency_ms, session_id FROM proxy_request_logs ORDER BY created_at, output_tokens")
                .unwrap();
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(
                rows,
                vec![
                    ("main-model".into(), 50, 2_000, "session_one".into()),
                    ("child-model".into(), 70, 1_000, "session_one".into()),
                    ("child-model".into(), 90, 1_000, "session_one".into()),
                ]
            );
        }
        // Unchanged wires are skipped; a forced rescan finds every step already recorded.
        assert_eq!(sync_sessions(&db, root.path()).unwrap().files_scanned, 0);
        assert_eq!(
            sync_file(
                &db,
                &session.join("agent-0/wire.jsonl"),
                "agent-0",
                "session_one",
                "rescan",
                9
            )
            .unwrap()
            .imported,
            0
        );
    }

    #[test]
    fn kimi_usage_retries_incomplete_tail() {
        let db = Database::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wire.jsonl");
        fs::write(&path, "{\"type\":").unwrap();
        assert_eq!(
            sync_file(&db, &path, "main", "s", "partial", 1)
                .unwrap()
                .imported,
            0
        );
        let cursor: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT last_line_offset FROM session_log_sync WHERE file_path='partial'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cursor, 0);
    }
}
