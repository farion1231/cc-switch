//! Upgrade retained session rows while the original rollout is still available.
//! Keep the line cursor intact: replaying inserts could resurrect expired usage.

use super::*;

pub(super) const VERSION: &str = "codex-timing-v2";

pub(super) fn mark_checked(db: &Database, path: &str) -> Result<(), AppError> {
    lock_conn!(db.conn)
        .prepare_cached(
            "UPDATE session_log_sync SET parser_state = ?1
             WHERE file_path = ?2 AND (parser_state IS NULL OR parser_state <> ?1)",
        )?
        .execute([VERSION, path])?;
    Ok(())
}

// The Codex request ID prefix selects one rollout. An app_type or model index
// scan here would revisit the entire retained history for every old file.
pub(super) fn has_retained_usage(
    db: &Database,
    path: &Path,
    needs_reprice: bool,
) -> Result<bool, AppError> {
    let Some(id) = thread_id_from_filename(path) else {
        return Ok(false);
    };
    let sql = if needs_reprice {
        "SELECT EXISTS(SELECT 1 FROM proxy_request_logs
         WHERE request_id GLOB ?1 AND data_source = 'codex_session'
           AND (lower(model) GLOB 'gpt-6*' OR first_token_ms IS NOT NULL))"
    } else {
        "SELECT EXISTS(SELECT 1 FROM proxy_request_logs
         WHERE request_id GLOB ?1 AND data_source = 'codex_session'
           AND first_token_ms IS NOT NULL)"
    };
    let found: bool = lock_conn!(db.conn).prepare_cached(sql)?.query_row(
        [format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{id}:*")],
        |row| row.get(0),
    )?;
    if !found {
        mark_checked(db, &path.to_string_lossy())?;
    }
    Ok(found)
}

pub(super) fn repair_timings(
    db: &Database,
    parsed: &ParsedCodexFile,
    id: &str,
    replay_prefix: usize,
    offset: i64,
) -> Result<(), AppError> {
    let request_ids: Vec<String> = parsed
        .token_events
        .iter()
        .skip(replay_prefix)
        .filter_map(|event| {
            if event.line_offset > offset {
                return None;
            }
            let index = event.event_index?;
            if event.timing.and_then(|t| t.first_token_ms).is_some() {
                return None;
            }
            Some(format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{id}:{index}"))
        })
        .collect();
    let mut updated = 0usize;
    for batch in request_ids.chunks(CODEX_INSERT_BATCH_SIZE) {
        let conn = lock_conn!(db.conn);
        let tx = conn.unchecked_transaction()?;
        for request_id in batch {
            updated += tx
                .prepare_cached(
                    "UPDATE proxy_request_logs SET first_token_ms = NULL
                     WHERE request_id = ?1 AND data_source = 'codex_session'
                       AND first_token_ms IS NOT NULL",
                )?
                .execute([request_id])?;
        }
        tx.commit()?;
    }
    if updated > 0 {
        crate::usage_events::notify_log_recorded();
    }
    Ok(())
}

pub(super) fn repair(
    db: &Database,
    parsed: &ParsedCodexFile,
    id: &str,
    replay_prefix: usize,
    offset: i64,
    cache: &mut HashMap<String, Option<ModelPricing>>,
) -> Result<(), AppError> {
    let events = parsed
        .token_events
        .iter()
        .skip(replay_prefix)
        .chain(&parsed.usage_record_events)
        .filter(|event| {
            event.line_offset <= offset
                && (event.speed != SpeedTier::Standard
                    || event.delta.input > codex_pricing::LONG_CONTEXT_THRESHOLD)
                && codex_pricing::supports_tiers(&event.model)
        })
        .collect::<Vec<_>>();
    for batch in events.chunks(CODEX_INSERT_BATCH_SIZE) {
        let conn = lock_conn!(db.conn);
        let tx = conn.unchecked_transaction()?;
        for event in batch {
            let Some(suffix) = event
                .event_index
                .map(|idx| idx.to_string())
                .or_else(|| event.request_suffix.clone())
            else {
                continue;
            };
            let Some(timestamp) = event
                .timestamp
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            else {
                continue;
            };
            let model = &event.model;
            let usage = codex_usage(&event.delta, model);
            let price = cache
                .entry(model.clone())
                .or_insert_with(|| find_codex_pricing(&tx, model));
            let multiplier = codex_pricing::multiplier(model, event.speed, timestamp.timestamp());
            let costs = codex_costs(&usage, model, price, multiplier);
            let legacy = cost_columns("codex", &usage, price.as_ref(), Decimal::ONE);
            let standard = codex_costs(&usage, model, price, Decimal::ONE);

            // Only replace the old estimate, a zero amount or the standard rate
            // just calculated by startup backfill. Preserve custom historical costs.
            tx.prepare_cached(
                "UPDATE proxy_request_logs SET input_cost_usd=?1, output_cost_usd=?2,
                    cache_read_cost_usd=?3, cache_creation_cost_usd=?4,
                    total_cost_usd=?5, cost_multiplier=?6, pricing_tier=?17
                 WHERE request_id=?7 AND app_type='codex' AND data_source='codex_session'
                    AND model=?8 AND created_at=?9 AND input_tokens=?10 AND output_tokens=?11
                    AND cache_read_tokens=?12 AND cache_creation_tokens=?13
                    AND input_token_semantics=?14 AND pricing_model IS NULL
                    AND CAST(cost_multiplier AS REAL)=1
                    AND CAST(total_cost_usd AS REAL) IN (0, CAST(?15 AS REAL), CAST(?16 AS REAL))",
            )?
            .execute(rusqlite::params![
                costs[0],
                costs[1],
                costs[2],
                costs[3],
                costs[4],
                multiplier.to_string(),
                format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{id}:{suffix}"),
                model,
                timestamp.timestamp(),
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_read_tokens,
                usage.cache_creation_tokens,
                INPUT_TOKEN_SEMANTICS_TOTAL,
                legacy[4],
                standard[4],
                codex_pricing::pricing_tier(
                    "codex",
                    model,
                    event.speed,
                    timestamp.timestamp(),
                    usage.input_tokens
                )
            ])?;
        }
        tx.commit()?;
    }
    Ok(())
}
