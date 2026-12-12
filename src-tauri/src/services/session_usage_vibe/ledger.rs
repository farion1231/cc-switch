use super::*;
use rusqlite::{params, Connection, OptionalExtension, Transaction};

impl SummaryTokens {
    fn add(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cached_input = self.cached_input.saturating_add(other.cached_input);
    }

    fn cover(&mut self, other: Self) {
        self.input = self.input.max(other.input);
        self.output = self.output.max(other.output);
        self.cached_input = self.cached_input.max(other.cached_input.min(other.input));
    }

    fn difference(self, known: Self) -> Self {
        let input = self.input.saturating_sub(known.input);
        Self {
            input,
            output: self.output.saturating_sub(known.output),
            cached_input: self
                .cached_input
                .saturating_sub(known.cached_input)
                .min(input),
        }
    }
}

/// One balance per native session, including when its files are copied or moved.
/// Only individual journal events advance detail. A restored event can therefore
/// replace the part of a previous estimate that it now explains.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct SessionLedger {
    pub(super) directory: String,
    pub(super) confirmed_initial: InitialProjection,
    #[serde(default)]
    pub(super) missing_attribution: Option<MissingAttribution>,
    detail: SummaryTokens,
    summary: SummaryTokens,
    confirmed_summary: bool,
    next_sequence: u64,
    legacy_archive_cutoff: Option<i64>,
}

