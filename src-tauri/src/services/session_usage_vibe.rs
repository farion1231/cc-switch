//! Native Mistral Vibe (`unified` v1) session usage importer.
//!
//! Reads per-completion journal events from `$VIBE_HOME/logs/session/unified/<id>/journal/*.jsonl`
//! alongside `$VIBE_HOME/logs/session/unified/<id>/listing-summary.json` and reconciles any
//! older pre-compaction prefix into `proxy_request_logs` using a durable ledger in `session_log_sync`.

use crate::{
    database::{lock_conn, Database},
    error::AppError,
    proxy::usage::{
        calculator::{CostCalculator, ModelPricing},
        parser::TokenUsage,
    },
    services::{
        session_usage::{
            estimated_latency_ms, metadata_modified_nanos, SessionSyncResult, SyncCursor,
            SyncCursors,
        },
        sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH,
        usage_stats::find_model_pricing,
    },
    vibe_config::{
        normalize_api_base, read_bytes, retry_windows_file_lock, UsageConfigSnapshot,
        OFFICIAL_PROVIDER_ID as VIBE_OFFICIAL_PROVIDER_ID,
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};
mod ledger;
pub(crate) use ledger::remember_archived_estimates;
use ledger::SessionLedger;

pub(crate) const VIBE_DATA_SOURCE: &str = "vibe_session";
pub(crate) const VIBE_APP_TYPE: &str = "vibe";
pub(crate) const VIBE_PROVIDER_PLACEHOLDER: &str = "_vibe_session";
const UNKNOWN_MODEL: &str = "unknown";

const JOURNAL_CURSOR_PREFIX: &str = "vibe:journal:v2:";
const SESSION_CURSOR_PREFIX: &str = "vibe:session:v2:";
const MAX_JSON_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OPEN_INTENTS: usize = 128;
const MAX_ERROR_MESSAGE_LEN: usize = 512;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct JournalParserState {
    last_time_ms: Option<i64>,
    #[serde(default)]
    boundary_digest: Option<[u8; 16]>,
    #[serde(default)]
    initial_proj_model: Option<String>,
    #[serde(default)]
    initial_proj_provider: Option<String>,
    current_model: Option<String>,
    current_provider: Option<String>,
    #[serde(default)]
    confirmed_initial: InitialProjection,
    open_intents: Vec<(String, i64)>,
    pending_failure: Option<PendingFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingFailure {
    action_id: String,
    start_ms: Option<i64>,
    error_code: Option<String>,
    error_message: Option<String>,
    model: Option<String>,
    provider: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SummaryTokens {
    input: u64,
    output: u64,
    cached_input: u64,
}

#[derive(Debug, Clone)]
struct ParsedRequest {
    request_id: String,
    model: Option<String>,
    provider: Option<String>,
    created_ms: Option<i64>,
    latency_ms: i64,
    status_code: i64,
    error_message: Option<String>,
    raw_input: u64,
    fresh_input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

#[derive(Debug, Clone)]
struct SessionDescriptor {
    logical_session_id: String,
    created_at_ms: Option<i64>,
    updated_at_ms: Option<i64>,
    summary_tokens: Option<SummaryTokens>,
    oldest_gen_updated_at_ms: Option<i64>,
    resolved_model: Option<String>,
    resolved_provider: Option<String>,
    legacy_endpoint_provider: Option<String>,
    stale_projected_model: Option<String>,
    stale_projected_provider: Option<String>,
}

impl SessionDescriptor {
    fn default_model(&self) -> &str {
        self.resolved_model.as_deref().unwrap_or(UNKNOWN_MODEL)
    }

    fn default_provider(&self) -> &str {
        self.resolved_provider
            .as_deref()
            .unwrap_or(VIBE_PROVIDER_PLACEHOLDER)
    }
}

/// Sync Mistral Vibe unified session logs into `proxy_request_logs`.
pub(crate) fn sync_vibe_usage(
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let root = crate::session_manager::providers::vibe::root().map_err(AppError::Config)?;
    let config = crate::vibe_config::usage_config_snapshot()?;
    sync_vibe_root_with_cursors(db, &root, &config, cursors)
}

#[cfg(test)]
pub(crate) fn sync_vibe_root(
    db: &Database,
    root: &Path,
    config: &UsageConfigSnapshot,
) -> Result<SessionSyncResult, AppError> {
    let cursors = crate::services::session_usage::load_sync_cursors(db)?;
    sync_vibe_root_with_cursors(db, root, config, &cursors)
}

#[derive(Default)]
struct VibeChanges {
    stats: SessionSyncResult,
    revised_usage: bool,
}

fn sync_vibe_root_with_cursors(
    db: &Database,
    root: &Path,
    config: &UsageConfigSnapshot,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SessionSyncResult::default());
        }
        Err(error) => return Err(AppError::io(root, error)),
    };

    let mut session_dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| AppError::io(root, error))?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !is_valid_session_id(&name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() {
            continue;
        }
        let path = entry.path();
        if path.join("journal").is_dir() || path.join("listing-summary.json").is_file() {
            session_dirs.push((name, path));
        }
    }
    session_dirs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut result = SessionSyncResult::default();
    let mut revised_usage = false;
    let mut parent_cache: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();

    for (dir_session_id, session_dir) in session_dirs {
        match sync_session_dir(
            db,
            root,
            &dir_session_id,
            &session_dir,
            config,
            cursors,
            &mut parent_cache,
        ) {
            Ok(part) => {
                result.merge(part.stats);
                revised_usage |= part.revised_usage;
            }
            Err(error) => result
                .errors
                .push(format!("Vibe session {dir_session_id}: {error}")),
        }
    }

    // The shared sync pass already notifies on inserts. A late correction
    // refreshes the same dashboard without inflating the imported count.
    if revised_usage && result.imported == 0 {
        crate::usage_events::notify_log_recorded();
    }
    Ok(result)
}

fn is_valid_session_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

struct JournalFileMeta {
    path: PathBuf,
    cursor_key: String,
    modified: i64,
    size: i64,
}

fn collect_journal_metas(
    session_dir: &Path,
    session_id: &str,
) -> Result<Vec<JournalFileMeta>, AppError> {
    let journal_dir = session_dir.join("journal");
    if !journal_dir.is_dir() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(&journal_dir).map_err(|e| AppError::io(&journal_dir, e))?;
    let mut paths = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "jsonl")
            && entry.file_type().is_ok_and(|ft| ft.is_file())
        {
            paths.push(path);
        }
    }
    paths.sort();

    let mut metas = Vec::with_capacity(paths.len());
    for path in paths {
        let meta = fs::metadata(&path).map_err(|e| AppError::io(&path, e))?;
        let cursor_key = format!(
            "{JOURNAL_CURSOR_PREFIX}{session_id}:{}",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        metas.push(JournalFileMeta {
            modified: metadata_modified_nanos(&meta),
            size: meta.len() as i64,
            cursor_key,
            path,
        });
    }
    Ok(metas)
}

fn is_journal_unchanged(meta: &JournalFileMeta, cursor: Option<&SyncCursor>) -> bool {
    cursor.is_some_and(|c| {
        c.last_modified == meta.modified
            && c.last_byte_offset == Some(meta.size)
            && c.parser_state.is_some()
    })
}

fn sync_session_dir(
    db: &Database,
    root: &Path,
    dir_session_id: &str,
    session_dir: &Path,
    config: &UsageConfigSnapshot,
    cursors: &SyncCursors,
    parent_cache: &mut HashMap<String, (Option<String>, Option<String>)>,
) -> Result<VibeChanges, AppError> {
    let journal_metas = collect_journal_metas(session_dir, dir_session_id)?;
    let summary_path = session_dir.join("listing-summary.json");
    let summary_stat = match fs::metadata(&summary_path) {
        Ok(meta) if meta.is_file() => Some((metadata_modified_nanos(&meta), meta.len() as i64)),
        Ok(_) => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(AppError::io(&summary_path, e)),
    };
    let session_key = format!("{SESSION_CURSOR_PREFIX}{dir_session_id}");
    let summary_cursor = cursors.get(&session_key);
    let directory = session_dir.to_string_lossy();
    let previous = summary_cursor
        .and_then(|c| c.parser_state.as_deref())
        .map(serde_json::from_str::<SessionLedger>)
        .transpose()
        .map_err(|e| AppError::Config(format!("Invalid Vibe session ledger: {e}")))?;
    let same_directory = previous
        .as_ref()
        .is_some_and(|ledger| ledger.directory == directory);
    let summary_unchanged = summary_stat.is_none_or(|(modified, size)| {
        summary_cursor.is_some_and(|c| c.last_modified == modified && c.last_line_offset == size)
    });
    let unchanged = same_directory
        && summary_unchanged
        && journal_metas
            .iter()
            .all(|m| is_journal_unchanged(m, cursors.get(&m.cursor_key)));
    let missing = previous.as_ref().and_then(|l| l.missing_attribution);
    if unchanged && missing == Some(MissingAttribution::default()) {
        return Ok(VibeChanges::default());
    }

    let mut descriptor = load_session_descriptor(
        root,
        dir_session_id,
        session_dir,
        config,
        parent_cache,
        &mut HashSet::new(),
    )?;
    if unchanged && missing.is_some_and(|m| !m.can_resolve(&descriptor)) {
        return Ok(VibeChanges::default());
    }
    // Cursors written before endpoint matching was corrected may contain the
    // parent relay. Replay retained events once to preserve explicit providers.
    if missing.is_some() {
        descriptor.legacy_endpoint_provider = None;
    }
    let mut confirmed = previous.map(|l| l.confirmed_initial).unwrap_or_default();
    confirmed.apply(&mut descriptor);
    let mut batch = scan_journals(
        &journal_metas,
        dir_session_id,
        cursors,
        same_directory && descriptor.legacy_endpoint_provider.is_none(),
        &descriptor,
    )?;
    // If a later explicit switch reaches the catalogue model, the earlier,
    // different projection described a real interval. Revisit retained events,
    // including any that an earlier incremental sync tentatively attributed.
    if batch.confirmed_initial.apply(&mut descriptor) {
        confirmed.merge(batch.confirmed_initial);
        batch = scan_journals(&journal_metas, dir_session_id, cursors, false, &descriptor)?;
    }
    let JournalBatch {
        requests,
        updates,
        complete,
        ..
    } = batch;
    let mut result = VibeChanges::default();
    result.stats.files_scanned = updates.len() as u32;
    let earliest = requests.iter().filter_map(|r| r.created_ms).min();
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    let mut pricing = HashMap::new();
    let mut ledger = SessionLedger::load(&tx, &session_key, dir_session_id, cursors)?;
    ledger.directory = directory.into_owned();
    ledger.confirmed_initial.merge(confirmed);
    if let Some(summary) = descriptor.summary_tokens.filter(|_| complete) {
        ledger.accept_summary(summary);
    }
    for req in &requests {
        import_event(
            &tx,
            req,
            &descriptor,
            &mut ledger,
            &mut pricing,
            &mut result,
        )?;
    }
    ledger.reconcile(
        &tx,
        dir_session_id,
        &descriptor,
        earliest,
        &mut pricing,
        &mut result,
    )?;
    ledger.missing_attribution = Some(backfill_missing_attribution(
        &tx,
        dir_session_id,
        &descriptor,
        &mut pricing,
        &mut result,
    )?);
    for (meta, end, json) in updates {
        update_vibe_cursor(
            &tx,
            &meta.cursor_key,
            meta.modified,
            meta.size,
            Some(end),
            &json,
        )?;
    }
    let (modified, size) = summary_stat.unwrap_or((0, -1));
    let json = serde_json::to_string(&ledger).map_err(|e| AppError::Config(e.to_string()))?;
    update_vibe_cursor(&tx, &session_key, modified, size, None, &json)?;
    if result.stats.files_scanned == 0 && summary_stat.is_some() {
        result.stats.files_scanned = 1;
    }
    tx.commit()?;
    Ok(result)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct InitialProjection {
    model: Option<String>,
    provider: Option<String>,
}

impl InitialProjection {
    fn apply(&self, descriptor: &mut SessionDescriptor) -> bool {
        let model = self.model.is_some() && self.model == descriptor.stale_projected_model;
        let provider =
            self.provider.is_some() && self.provider == descriptor.stale_projected_provider;
        if model {
            descriptor.stale_projected_model = None;
        }
        if provider {
            descriptor.stale_projected_provider = None;
        }
        model || provider
    }

    fn merge(&mut self, other: Self) {
        if other.model.is_some() {
            self.model = other.model;
        }
        if other.provider.is_some() {
            self.provider = other.provider;
        }
    }
}

struct JournalBatch<'a> {
    requests: Vec<ParsedRequest>,
    updates: Vec<(&'a JournalFileMeta, i64, String)>,
    complete: bool,
    confirmed_initial: InitialProjection,
}

fn scan_journals<'a>(
    journal_metas: &'a [JournalFileMeta],
    dir_session_id: &str,
    cursors: &SyncCursors,
    use_checkpoints: bool,
    descriptor: &SessionDescriptor,
) -> Result<JournalBatch<'a>, AppError> {
    let mut requests = Vec::new();
    let mut updates = Vec::new();
    let mut complete = true;
    let mut replay_following = false;
    let segment_prefix = format!("{JOURNAL_CURSOR_PREFIX}{dir_session_id}:");
    // The last on-disk generation may already have disappeared when polling resumes.
    let first = journal_metas
        .first()
        .and_then(|meta| meta.cursor_key.strip_prefix(&segment_prefix));
    let legacy_directory = format!("/{dir_session_id}/journal");
    let predecessor = cursors
        .iter()
        .filter_map(|(key, cursor)| {
            // Recover pending actions from an already-rotated v1 file on upgrade.
            let (segment, current_version) = if let Some(name) = key.strip_prefix(&segment_prefix) {
                (name, true)
            } else {
                let path = key.strip_prefix("vibe:journal:v1:")?;
                let (directory, name) = path.rsplit_once(['/', '\\'])?;
                if !directory.replace('\\', "/").ends_with(&legacy_directory) {
                    return None;
                }
                (name, false)
            };
            if first.is_some_and(|name| segment >= name) {
                return None;
            }
            Some((
                (segment, current_version, cursor.last_synced_at),
                cursor.parser_state.as_deref()?,
            ))
        })
        .max_by_key(|(order, _)| *order);
    let mut state = predecessor
        .and_then(|(_, s)| serde_json::from_str(s).ok())
        .unwrap_or_default();
    for meta in journal_metas {
        let cursor = cursors.get(&meta.cursor_key);
        let checkpoint = cursor.and_then(|c| {
            Some((
                c.last_byte_offset?,
                serde_json::from_str::<JournalParserState>(c.parser_state.as_deref()?).ok()?,
            ))
        });
        let can_resume = use_checkpoints
            && !replay_following
            && cursor.is_some_and(|c| {
                meta.size > c.last_line_offset
                    || (meta.size == c.last_line_offset && meta.modified == c.last_modified)
            });
        let mut offset = 0;
        if let Some((saved_offset, saved_state)) =
            checkpoint.filter(|(n, _)| can_resume && *n >= 0 && *n <= meta.size)
        {
            if is_journal_unchanged(meta, cursor) {
                state = saved_state;
                continue;
            }
            // Restoring a longer copy can prepend an older event to the same
            // segment name. Only seek past bytes that still match the checkpoint.
            let matches = retry_windows_file_lock(|| {
                let mut file =
                    fs::File::open(&meta.path).map_err(|e| AppError::io(&meta.path, e))?;
                Ok(Some(journal_boundary(&mut file, saved_offset)?) == saved_state.boundary_digest)
            })?;
            if matches {
                state = saved_state;
                offset = saved_offset;
            }
        }
        let (end, tail, events) =
            parse_journal_increment(&meta.path, dir_session_id, offset, state, descriptor)?;
        state = tail;
        complete &= end == meta.size;
        replay_following = true;
        requests.extend(events);
        let serialized =
            serde_json::to_string(&state).map_err(|e| AppError::Config(e.to_string()))?;
        updates.push((meta, end, serialized));
    }
    // A failure is final even if Vibe never appends another record. Keep it in the
    // checkpoint as well so a later clock sample can refine its duration in place.
    if let Some(failed) = state.pending_failure {
        requests.push(build_failure_request(dir_session_id, failed, None));
    }

    Ok(JournalBatch {
        requests,
        updates,
        complete,
        confirmed_initial: state.confirmed_initial,
    })
}