impl SessionLedger {
    pub(super) fn load(
        tx: &Transaction<'_>,
        key: &str,
        sid: &str,
        cursors: &SyncCursors,
    ) -> Result<Self, AppError> {
        let state = tx
            .query_row(
                "SELECT parser_state FROM session_log_sync WHERE file_path=?1",
                [key],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if let Some(state) = state {
            return serde_json::from_str(&state)
                .map_err(|e| AppError::Config(format!("Invalid Vibe session ledger: {e}")));
        }
        Self::from_previous_import(tx, sid, cursors)
    }

    fn from_previous_import(
        conn: &Connection,
        sid: &str,
        cursors: &SyncCursors,
    ) -> Result<Self, AppError> {
        let events = format!("vibe:{sid}:*");
        let estimates = format!("vibe:{sid}:compacted:[0-9]*");
        let detail = conn.query_row(
            "SELECT COALESCE(SUM(input_tokens + cache_read_tokens + cache_creation_tokens),0),
                    COALESCE(SUM(output_tokens),0),COALESCE(SUM(cache_read_tokens),0)
             FROM proxy_request_logs WHERE request_id GLOB ?1 AND request_id NOT GLOB ?2 AND data_source=?3",
            params![events, estimates, VIBE_DATA_SOURCE],
            |r| Ok(SummaryTokens {
                input: r.get(0)?,
                output: r.get(1)?,
                cached_input: r.get(2)?,
            }),
        )?;
        let mut ledger = Self {
            detail,
            ..Default::default()
        };
        let (pruned_details, opaque_estimates): (bool, bool) = conn.query_row(
            "SELECT COALESCE(MAX(d.request_id NOT GLOB ?2),0),
                    COALESCE(MAX(d.request_id GLOB ?2 AND NOT EXISTS
                      (SELECT 1 FROM session_log_sync s WHERE s.file_path='vibe:archived:' || d.request_id)),0)
             FROM session_usage_dedup d WHERE d.data_source=?3 AND d.request_id GLOB ?1
               AND NOT EXISTS (SELECT 1 FROM proxy_request_logs l WHERE l.request_id=d.request_id)",
            params![events, estimates, VIBE_DATA_SOURCE],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // A v1 ledger was keyed by a physical path and counted both details and
        // estimates. With all details still in SQLite, the rows above are the
        // source of truth even if an earlier run already double-counted a copy.
        let estimates = baseline_total(&baselines(conn, sid)?);
        if pruned_details || opaque_estimates {
            #[derive(Deserialize)]
            struct OldLedger {
                accounted_input: u64,
                accounted_output: u64,
                accounted_cache_read: u64,
                compacted_seq: u64,
            }
            let suffix = format!("/{sid}/listing-summary.json");
            let mut covered = SummaryTokens::default();
            let mut last_sync = None;
            for (k, c) in cursors {
                if !k.starts_with("vibe:session:v1:") || !k.replace('\\', "/").ends_with(&suffix) {
                    continue;
                }
                let old: OldLedger = serde_json::from_str(c.parser_state.as_deref().unwrap_or(""))
                    .map_err(|e| {
                        AppError::Config(format!("Invalid previous Vibe session ledger: {e}"))
                    })?;
                covered.cover(SummaryTokens {
                    input: old.accounted_input,
                    output: old.accounted_output,
                    cached_input: old.accounted_cache_read,
                });
                ledger.next_sequence = ledger.next_sequence.max(old.compacted_seq);
                last_sync = last_sync.max(Some(c.last_synced_at));
            }
            if last_sync.is_none() {
                return Err(AppError::Config(
                    "The previous Vibe session ledger is missing for archived usage.".into(),
                ));
            }
            ledger.detail.cover(covered.difference(estimates));
            if opaque_estimates {
                ledger.legacy_archive_cutoff = last_sync;
            }
        }
        // A missing summary or an unfinished tail is not a zero balance. Until
        // the first complete native snapshot, preserve what v1 already counted.
        ledger.summary = ledger.detail;
        ledger.summary.add(estimates);
        Ok(ledger)
    }

    pub(super) fn record(&mut self, req: &ParsedRequest) {
        self.detail.add(SummaryTokens {
            input: req.raw_input,
            output: req.output,
            cached_input: req.cache_read,
        });
    }

    pub(super) fn legacy_covers(&self, time: i64) -> bool {
        self.legacy_archive_cutoff
            .is_some_and(|cutoff| time <= cutoff)
    }

    pub(super) fn accept_summary(&mut self, summary: SummaryTokens) {
        if !self.confirmed_summary {
            self.summary = SummaryTokens::default();
            self.confirmed_summary = true;
        }
        self.summary.cover(summary);
    }

    pub(super) fn reconcile(
        &mut self,
        conn: &Connection,
        sid: &str,
        descriptor: &SessionDescriptor,
        earliest: Option<i64>,
        pricing: &mut PricingCache,
        result: &mut VibeChanges,
    ) -> Result<(), AppError> {
        let target = self.summary.difference(self.detail);
        let old = baselines(conn, sid)?;
        let balance = baseline_total(&old);
        self.next_sequence = old
            .iter()
            .filter_map(|b| b.id.rsplit(':').next()?.parse::<u64>().ok())
            .map(|n| n.saturating_add(1))
            .max()
            .unwrap_or(0)
            .max(self.next_sequence);
        if balance == target {
            return Ok(());
        }
        let mut remaining = target;
        // Retain the original date and model for amounts already attributed.
        // Backfill replaces estimates first; only genuinely new uncovered usage
        // gets the timestamp/model of the current snapshot.
        for mut b in old {
            let cached_input = b.tokens.cached_input.min(remaining.cached_input);
            let fresh = (b.tokens.input - b.tokens.cached_input)
                .min(remaining.input - remaining.cached_input);
            let kept = SummaryTokens {
                input: fresh + cached_input,
                output: b.tokens.output.min(remaining.output),
                cached_input,
            };
            remaining = remaining.difference(kept);
            if kept != b.tokens {
                b.withdraw(conn)?;
                result.revised_usage = true;
                if kept != SummaryTokens::default() {
                    b.tokens = kept;
                    b.insert(conn, &descriptor.logical_session_id, pricing)?;
                }
            }
        }
        if remaining != SummaryTokens::default() {
            let seq = self.next_sequence;
            let id = format!("vibe:{sid}:compacted:{seq}");
            let created = resolve_compacted_timestamp_ms(descriptor, seq, earliest) / 1000;
            let estimate = Baseline {
                id,
                provider: descriptor.default_provider().into(),
                model: descriptor.default_model().into(),
                created,
                tokens: remaining,
                bucket: None,
            };
            estimate.insert(conn, &descriptor.logical_session_id, pricing)?;
            result.stats.imported += 1;
            self.next_sequence = self.next_sequence.saturating_add(1);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct ArchiveBucket {
    date: String,
    request_model: String,
    pricing_model: String,
    cost: String,
}

#[derive(Deserialize)]
struct Baseline {
    id: String,
    provider: String,
    model: String,
    created: i64,
    tokens: SummaryTokens,
    bucket: Option<ArchiveBucket>,
}

fn baseline_total(items: &[Baseline]) -> SummaryTokens {
    let mut total = SummaryTokens::default();
    for b in items {
        total.add(b.tokens);
    }
    total
}

fn baselines(conn: &Connection, sid: &str) -> Result<Vec<Baseline>, AppError> {
    let pattern = format!("vibe:{sid}:compacted:[0-9]*");
    let mut stmt = conn.prepare_cached(
        "SELECT request_id,provider_id,model,created_at,input_tokens+cache_read_tokens,output_tokens,cache_read_tokens
        FROM proxy_request_logs WHERE request_id GLOB ?1 AND data_source=?2",
    )?;
    let mut rows = stmt
        .query_map(params![pattern, VIBE_DATA_SOURCE], |r| {
            Ok(Baseline {
                id: r.get(0)?,
                provider: r.get(1)?,
                model: r.get(2)?,
                created: r.get(3)?,
                tokens: SummaryTokens {
                    input: r.get(4)?,
                    output: r.get(5)?,
                    cached_input: r.get(6)?,
                },
                bucket: None,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut stmt =
        conn.prepare_cached("SELECT parser_state FROM session_log_sync WHERE file_path GLOB ?1")?;
    for json in stmt.query_map([format!("vibe:archived:{pattern}")], |r| {
        r.get::<_, String>(0)
    })? {
        rows.push(
            serde_json::from_str(&json?)
                .map_err(|e| AppError::Database(format!("Invalid archived Vibe estimate: {e}")))?,
        );
    }
    rows.sort_by_key(|b| {
        b.id.rsplit(':')
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
    });
    Ok(rows)
}

/// Save the contribution actually about to be rolled up, after pricing backfill
/// and using the same SQLite local day and grouping columns as the archive.
pub(crate) fn remember_archived_estimates(
    conn: &Connection,
    cutoff: i64,
    effective_filter: &str,
) -> Result<(), AppError> {
    conn.execute(
        &format!("INSERT OR REPLACE INTO session_log_sync (file_path,last_modified,last_line_offset,last_synced_at,parser_state)
         SELECT 'vibe:archived:' || request_id,0,0,unixepoch(),json_object(
           'id',request_id,'provider',provider_id,'model',model,'created',created_at,
           'tokens',json_object('input',input_tokens+cache_read_tokens,'output',output_tokens,'cached_input',cache_read_tokens),
           'bucket',json_object('date',date(created_at,'unixepoch','localtime'),'request_model',COALESCE(request_model,''),
                    'pricing_model',COALESCE(pricing_model,''),'cost',total_cost_usd))
         FROM proxy_request_logs l WHERE app_type='vibe' AND data_source='vibe_session'
           AND request_id GLOB 'vibe:*:compacted:[0-9]*' AND created_at < ?1 AND {effective_filter}"), [cutoff])?;
    Ok(())
}

impl Baseline {
    fn insert(
        &self,
        conn: &Connection,
        session: &str,
        pricing: &mut PricingCache,
    ) -> Result<(), AppError> {
        let req = ParsedRequest {
            request_id: self.id.clone(),
            model: None,
            provider: None,
            created_ms: None,
            latency_ms: 0,
            status_code: 200,
            error_message: None,
            raw_input: self.tokens.input,
            fresh_input: self.tokens.input - self.tokens.cached_input,
            output: self.tokens.output,
            cache_read: self.tokens.cached_input,
            cache_write: 0,
        };
        conn.execute(
            "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, ?2, 1)",
            params![VIBE_DATA_SOURCE, self.id],
        )?;
        if !insert_log(
            conn,
            &req,
            &self.model,
            &self.provider,
            session,
            self.created,
            pricing,
        )? {
            return Err(AppError::Database(
                "Vibe estimate conflicts with an existing request".into(),
            ));
        }
        Ok(())
    }

    fn withdraw(&self, conn: &Connection) -> Result<(), AppError> {
        if let Some(bucket) = &self.bucket {
            let changed = conn.execute(
                "UPDATE usage_daily_rollups SET
                input_tokens=input_tokens-?6,output_tokens=output_tokens-?7,cache_read_tokens=cache_read_tokens-?8,
                total_cost_usd=CAST(MAX(0,CAST(total_cost_usd AS REAL)-CAST(?9 AS REAL)) AS TEXT),
                avg_latency_ms=CASE WHEN request_count>1 THEN avg_latency_ms*1.0*request_count/(request_count-1) ELSE 0 END,
                request_count=request_count-1,success_count=success_count-1
                WHERE date=?1 AND app_type='vibe' AND provider_id=?2 AND model=?3 AND request_model=?4 AND pricing_model=?5
                  AND request_count>=1 AND success_count>=1 AND input_tokens>=?6 AND output_tokens>=?7 AND cache_read_tokens>=?8",
                params![
                    bucket.date, self.provider, self.model, bucket.request_model, bucket.pricing_model,
                    u64_to_sql_i64(self.tokens.input - self.tokens.cached_input),
                    u64_to_sql_i64(self.tokens.output), u64_to_sql_i64(self.tokens.cached_input), bucket.cost,
                ],
            )?;
            if changed != 1 {
                return Err(AppError::Database(
                    "Archived Vibe estimate does not match its daily usage bucket".into(),
                ));
            }
            conn.execute(
                "DELETE FROM usage_daily_rollups WHERE date=?1 AND app_type='vibe' AND provider_id=?2 AND model=?3
                AND request_model=?4 AND pricing_model=?5 AND request_count=0",
                params![bucket.date, self.provider, self.model, bucket.request_model, bucket.pricing_model],
            )?;
            conn.execute(
                "DELETE FROM session_log_sync WHERE file_path=?1",
                [format!("vibe:archived:{}", self.id)],
            )?;
        } else {
            conn.execute(
                "DELETE FROM proxy_request_logs WHERE request_id=?1 AND data_source=?2",
                params![self.id, VIBE_DATA_SOURCE],
            )?;
        }
        conn.execute(
            "DELETE FROM session_usage_dedup WHERE data_source=?1 AND request_id=?2",
            params![VIBE_DATA_SOURCE, self.id],
        )?;
        Ok(())
    }
}