type PricingCache = HashMap<String, Option<ModelPricing>>;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct MissingAttribution {
    model: bool,
    provider: bool,
}

impl MissingAttribution {
    fn can_resolve(self, descriptor: &SessionDescriptor) -> bool {
        (self.model && descriptor.default_model() != UNKNOWN_MODEL)
            || (self.provider && descriptor.default_provider() != VIBE_PROVIDER_PLACEHOLDER)
    }
}

/// Summary, generation, configuration or parent metadata can arrive after a
/// journal checkpoint. Repair retained rows using their own billed tokens,
/// even when the journal has since rotated. Never replace an identified field.
fn backfill_missing_attribution(
    conn: &rusqlite::Connection,
    sid: &str,
    descriptor: &SessionDescriptor,
    pricing: &mut PricingCache,
    result: &mut VibeChanges,
) -> Result<MissingAttribution, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT request_id, model, provider_id FROM proxy_request_logs
         WHERE request_id GLOB ?1 AND data_source=?2 AND (model=?3 OR provider_id=?4)",
    )?;
    let pending = stmt
        .query_map(
            rusqlite::params![
                format!("vibe:{sid}:*"),
                VIBE_DATA_SOURCE,
                UNKNOWN_MODEL,
                VIBE_PROVIDER_PLACEHOLDER
            ],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut missing = MissingAttribution::default();
    for (id, old_model, old_provider) in pending {
        let model = if old_model == UNKNOWN_MODEL {
            descriptor.default_model()
        } else {
            &old_model
        };
        let provider = if old_provider == VIBE_PROVIDER_PLACEHOLDER {
            descriptor.default_provider()
        } else {
            &old_provider
        };
        if model != old_model || provider != old_provider {
            update_log_attribution(conn, &id, &old_model, model, provider, pricing)?;
            result.revised_usage = true;
        }
        missing.model |= model == UNKNOWN_MODEL;
        missing.provider |= provider == VIBE_PROVIDER_PLACEHOLDER;
    }
    Ok(missing)
}

fn update_log_attribution(
    conn: &rusqlite::Connection,
    id: &str,
    old_model: &str,
    model: &str,
    provider: &str,
    pricing: &mut PricingCache,
) -> Result<(), AppError> {
    if model == old_model {
        conn.execute(
            "UPDATE proxy_request_logs SET provider_id=?2 WHERE request_id=?1",
            rusqlite::params![id, provider],
        )?;
        return Ok(());
    }
    let (input, output, cache_read, cache_write) = conn.query_row(
        "SELECT input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens FROM proxy_request_logs WHERE request_id=?1",
        [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let costs = calculate_vibe_costs(conn, model, input, output, cache_read, cache_write, pricing);
    conn.execute(
        "UPDATE proxy_request_logs SET model=?2, request_model=?2, provider_id=?3,
            input_cost_usd=?4,output_cost_usd=?5,cache_read_cost_usd=?6,cache_creation_cost_usd=?7,total_cost_usd=?8
         WHERE request_id=?1",
        rusqlite::params![id, model, provider, costs[0], costs[1], costs[2], costs[3], costs[4]],
    )?;
    Ok(())
}

fn import_event(
    tx: &rusqlite::Transaction<'_>,
    req: &ParsedRequest,
    descriptor: &SessionDescriptor,
    ledger: &mut SessionLedger,
    pricing: &mut PricingCache,
    result: &mut VibeChanges,
) -> Result<(), AppError> {
    use rusqlite::OptionalExtension;
    let model = req
        .model
        .as_deref()
        .unwrap_or_else(|| descriptor.default_model());
    let provider = req
        .provider
        .as_deref()
        .unwrap_or_else(|| descriptor.default_provider());
    let created = req
        .created_ms
        .or(descriptor.updated_at_ms)
        .or(descriptor.created_at_ms)
        .unwrap_or(0)
        / 1000;
    if (req.raw_input > 0 || req.output > 0) && ledger.legacy_covers(created) {
        let recorded: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_usage_dedup WHERE data_source=?1 AND request_id=?2)",
            rusqlite::params![VIBE_DATA_SOURCE, req.request_id], |r| r.get(0),
        )?;
        if !recorded {
            if result.stats.errors.is_empty() {
                result.stats.errors.push(format!("Vibe session {} has a pre-upgrade daily total without an itemized estimate. Older recovered events cannot be separated from that total.", descriptor.logical_session_id));
            }
            result.stats.skipped += 1;
            return Ok(());
        }
    }
    let new_id = tx.execute(
        "INSERT OR IGNORE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id) VALUES (?1, ?2, ?2, 1)",
        rusqlite::params![VIBE_DATA_SOURCE, req.request_id],
    )? != 0;
    if !new_id {
        let old = tx.query_row(
            "SELECT model, provider_id, latency_ms FROM proxy_request_logs WHERE request_id=?1 AND data_source=?2",
            rusqlite::params![req.request_id, VIBE_DATA_SOURCE],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)),
        ).optional()?;
        if let Some((old_model, old_provider, latency)) = old {
            let model = if req.model.is_some() || descriptor.stale_projected_model.is_some() {
                model
            } else {
                &old_model
            };
            let provider = if req.provider.is_some()
                || descriptor.stale_projected_provider.is_some()
                || descriptor.legacy_endpoint_provider.as_deref() == Some(old_provider.as_str())
            {
                provider
            } else {
                &old_provider
            };
            let attribution_changed = model != old_model || provider != old_provider;
            if attribution_changed {
                update_log_attribution(tx, &req.request_id, &old_model, model, provider, pricing)?;
            }
            if latency == 0 && req.latency_ms > 0 {
                tx.execute(
                    "UPDATE proxy_request_logs SET latency_ms=?2,created_at=?3 WHERE request_id=?1",
                    rusqlite::params![req.request_id, req.latency_ms, created],
                )?;
                result.revised_usage = true;
            }
            result.revised_usage |= attribution_changed;
        }
        result.stats.skipped += 1;
        return Ok(());
    }
    if insert_log(
        tx,
        req,
        model,
        provider,
        &descriptor.logical_session_id,
        created,
        pricing,
    )? {
        ledger.record(req);
        result.stats.imported += 1;
    } else {
        result.stats.skipped += 1;
    }
    Ok(())
}

fn insert_log(
    conn: &rusqlite::Connection,
    req: &ParsedRequest,
    model: &str,
    provider: &str,
    session: &str,
    created: i64,
    pricing: &mut PricingCache,
) -> Result<bool, AppError> {
    let amounts = calculate_vibe_costs(
        conn,
        model,
        req.fresh_input,
        req.output,
        req.cache_read,
        req.cache_write,
        pricing,
    );
    let changed = conn.execute(
        "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id, provider_type, is_streaming,
            cost_multiplier, created_at, data_source, input_token_semantics
        ) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL, ?15, ?16, ?17, ?18, 1, '1', ?19, ?18, ?20)",
        rusqlite::params![
            req.request_id, provider, VIBE_APP_TYPE, model,
            u64_to_sql_i64(req.fresh_input), u64_to_sql_i64(req.output),
            u64_to_sql_i64(req.cache_read), u64_to_sql_i64(req.cache_write),
            amounts[0], amounts[1], amounts[2], amounts[3], amounts[4],
            req.latency_ms, req.status_code, req.error_message, session, VIBE_DATA_SOURCE, created,
            INPUT_TOKEN_SEMANTICS_FRESH,
        ],
    )?;
    Ok(changed != 0)
}

fn resolve_compacted_timestamp_ms(
    descriptor: &SessionDescriptor,
    compacted_seq: u64,
    earliest_journal_ts_ms: Option<i64>,
) -> i64 {
    if compacted_seq == 0 {
        if let Some(gen0_ts) = descriptor.oldest_gen_updated_at_ms {
            if earliest_journal_ts_ms.is_none_or(|jmin| gen0_ts <= jmin) {
                return gen0_ts;
            }
        }
        return descriptor
            .created_at_ms
            .or(descriptor.updated_at_ms)
            .unwrap_or(0);
    }
    descriptor
        .updated_at_ms
        .or(descriptor.created_at_ms)
        .unwrap_or(0)
}

fn update_vibe_cursor(
    conn: &rusqlite::Connection,
    file_path: &str,
    last_modified: i64,
    last_line_offset: i64,
    last_byte_offset: Option<i64>,
    parser_state: &str,
) -> Result<(), AppError> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_log_sync
             (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, parser_state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            file_path,
            last_modified,
            last_line_offset,
            now,
            last_byte_offset,
            parser_state,
        ])
    })
    .map_err(|e| AppError::Database(format!("更新 Vibe 同步游标失败: {e}")))?;
    Ok(())
}

fn u64_to_sql_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

fn calculate_vibe_costs(
    conn: &rusqlite::Connection,
    model_id: &str,
    fresh_input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    pricing_cache: &mut HashMap<String, Option<ModelPricing>>,
) -> [String; 5] {
    if !pricing_cache.contains_key(model_id) {
        pricing_cache.insert(model_id.to_string(), find_model_pricing(conn, model_id));
    }
    let Some(pricing) = pricing_cache.get(model_id).and_then(Option::as_ref) else {
        return std::array::from_fn(|_| "0".to_string());
    };

    let mut totals = [Decimal::ZERO; 5];
    // Vibe session counters are 64-bit, but the shared per-request calculator
    // accepts u32. Linear rates let us price the two halves in at most two calls.
    let counts = [fresh_input, output, cache_read, cache_write].map(|n| u64_to_sql_i64(n) as u64);
    for shift in [0, 32] {
        let parts = counts.map(|n| (n >> shift) as u32);
        if parts == [0; 4] {
            continue;
        }
        let usage = TokenUsage {
            input_tokens: parts[0],
            output_tokens: parts[1],
            cache_read_tokens: parts[2],
            cache_creation_tokens: parts[3],
            ..Default::default()
        };
        let weight = Decimal::from(1_u64 << shift);
        let part = CostCalculator::calculate_for_app(VIBE_APP_TYPE, &usage, pricing, Decimal::ONE);
        totals[0] += part.input_cost * weight;
        totals[1] += part.output_cost * weight;
        totals[2] += part.cache_read_cost * weight;
        totals[3] += part.cache_creation_cost * weight;
        totals[4] += part.total_cost * weight;
    }

    totals.map(|value| value.to_string())
}

// ---------- Session metadata & parent resolution ----------

#[derive(Deserialize)]
struct MinimalListingSummary {
    entry: Option<MinimalListingEntry>,
}

#[derive(Deserialize)]
struct MinimalListingEntry {
    session: Option<MinimalListingSession>,
    metadata: Option<MinimalListingMetadata>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MinimalListingSession {
    root_session_id: Option<String>,
    parent_session_id: Option<String>,
    created_at: Option<i64>,
    updated_at: Option<i64>,
    token_usage: Option<MinimalTokenUsage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MinimalTokenUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cached_input_tokens: u64,
}

#[derive(Deserialize)]
struct MinimalListingMetadata {
    active_model: Option<String>,
    completion_catalogue: Option<Value>,
    root_session_id: Option<String>,
    parent_session_id: Option<String>,
}

#[derive(Deserialize)]
struct MinimalCurrentFile {
    generation: Option<String>,
}

#[derive(Deserialize)]
struct MinimalProjectionState {
    session_api: Option<MinimalSessionApi>,
    snapshot: Option<MinimalProjectionSnapshot>,
}

#[derive(Deserialize)]
struct MinimalSessionApi {
    agent_config: Option<MinimalAgentConfig>,
}

#[derive(Deserialize)]
struct MinimalAgentConfig {
    completion: Option<MinimalCompletionConfig>,
}

#[derive(Deserialize)]
struct MinimalCompletionConfig {
    model: Option<String>,
    #[serde(rename = "type")]
    provider_type: Option<String>,
}

#[derive(Deserialize)]
struct MinimalProjectionSnapshot {
    session: Option<MinimalSnapshotSession>,
}

#[derive(Deserialize)]
struct MinimalSnapshotSession {
    #[serde(rename = "updatedAt")]
    updated_at: Option<i64>,
}

#[derive(Deserialize)]
struct MinimalMetaFile {
    config: Option<MinimalMetaConfig>,
}

#[derive(Deserialize)]
struct MinimalMetaConfig {
    active_model: Option<String>,
    model_name: Option<String>,
}

fn non_empty_string(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn read_json_under_limit<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > MAX_JSON_FILE_BYTES {
            return None;
        }
    }
    let bytes = read_bytes(path).ok().flatten()?;
    serde_json::from_slice::<T>(&bytes).ok()
}

fn parse_catalogue_fields(raw: Option<&Value>) -> (Option<String>, Option<String>) {
    let Some(val) = raw else {
        return (None, None);
    };
    let parsed_owned: Option<Value> = match val {
        Value::String(s) => serde_json::from_str::<Value>(s).ok(),
        _ => None,
    };
    let obj = parsed_owned.as_ref().unwrap_or(val);
    let target = match obj {
        Value::Array(items) => items.first(),
        Value::Object(_) => Some(obj),
        _ => None,
    };
    let Some(map) = target.and_then(Value::as_object) else {
        return (None, None);
    };
    let model = non_empty_string(map.get("model").and_then(Value::as_str));
    let endpoint = non_empty_string(map.get("endpoint").and_then(Value::as_str));
    (model, endpoint)
}

struct EndpointProvider<'a> {
    name: &'a str,
    legacy_shorter_match: Option<&'a str>,
}

fn match_provider_from_endpoint<'a>(
    endpoint: &str,
    config: &'a UsageConfigSnapshot,
) -> Option<EndpointProvider<'a>> {
    let norm = normalize_api_base(endpoint)?;
    let mut matches = config.provider_endpoints.iter().filter(|(base, _)| {
        norm.strip_prefix(base.as_str())
            .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('/'))
    });
    if let Some(first) = matches.next() {
        // Older cursors used the first BTreeMap match, which can be a parent path.
        let (_, best) = matches.max_by_key(|(base, _)| base.len()).unwrap_or(first);
        return Some(EndpointProvider {
            name: best,
            legacy_shorter_match: (best != first.1).then_some(first.1.as_str()),
        });
    }
    let host_part = norm
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(&norm)
        .split('/')
        .next()
        .unwrap_or("");
    let host = host_part.split(':').next().unwrap_or(host_part);
    if host == "api.mistral.ai" || host.ends_with(".mistral.ai") {
        return Some(EndpointProvider {
            name: VIBE_OFFICIAL_PROVIDER_ID,
            legacy_shorter_match: None,
        });
    }
    None
}

fn read_generation_ids(session_dir: &Path) -> Vec<String> {
    let gens_dir = session_dir.join("generations");
    let Ok(entries) = fs::read_dir(gens_dir) else {
        return Vec::new();
    };
    let mut gens = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.len() == 16 && name.bytes().all(|b| b.is_ascii_digit()) {
            gens.push(name);
        }
    }
    gens.sort();
    gens
}

fn load_session_descriptor(
    root: &Path,
    dir_session_id: &str,
    session_dir: &Path,
    config: &UsageConfigSnapshot,
    parent_cache: &mut HashMap<String, (Option<String>, Option<String>)>,
    visited: &mut HashSet<String>,
) -> Result<SessionDescriptor, AppError> {
    if !visited.insert(dir_session_id.to_string()) {
        return Ok(SessionDescriptor {
            logical_session_id: dir_session_id.to_string(),
            created_at_ms: None,
            updated_at_ms: None,
            summary_tokens: None,
            oldest_gen_updated_at_ms: None,
            resolved_model: None,
            resolved_provider: None,
            legacy_endpoint_provider: None,
            stale_projected_model: None,
            stale_projected_provider: None,
        });
    }

    let summary_opt: Option<MinimalListingSummary> =
        read_json_under_limit(&session_dir.join("listing-summary.json"));
    let entry = summary_opt.as_ref().and_then(|s| s.entry.as_ref());
    let session_block = entry.and_then(|e| e.session.as_ref());
    let meta_block = entry.and_then(|e| e.metadata.as_ref());

    let root_session_id = non_empty_string(
        session_block
            .and_then(|s| s.root_session_id.as_deref())
            .or_else(|| meta_block.and_then(|m| m.root_session_id.as_deref())),
    );
    let parent_session_id = non_empty_string(
        session_block
            .and_then(|s| s.parent_session_id.as_deref())
            .or_else(|| meta_block.and_then(|m| m.parent_session_id.as_deref())),
    );
    let logical_session_id = root_session_id
        .clone()
        .or_else(|| parent_session_id.clone())
        .unwrap_or_else(|| dir_session_id.to_string());

    let summary_tokens =
        session_block
            .and_then(|s| s.token_usage.as_ref())
            .map(|u| SummaryTokens {
                input: u.input_tokens,
                output: u.output_tokens,
                cached_input: u.cached_input_tokens,
            });

    let active_model_from_summary =
        non_empty_string(meta_block.and_then(|m| m.active_model.as_deref()));
    let (catalogue_model, catalogue_endpoint) =
        parse_catalogue_fields(meta_block.and_then(|m| m.completion_catalogue.as_ref()));

    let current_gen = read_json_under_limit::<MinimalCurrentFile>(&session_dir.join("CURRENT"))
        .and_then(|c| c.generation)
        .filter(|g| g.len() == 16 && g.bytes().all(|b| b.is_ascii_digit()));

    let mut gens = read_generation_ids(session_dir);
    let oldest_gen = gens.first().cloned();
    let newest_gen = current_gen.or_else(|| gens.pop());

    let newest_proj = newest_gen.as_deref().and_then(|gen| {
        read_json_under_limit::<MinimalProjectionState>(
            &session_dir
                .join("generations")
                .join(gen)
                .join("projection-state.json"),
        )
    });
    let oldest_gen_updated_at_ms = oldest_gen.as_deref().and_then(|gen| {
        if newest_gen.as_deref() == Some(gen) {
            newest_proj
                .as_ref()
                .and_then(|p| p.snapshot.as_ref())
                .and_then(|s| s.session.as_ref())
                .and_then(|s| s.updated_at)
        } else {
            read_json_under_limit::<MinimalProjectionState>(
                &session_dir
                    .join("generations")
                    .join(gen)
                    .join("projection-state.json"),
            )
            .and_then(|p| p.snapshot)
            .and_then(|s| s.session)
            .and_then(|s| s.updated_at)
        }
    });

    let completion_cfg = newest_proj
        .as_ref()
        .and_then(|p| p.session_api.as_ref())
        .and_then(|sa| sa.agent_config.as_ref())
        .and_then(|ac| ac.completion.as_ref());
    let proj_model = non_empty_string(completion_cfg.and_then(|c| c.model.as_deref()));
    let proj_provider = non_empty_string(completion_cfg.and_then(|c| c.provider_type.as_deref()));

    let meta_file = read_json_under_limit::<MinimalMetaFile>(&session_dir.join("meta.json"));
    let meta_model_name = non_empty_string(
        meta_file
            .as_ref()
            .and_then(|m| m.config.as_ref())
            .and_then(|c| c.model_name.as_deref()),
    );
    let meta_active_model = non_empty_string(
        meta_file
            .as_ref()
            .and_then(|m| m.config.as_ref())
            .and_then(|c| c.active_model.as_deref()),
    );
    let active_model = active_model_from_summary.or(meta_active_model);
    let configured_info = active_model
        .as_deref()
        .and_then(|alias| config.models.get(alias));

    // A session's latest model alone says nothing about an earlier request. Only
    // override an initial projection if the runtime snapshot repeats that exact
    // stale value and the completion catalogue or native model metadata disagrees.
    let runtime_model = catalogue_model.or(meta_model_name);
    let stale_projected_model = proj_model
        .clone()
        .filter(|p| runtime_model.as_ref().is_some_and(|actual| actual != p));
    let mut resolved_model = runtime_model
        .or_else(|| configured_info.and_then(|info| info.name.clone()))
        .or(proj_model)
        .or_else(|| active_model.clone());

    let configured_provider = configured_info.and_then(|info| info.provider.clone());
    let endpoint_provider = catalogue_endpoint
        .as_deref()
        .filter(|_| configured_provider.is_none())
        .and_then(|ep| match_provider_from_endpoint(ep, config));
    let legacy_endpoint_provider = endpoint_provider
        .as_ref()
        .and_then(|p| p.legacy_shorter_match)
        .map(str::to_owned);
    let mut resolved_provider = configured_provider
        .or_else(|| endpoint_provider.map(|p| p.name.to_owned()))
        .or_else(|| proj_provider.clone())
        .or_else(|| configured_info.map(|_| VIBE_OFFICIAL_PROVIDER_ID.to_string()));
    let stale_projected_provider =
        proj_provider.filter(|p| resolved_provider.as_ref().is_some_and(|actual| actual != p));

    // Subagent sessions inherit unresolved model/provider from their parent/root session.
    if (resolved_model.is_none() || resolved_provider.is_none()) && visited.len() <= 4 {
        let mut parent_candidates = Vec::new();
        if let Some(pid) = parent_session_id
            .as_deref()
            .filter(|id| *id != dir_session_id && is_valid_session_id(id))
        {
            parent_candidates.push(pid.to_string());
        }
        if let Some(rid) = root_session_id.as_deref().filter(|id| {
            *id != dir_session_id
                && Some(*id) != parent_session_id.as_deref()
                && is_valid_session_id(id)
        }) {
            parent_candidates.push(rid.to_string());
        }
        for candidate_id in parent_candidates {
            let cached = if let Some(entry) = parent_cache.get(&candidate_id) {
                entry.clone()
            } else {
                let pdir = root.join(&candidate_id);
                if !pdir.is_dir() {
                    continue;
                }
                let pdesc = load_session_descriptor(
                    root,
                    &candidate_id,
                    &pdir,
                    config,
                    parent_cache,
                    visited,
                )?;
                let pair = (pdesc.resolved_model, pdesc.resolved_provider);
                parent_cache.insert(candidate_id, pair.clone());
                pair
            };
            if resolved_model.is_none() {
                resolved_model = cached.0;
            }
            if resolved_provider.is_none() {
                resolved_provider = cached.1;
            }
            if resolved_model.is_some() && resolved_provider.is_some() {
                break;
            }
        }
    }

    parent_cache
        .entry(dir_session_id.to_string())
        .or_insert_with(|| (resolved_model.clone(), resolved_provider.clone()));

    Ok(SessionDescriptor {
        logical_session_id,
        created_at_ms: session_block.and_then(|s| s.created_at),
        updated_at_ms: session_block.and_then(|s| s.updated_at),
        summary_tokens,
        oldest_gen_updated_at_ms,
        resolved_model,
        resolved_provider,
        legacy_endpoint_provider,
        stale_projected_model,
        stale_projected_provider,
    })
}

// ---------- Incremental typed journal parser ----------

#[derive(Deserialize)]
struct JournalCoreInputEnvelope {
    #[serde(rename = "type")]
    record_type: Option<String>,
    payload: JournalCoreInputPayload,
}

#[derive(Deserialize)]
struct JournalCoreInputPayload {
    input: Option<JournalCoreInputBody>,
}

#[derive(Deserialize)]
struct JournalCoreInputBody {
    determinism: Option<JournalDeterminism>,
    command: Option<JournalCommand>,
}

#[derive(Deserialize)]
struct JournalDeterminism {
    time_unix_ms: Option<i64>,
}

#[derive(Deserialize)]
struct JournalCommand {
    #[serde(rename = "type")]
    command_type: Option<String>,
    action_id: Option<String>,
    result: Option<JournalCompletionResult>,
}

#[derive(Deserialize)]
struct JournalCompletionResult {
    usage: Option<JournalUsage>,
}

#[derive(Deserialize)]
struct JournalUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cached_input_tokens: u64,
    #[serde(default)]
    cache_write_tokens: u64,
}

#[derive(Deserialize)]
struct JournalActionIntentEnvelope {
    #[serde(rename = "type")]
    record_type: Option<String>,
    payload: JournalActionIntentPayload,
}

#[derive(Deserialize)]
struct JournalActionIntentPayload {
    action_id: Option<String>,
    kind: Option<String>,
}

#[derive(Deserialize)]
struct JournalActionResultEnvelope {
    #[serde(rename = "type")]
    record_type: Option<String>,
    payload: JournalActionResultPayload,
}

#[derive(Deserialize)]
struct JournalActionResultPayload {
    action_id: Option<String>,
    result: Option<JournalActionResultInner>,
}

#[derive(Deserialize)]
struct JournalActionResultInner {
    #[serde(rename = "type")]
    result_type: Option<String>,
    error: Option<JournalActionError>,
}

#[derive(Deserialize)]
struct JournalActionError {
    code: Option<String>,
    message: Option<String>,
}

#[derive(Deserialize)]
struct JournalProjectionDeltaEnvelope {
    #[serde(rename = "type")]
    record_type: Option<String>,
    payload: JournalProjectionDeltaPayload,
}

#[derive(Deserialize)]
struct JournalProjectionDeltaPayload {
    session_api: Option<MinimalSessionApi>,
}

fn push_open_intent(intents: &mut Vec<(String, i64)>, action_id: String, time_ms: i64) {
    if let Some(existing) = intents.iter_mut().find(|(id, _)| *id == action_id) {
        existing.1 = time_ms;
        return;
    }
    if intents.len() >= MAX_OPEN_INTENTS {
        intents.remove(0);
    }
    intents.push((action_id, time_ms));
}

fn pop_open_intent(intents: &mut Vec<(String, i64)>, action_id: &str) -> Option<i64> {
    let pos = intents.iter().position(|(id, _)| id == action_id)?;
    Some(intents.remove(pos).1)
}

fn build_failure_request(
    dir_session_id: &str,
    pf: PendingFailure,
    end_ms: Option<i64>,
) -> ParsedRequest {
    let is_cancelled = pf.error_code.as_deref() == Some("cancelled")
        || pf
            .error_message
            .as_deref()
            .is_some_and(|m| m.to_ascii_lowercase().contains("cancel"));
    let status_code = if is_cancelled { 499 } else { 500 };
    let error_message = match (
        non_empty_string(pf.error_code.as_deref()),
        non_empty_string(pf.error_message.as_deref()),
    ) {
        (Some(code), Some(msg)) => Some(truncate_str(
            &format!("{code}: {msg}"),
            MAX_ERROR_MESSAGE_LEN,
        )),
        (Some(code), None) => Some(truncate_str(&code, MAX_ERROR_MESSAGE_LEN)),
        (None, Some(msg)) => Some(truncate_str(&msg, MAX_ERROR_MESSAGE_LEN)),
        (None, None) => None,
    };
    let latency_ms = pf
        .start_ms
        .zip(end_ms)
        .and_then(|(start, end)| estimated_latency_ms(start, end))
        .unwrap_or(0);
    ParsedRequest {
        request_id: format!("vibe:{dir_session_id}:{}", pf.action_id),
        model: pf.model,
        provider: pf.provider,
        created_ms: end_ms.or(pf.start_ms),
        latency_ms,
        status_code,
        error_message,
        raw_input: 0,
        fresh_input: 0,
        output: 0,
        cache_read: 0,
        cache_write: 0,
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

fn journal_boundary(file: &mut fs::File, end: i64) -> Result<[u8; 16], AppError> {
    use sha2::{Digest, Sha256};
    let tail = super::session_usage::read_tail_before(file, end)?;
    let mut digest = [0; 16];
    digest.copy_from_slice(&Sha256::digest(tail)[..16]);
    Ok(digest)
}

fn parse_journal_increment(
    path: &Path,
    dir_session_id: &str,
    start_offset: i64,
    mut state: JournalParserState,
    descriptor: &SessionDescriptor,
) -> Result<(i64, JournalParserState, Vec<ParsedRequest>), AppError> {
    let mut file = retry_windows_file_lock(|| {
        let mut f = fs::File::open(path).map_err(|e| AppError::io(path, e))?;
        if start_offset > 0 {
            f.seek(SeekFrom::Start(start_offset as u64))
                .map_err(|e| AppError::io(path, e))?;
        }
        Ok(f)
    })?;

    let mut reader = BufReader::new(&mut file);
    let mut buffer = Vec::new();
    let mut bytes_offset = start_offset;
    let mut requests = Vec::new();

    loop {
        buffer.clear();
        let read_len = reader
            .read_until(b'\n', &mut buffer)
            .map_err(|e| AppError::io(path, e))?;
        if read_len == 0 || buffer.last() != Some(&b'\n') {
            break;
        }
        bytes_offset += read_len as i64;
        let Ok(line) = std::str::from_utf8(&buffer) else {
            continue;
        };

        // Fast substring filter: avoid JSON deserialization on verbose tool/delta lines,
        // without assuming outer "type" cannot also appear inside prompt text.
        let is_core_input =
            line.contains("\"type\":\"core_input\"") || line.contains("\"type\": \"core_input\"");
        let is_projection = (line.contains("\"type\":\"projection_delta\"")
            || line.contains("\"type\": \"projection_delta\""))
            && line.contains("\"agent_config\"");
        let is_intent = (line.contains("\"type\":\"action_intent\"")
            || line.contains("\"type\": \"action_intent\""))
            && line.contains("\"completion\"");
        let is_result = (line.contains("\"type\":\"action_result\"")
            || line.contains("\"type\": \"action_result\""))
            && line.contains("\"completion_failed\"");

        if !(is_core_input || is_projection || is_intent || is_result) {
            continue;
        }

        if is_projection {
            if let Ok(env) = serde_json::from_slice::<JournalProjectionDeltaEnvelope>(&buffer) {
                if env.record_type.as_deref() == Some("projection_delta") {
                    if let Some(comp) = env
                        .payload
                        .session_api
                        .and_then(|sa| sa.agent_config)
                        .and_then(|ac| ac.completion)
                    {
                        if let Some(m) = non_empty_string(comp.model.as_deref()) {
                            if state.initial_proj_model.as_ref().is_some_and(|first| {
                                first != &m
                                    && Some(first) == descriptor.stale_projected_model.as_ref()
                            }) && Some(&m) == descriptor.resolved_model.as_ref()
                            {
                                state
                                    .confirmed_initial
                                    .model
                                    .clone_from(&state.initial_proj_model);
                            }
                            match &state.initial_proj_model {
                                None => {
                                    if descriptor.stale_projected_model.as_ref() != Some(&m) {
                                        state.current_model = Some(m.clone());
                                    }
                                    state.initial_proj_model = Some(m);
                                }
                                Some(initial) if state.current_model.is_some() || m != *initial => {
                                    state.current_model = Some(m);
                                }
                                Some(_) => {}
                            }
                        }
                        if let Some(p) = non_empty_string(comp.provider_type.as_deref()) {
                            if state.initial_proj_provider.as_ref().is_some_and(|first| {
                                first != &p
                                    && Some(first) == descriptor.stale_projected_provider.as_ref()
                            }) && Some(&p) == descriptor.resolved_provider.as_ref()
                            {
                                state
                                    .confirmed_initial
                                    .provider
                                    .clone_from(&state.initial_proj_provider);
                            }
                            match &state.initial_proj_provider {
                                None => {
                                    if descriptor.stale_projected_provider.as_ref() != Some(&p) {
                                        state.current_provider = Some(p.clone());
                                    }
                                    state.initial_proj_provider = Some(p);
                                }
                                Some(initial)
                                    if state.current_provider.is_some() || p != *initial =>
                                {
                                    state.current_provider = Some(p);
                                }
                                Some(_) => {}
                            }
                        }
                    }
                    continue;
                }
            }
        }

        if is_intent {
            if let Ok(env) = serde_json::from_slice::<JournalActionIntentEnvelope>(&buffer) {
                if env.record_type.as_deref() == Some("action_intent") {
                    if env.payload.kind.as_deref() == Some("completion") {
                        if let (Some(aid), Some(ts)) = (
                            non_empty_string(env.payload.action_id.as_deref()),
                            state.last_time_ms,
                        ) {
                            push_open_intent(&mut state.open_intents, aid, ts);
                        }
                    }
                    continue;
                }
            }
        }

        if is_result {
            if let Ok(env) = serde_json::from_slice::<JournalActionResultEnvelope>(&buffer) {
                if env.record_type.as_deref() == Some("action_result") {
                    if let Some(res) = env.payload.result {
                        if res.result_type.as_deref() == Some("completion_failed") {
                            if let Some(aid) = non_empty_string(env.payload.action_id.as_deref()) {
                                let start_ms = pop_open_intent(&mut state.open_intents, &aid);
                                let (code, msg) = res
                                    .error
                                    .map(|e| (e.code, e.message))
                                    .unwrap_or((None, None));
                                if let Some(prev) = state.pending_failure.take() {
                                    requests.push(build_failure_request(
                                        dir_session_id,
                                        prev,
                                        state.last_time_ms,
                                    ));
                                }
                                state.pending_failure = Some(PendingFailure {
                                    action_id: aid,
                                    start_ms,
                                    error_code: code,
                                    error_message: msg,
                                    model: state.current_model.clone(),
                                    provider: state.current_provider.clone(),
                                });
                            }
                        }
                    }
                    continue;
                }
            }
        }

        if is_core_input {
            if let Ok(env) = serde_json::from_slice::<JournalCoreInputEnvelope>(&buffer) {
                if env.record_type.as_deref() != Some("core_input") {
                    continue;
                }
                let Some(body) = env.payload.input else {
                    continue;
                };
                let time_ms = body.determinism.and_then(|d| d.time_unix_ms);

                if let Some(pf) = state.pending_failure.take() {
                    requests.push(build_failure_request(
                        dir_session_id,
                        pf,
                        time_ms.or(state.last_time_ms),
                    ));
                }

                if let Some(cmd) = body.command {
                    if cmd.command_type.as_deref() == Some("completion_succeeded") {
                        if let (Some(aid), Some(usage)) = (
                            non_empty_string(cmd.action_id.as_deref()),
                            cmd.result.and_then(|r| r.usage),
                        ) {
                            let start_ms = pop_open_intent(&mut state.open_intents, &aid);
                            let raw_input = usage.input_tokens;
                            let output = usage.output_tokens;
                            if raw_input > 0 || output > 0 {
                                let cache_read = usage.cached_input_tokens.min(raw_input);
                                let cache_write = usage
                                    .cache_write_tokens
                                    .min(raw_input.saturating_sub(cache_read));
                                let fresh_input = raw_input
                                    .saturating_sub(cache_read)
                                    .saturating_sub(cache_write);
                                let latency_ms = start_ms
                                    .zip(time_ms)
                                    .and_then(|(s, e)| estimated_latency_ms(s, e))
                                    .unwrap_or(0);
                                requests.push(ParsedRequest {
                                    request_id: format!("vibe:{dir_session_id}:{aid}"),
                                    model: state.current_model.clone(),
                                    provider: state.current_provider.clone(),
                                    created_ms: time_ms.or(state.last_time_ms),
                                    latency_ms,
                                    status_code: 200,
                                    error_message: None,
                                    raw_input,
                                    fresh_input,
                                    output,
                                    cache_read,
                                    cache_write,
                                });
                            }
                        }
                    }
                }

                if let Some(ts) = time_ms {
                    state.last_time_ms = Some(ts);
                }
            }
        }
    }

    state.boundary_digest = Some(journal_boundary(reader.get_mut(), bytes_offset)?);
    Ok((bytes_offset, state, requests))
}

#[cfg(test)]
mod tests;
