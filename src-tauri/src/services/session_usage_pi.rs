//! Session usage importer for agents that persist Pi's session JSONL format:
//! Pi (pi.dev) and Oh My Pi (omp.sh).
//!
//! They are separate products with separate session stores; only the on-disk
//! format is shared. This importer keeps direct (non-proxy) usage visible in
//! the shared dashboard, one app at a time: each keeps its own `app_type`,
//! `data_source`, placeholder provider and sync cursors (see [`Flavor`]).

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::calculator::CostCalculator;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::session_usage::{
    estimated_first_token_ms, estimated_latency_ms, metadata_modified_nanos,
    update_sync_state_on_conn, SessionSyncResult,
};
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH;
use crate::services::usage_stats::find_model_pricing;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::str::FromStr;

const UNKNOWN_MODEL: &str = "unknown";
const MAX_USAGE_LABEL_BYTES: usize = 512;
const MAX_REASONING_CACHE_ENTRIES: usize = 256;
const MIN_SQLITE_UNIX_MILLIS: i64 = -62_167_219_200_000;
const MAX_SQLITE_UNIX_MILLIS: i64 = 253_402_300_799_999;
const REVISION_TAIL_BYTES: u64 = 4096;
const REVISION_MARKER_SHIFT: u32 = 61;
const REVISION_COMPLETE_SHIFT: u32 = 60;
const REVISION_SIZE_SHIFT: u32 = 32;
// The original cursor tag. Flavors without official subagent tool results
// keep writing it, so their existing history stays incremental.
const LEGACY_REVISION_MARKER: u64 = 0b101;
// Earlier builds of the timing fix wrote this tag with the same cursor layout.
const COMPAT_REVISION_MARKER: u64 = 0b110;
// Flavors importing official subagent tool results rescan older cursors once
// to recover previously ignored subagent usage. The durable request ledger
// keeps already imported history unchanged.
const SUBAGENT_REVISION_MARKER: u64 = 0b111;
const REVISION_SIZE_MASK: u64 = (1 << 28) - 1;
/// Usage import streams the file line by line, so only a single JSONL line
/// needs to be held in memory. Long-running Pi sessions routinely grow past
/// the session browser's whole-file limit and must still be billed.
const MAX_USAGE_LINE_BYTES: u64 = crate::session_manager::providers::pi::MAX_SESSION_BYTES;
const PI_REQUEST_DEDUP_SQL: &str = "SELECT EXISTS(
         SELECT 1 FROM session_usage_dedup
         WHERE data_source = ?1 AND request_id = ?2
     )";
const PI_SEMANTIC_DEDUP_SQL: &str = "SELECT EXISTS(
         SELECT 1 FROM session_usage_dedup
         WHERE data_source = ?1 AND semantic_id = ?2
     )";
const PI_LEGACY_SEMANTIC_DEDUP_SQL: &str = "SELECT EXISTS(
         SELECT 1 FROM session_usage_dedup
         WHERE data_source = ?1 AND semantic_id = ?2 AND has_entry_id = 0
     )";

/// Everything that differs between the agents writing the same session format.
///
/// The identity fields carry the app's own names end to end: `app_type` is the
/// dashboard's filter value, `data_source` keys the dedup ledger and the sync
/// cursors, and `provider_placeholder` is the provider row shown for entries
/// that name none. Mixing them up would fold one agent's usage into another's,
/// so each app module declares exactly one flavor from its own constants.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Flavor {
    /// Dashboard app filter, also `proxy_request_logs.app_type`.
    pub(crate) app_type: &'static str,
    /// `proxy_request_logs.data_source` and `session_usage_dedup.data_source`.
    pub(crate) data_source: &'static str,
    /// Placeholder `provider_id` for rows the entry does not attribute.
    pub(crate) provider_placeholder: &'static str,
    /// Reserved `session_log_sync` row that stores this app's child cutoff,
    /// for apps whose parent sessions project nested session usage (Pi's
    /// pi-subagents). `None`: nested session files are the only record of
    /// their usage, so they always count.
    pub(crate) cutoff_key: Option<&'static str>,
    /// Prefix on the synthesized `request_id` and `semantic_id` hashes.
    pub(crate) id_prefix: &'static str,
    /// Hash domain separator. Pi's value is frozen: the dedup ledger outlives
    /// pruned detail rows, so changing it would re-import history.
    pub(crate) hash_tag: &'static str,
    /// Log and error label: the app name, as the user knows it.
    pub(crate) label: &'static str,
    /// Whether Oh My Pi's `model_usage` entries carry usage. They record calls
    /// made outside the conversation: auto-thinking judges, job widgets.
    pub(crate) model_usage_carrier: bool,
    /// Whether Pi's top-level `usage` entries carry usage.
    pub(crate) usage_entries: bool,
    /// Whether a fixed-width `{"type":"title"}` slot may precede the session
    /// header. Only Oh My Pi writes one.
    pub(crate) title_slot: bool,
    /// Whether `subagent` tool results of Pi's official example extension
    /// carry child usage in `details.results`. That extension runs children
    /// with `--no-session`, so the parent's tool result is their only record.
    pub(crate) subagent_tool_results: bool,
    /// Whether Step Code's `custom` entries with `customType == "step-auto-clm-usage"`
    /// carry auto-compaction usage that belongs to the current session.
    pub(crate) step_auto_clm_usage: bool,
    pub(crate) session_files: fn() -> Result<Vec<PathBuf>, String>,
}

pub(crate) const PI: Flavor = Flavor {
    app_type: "pi",
    data_source: "pi_session",
    provider_placeholder: "_pi_session",
    cutoff_key: Some("pi:child-cutoff"),
    id_prefix: "pi_session",
    hash_tag: "pi-session",
    label: "Pi",
    model_usage_carrier: false,
    usage_entries: true,
    title_slot: false,
    subagent_tool_results: true,
    step_auto_clm_usage: false,
    session_files: crate::session_manager::providers::pi::session_files,
};

#[derive(Debug, Clone, Copy, Default)]
struct PiCosts {
    input: Decimal,
    output: Decimal,
    cache_read: Decimal,
    cache_write: Decimal,
    total: Decimal,
}

impl PiCosts {
    fn reported(self) -> Option<(Decimal, Decimal, Decimal, Decimal, Decimal)> {
        let component_total = self.input + self.output + self.cache_read + self.cache_write;
        let total = if self.total > Decimal::ZERO {
            self.total
        } else {
            component_total
        };
        (total > Decimal::ZERO).then_some((
            self.input,
            self.output,
            self.cache_read,
            self.cache_write,
            total,
        ))
    }
}

#[derive(Debug)]
struct PiUsageRecord {
    request_id: String,
    semantic_id: String,
    has_entry_id: bool,
    provider_id: String,
    model: String,
    request_model: String,
    reasoning_effort: Option<String>,
    input_tokens: u32,
    output_tokens: u32,
    cache_read_tokens: u32,
    cache_write_tokens: u32,
    costs: PiCosts,
    latency_ms: i64,
    first_token_ms: Option<i64>,
    status_code: i64,
    error_message: Option<String>,
    created_at: i64,
    session_id: String,
}

#[derive(Debug)]
struct ParsedPiFile {
    records: Vec<PiUsageRecord>,
    /// Entries up to an old cursor's boundary: thinking-level backfill only.
    backfill: Vec<PiUsageRecord>,
    last_complete_line: i64,
    incomplete_tail: bool,
    reasoning_cache: PiReasoningCache,
}

/// A bounded checkpoint for normal appends. Older branch parents can be
/// recovered from the JSONL without importing their usage again.
#[derive(Debug, Default, Serialize, Deserialize)]
struct PiReasoningCache {
    recent_levels: VecDeque<(String, String)>,
    last_entry_id: Option<String>,
    legacy_level: Option<String>,
    history_omitted: bool,
}

/// Keep the levels encountered during this parse so a full replay can resolve
/// arbitrary branches. Only the bounded cache is written to the database.
#[derive(Debug)]
struct PiReasoningContext {
    levels_by_entry: HashMap<String, String>,
    cache: PiReasoningCache,
    history_complete: bool,
}

impl Default for PiReasoningContext {
    fn default() -> Self {
        Self {
            levels_by_entry: HashMap::new(),
            cache: PiReasoningCache::default(),
            history_complete: true,
        }
    }
}

impl PiReasoningContext {
    fn from_json(json: &str) -> Option<Self> {
        if let Ok(cache) = serde_json::from_str::<PiReasoningCache>(json) {
            if cache.recent_levels.len() > MAX_REASONING_CACHE_ENTRIES {
                return None;
            }
            return Some(Self {
                levels_by_entry: cache.recent_levels.iter().cloned().collect(),
                history_complete: !cache.history_omitted,
                cache,
            });
        }

        // Accept the earlier, unbounded checkpoint without replaying usage.
        // Its next successful sync writes only the bounded representation.
        #[derive(Deserialize)]
        struct LegacyContext {
            levels_by_entry: HashMap<String, Option<String>>,
            legacy_level: Option<String>,
        }
        let legacy: LegacyContext = serde_json::from_str(json).ok()?;
        let levels_by_entry: HashMap<_, _> = legacy
            .levels_by_entry
            .into_iter()
            .filter_map(|(id, level)| level.map(|level| (id, level)))
            .collect();
        let cache = PiReasoningCache {
            recent_levels: levels_by_entry
                .iter()
                .take(MAX_REASONING_CACHE_ENTRIES)
                .map(|(id, level)| (id.clone(), level.clone()))
                .collect(),
            legacy_level: legacy.legacy_level,
            history_omitted: levels_by_entry.len() > MAX_REASONING_CACHE_ENTRIES,
            last_entry_id: None,
        };
        Some(Self {
            levels_by_entry,
            cache,
            history_complete: true,
        })
    }

    fn needs_history(&self, entry: &Value, version: u64) -> bool {
        if self.history_complete
            || version < 2
            || valid_entry_id(entry).is_none()
            || entry.get("type").and_then(Value::as_str) == Some("thinking_level_change")
        {
            return false;
        }
        nonempty_string(entry.get("parentId"))
            .filter(|parent| crate::session_manager::providers::pi::is_valid_tree_id(parent))
            .is_some_and(|parent| {
                self.cache.last_entry_id.as_deref() != Some(parent)
                    && !self.levels_by_entry.contains_key(parent)
            })
    }

    fn observe(&mut self, entry: &Value, version: u64) -> Option<String> {
        let entry_id = valid_entry_id(entry);
        let mut level = if version < 2 || entry_id.is_none() {
            self.cache.legacy_level.clone()
        } else {
            nonempty_string(entry.get("parentId")).and_then(|parent| {
                if self.cache.last_entry_id.as_deref() == Some(parent) {
                    // Also covers an unknown-level tail without storing null
                    // levels for every entry in an ordinary linear session.
                    self.cache.legacy_level.clone()
                } else {
                    self.levels_by_entry.get(parent).cloned()
                }
            })
        };
        if entry.get("type").and_then(Value::as_str) == Some("thinking_level_change") {
            level = nonempty_string(entry.get("thinkingLevel"))
                .map(truncate_usage_label)
                .map(str::to_owned);
        }
        if let Some(id) = entry_id {
            if let Some(level) = &level {
                self.levels_by_entry.insert(id.to_string(), level.clone());
                self.cache
                    .recent_levels
                    .push_back((id.to_string(), level.clone()));
                if self.cache.recent_levels.len() > MAX_REASONING_CACHE_ENTRIES {
                    self.cache.recent_levels.pop_front();
                    self.cache.history_omitted = true;
                }
            } else {
                self.levels_by_entry.remove(id);
                self.cache.recent_levels.retain(|(key, _)| key != id);
            }
        }
        self.cache.last_entry_id = entry_id.map(str::to_owned);
        self.cache.legacy_level = level.clone();
        level
    }
}

fn valid_entry_id(entry: &Value) -> Option<&str> {
    nonempty_string(entry.get("id"))
        .filter(|id| crate::session_manager::providers::pi::is_valid_tree_id(id))
}

enum PiRecordOutcome {
    Inserted,
    Updated,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PiFileRevision {
    modified_nanos: i64,
    file_size: u64,
    tail_fingerprint: u32,
    complete: bool,
}

fn revision_marker(flavor: &Flavor) -> u64 {
    if flavor.subagent_tool_results {
        SUBAGENT_REVISION_MARKER
    } else {
        LEGACY_REVISION_MARKER
    }
}

fn accepts_revision_marker(flavor: &Flavor, marker: u64) -> bool {
    if flavor.subagent_tool_results {
        marker == SUBAGENT_REVISION_MARKER
    } else {
        marker == LEGACY_REVISION_MARKER || marker == COMPAT_REVISION_MARKER
    }
}

impl PiFileRevision {
    fn encoded(self, flavor: &Flavor) -> i64 {
        ((revision_marker(flavor) << REVISION_MARKER_SHIFT)
            | (u64::from(self.complete) << REVISION_COMPLETE_SHIFT)
            // The exact size lives in `last_byte_offset`; these bits only keep
            // cursors written before that column was used decodable.
            | (self.file_size.min(REVISION_SIZE_MASK) << REVISION_SIZE_SHIFT)
            | u64::from(self.tail_fingerprint)) as i64
    }
}

#[derive(Debug, Clone, Copy)]
struct PiSyncState {
    revision: PiFileRevision,
    last_line_offset: i64,
    /// Cursors saved before thinking levels were recorded carry no reasoning
    /// checkpoint; their boundary is still valid for usage.
    has_reasoning_context: bool,
}

#[derive(Debug)]
struct PiRequestIdentity {
    request_id: String,
    semantic_id: String,
    has_entry_id: bool,
}

#[derive(Default)]
struct ChildScope {
    /// Canonical paths of every file in this round.
    imported: HashSet<PathBuf>,
    /// Extension-less session paths; a file below one of them is a nested subagent or fork session.
    stems: HashSet<PathBuf>,
    /// Unix seconds of this build's first import; `i64::MIN` when the flavor has no cutoff.
    cutoff: i64,
}

impl ChildScope {
    fn new(files: &[PathBuf], cutoff: i64) -> Self {
        Self {
            imported: files
                .iter()
                .filter_map(|file| fs::canonicalize(file).ok())
                .collect(),
            stems: files.iter().map(|file| file.with_extension("")).collect(),
            cutoff,
        }
    }

    fn is_nested(&self, file: &Path) -> bool {
        file.ancestors().skip(1).any(|dir| self.stems.contains(dir))
    }
}

/// Import usage from every Pi session file under the session browser's current
/// root and layout rules, including nested subagent sessions.
#[cfg(test)]
pub fn sync_pi_usage(db: &Database) -> Result<SessionSyncResult, AppError> {
    sync_flavor(db, &PI)
}

pub(crate) fn sync_pi_usage_with_cursors(
    db: &Database,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    sync_flavor_with_cursors(db, &PI, cursors)
}

#[cfg(test)]
pub(crate) fn sync_flavor(
    db: &Database,
    flavor: &'static Flavor,
) -> Result<SessionSyncResult, AppError> {
    sync_flavor_with_cursors(
        db,
        flavor,
        &crate::services::session_usage::load_sync_cursors(db)?,
    )
}

pub(crate) fn sync_flavor_with_cursors(
    db: &Database,
    flavor: &'static Flavor,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let files = (flavor.session_files)()
        .map_err(|error| AppError::Config(format!("无法发现 {} 会话: {error}", flavor.label)))?;
    Ok(sync_pi_files_with_cursors(db, flavor, &files, cursors))
}

#[cfg(test)]
pub(crate) fn sync_pi_files(
    db: &Database,
    flavor: &'static Flavor,
    files: &[PathBuf],
) -> SessionSyncResult {
    match crate::services::session_usage::load_sync_cursors(db) {
        Ok(cursors) => sync_pi_files_with_cursors(db, flavor, files, &cursors),
        Err(error) => SessionSyncResult {
            errors: vec![format!("预取同步游标失败: {error}")],
            ..Default::default()
        },
    }
}

fn sync_pi_files_with_cursors(
    db: &Database,
    flavor: &'static Flavor,
    files: &[PathBuf],
    cursors: &crate::services::session_usage::SyncCursors,
) -> SessionSyncResult {
    let mut result = SessionSyncResult {
        files_scanned: files.len().min(u32::MAX as usize) as u32,
        ..Default::default()
    };
    let cutoff = match child_cutoff(db, flavor, cursors) {
        Ok(cutoff) => cutoff,
        Err(error) => {
            result
                .errors
                .push(format!("记录 {} 子会话起算时间失败: {error}", flavor.label));
            return result;
        }
    };
    let scope = ChildScope::new(files, cutoff);
    for file_path in files {
        match sync_single_pi_file(db, flavor, file_path, cursors, &scope) {
            Ok(file_result) => result.merge(file_result),
            Err(error) => {
                let message = format!("{}: {error}", file_path.display());
                log::warn!("[{}-SYNC] 会话文件解析失败: {message}", flavor.label);
                result.errors.push(message);
            }
        }
    }

    if result.imported > 0 {
        log::info!(
            "[{}-SYNC] 同步完成: 导入 {} 条, 跳过 {} 条, 扫描 {} 个文件",
            flavor.label,
            result.imported,
            result.skipped,
            result.files_scanned
        );
    }
    result
}

fn child_cutoff(
    db: &Database,
    flavor: &'static Flavor,
    cursors: &std::collections::HashMap<String, crate::services::session_usage::SyncCursor>,
) -> Result<i64, AppError> {
    let Some(cutoff_key) = flavor.cutoff_key else {
        return Ok(i64::MIN);
    };
    if let Some(cursor) = cursors.get(cutoff_key) {
        return Ok(cursor.last_synced_at);
    }
    let now = chrono::Utc::now().timestamp();
    let conn = lock_conn!(db.conn);
    conn.execute(
        "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
         VALUES (?1, 0, 0, ?2)",
        rusqlite::params![cutoff_key, now],
    )
    .map_err(|error| {
        AppError::Database(format!("写入 {} 子会话起算时间失败: {error}", flavor.label))
    })?;
    Ok(now)
}

fn sync_single_pi_file(
    db: &Database,
    flavor: &'static Flavor,
    file_path: &Path,
    cursors: &std::collections::HashMap<String, crate::services::session_usage::SyncCursor>,
    scope: &ChildScope,
) -> Result<SessionSyncResult, AppError> {
    let metadata = fs::symlink_metadata(file_path).map_err(|error| {
        AppError::Config(format!("无法读取 {} 会话文件元数据: {error}", flavor.label))
    })?;
    if !metadata.file_type().is_file()
        || file_path.extension().and_then(|value| value.to_str()) != Some("jsonl")
    {
        return Err(AppError::Config(format!(
            "{} 会话路径不是普通 JSONL 文件",
            flavor.label
        )));
    }
    let file_path_string = file_path.to_string_lossy().to_string();
    let modified = metadata_modified_nanos(&metadata);
    let revision = pi_file_revision(flavor, file_path, &metadata, modified)?;
    let previous = decode_pi_sync_state(flavor, cursors.get(&file_path_string));
    if previous.is_some_and(|state| state.has_reasoning_context && state.revision == revision) {
        return Ok(SessionSyncResult::default());
    }

    // A matching tail at the old EOF identifies Pi's normal append path, so
    // active sessions can seek straight to appended JSONL. Any mismatch is a
    // rewrite and must rescan from the header; the durable request ledger
    // makes that safe.
    let mut reasoning_context = PiReasoningContext::default();
    let mut backfill_through_line = 0;
    let (mut start_after_line, mut start_at_byte) = match previous {
        // Only a cursor without a reasoning checkpoint gets here unchanged.
        Some(state) if state.revision == revision => {
            (state.last_line_offset, Some(state.revision.file_size))
        }
        Some(state)
            if state.revision.complete
                && revision.file_size > state.revision.file_size
                && pi_prefix_tail_matches(flavor, file_path, state.revision)? =>
        {
            (state.last_line_offset, Some(state.revision.file_size))
        }
        Some(_) | None => (0, None),
    };
    if start_at_byte.is_some() {
        let saved = cursors
            .get(&file_path_string)
            .and_then(|cursor| cursor.parser_state.as_deref());
        match saved.and_then(PiReasoningContext::from_json) {
            Some(context) => reasoning_context = context,
            None => {
                // Missing/invalid context cannot seed the append path: replay
                // from the header to rebuild it. Entries up to the old boundary
                // were imported under the child sessions present back then, so
                // they only fill thinking levels and are never inserted again.
                backfill_through_line = start_after_line;
                start_after_line = 0;
                start_at_byte = None;
            }
        }
    }
    let parsed = parse_pi_file(
        flavor,
        file_path,
        start_after_line,
        start_at_byte,
        backfill_through_line,
        revision.file_size,
        modified,
        scope,
        reasoning_context,
    )?;
    let conn = lock_conn!(db.conn);
    let tx = conn.unchecked_transaction().map_err(|error| {
        AppError::Database(format!("启动 {} 用量导入事务失败: {error}", flavor.label))
    })?;
    let mut result = SessionSyncResult::default();
    let mut updated = false;
    for record in &parsed.backfill {
        updated |= fill_pi_reasoning_effort(&tx, flavor, record)?;
        result.skipped = result.skipped.saturating_add(1);
    }
    for record in &parsed.records {
        match insert_pi_record(&tx, flavor, record)? {
            PiRecordOutcome::Inserted => result.imported = result.imported.saturating_add(1),
            outcome => {
                updated |= matches!(outcome, PiRecordOutcome::Updated);
                result.skipped = result.skipped.saturating_add(1);
            }
        }
    }

    update_pi_sync_state_on_conn(&tx, flavor, &file_path_string, revision, &parsed)?;
    tx.commit().map_err(|error| {
        AppError::Database(format!("提交 {} 用量导入事务失败: {error}", flavor.label))
    })?;
    if parsed.incomplete_tail {
        result.deferred_files = 1;
    }
    if updated {
        crate::usage_events::notify_log_recorded();
    }
    Ok(result)
}

/// 从批量预取的游标解码 Pi 同步状态（revision 编码在 `last_synced_at`）。
fn decode_pi_sync_state(
    flavor: &Flavor,
    cursor: Option<&crate::services::session_usage::SyncCursor>,
) -> Option<PiSyncState> {
    let cursor = cursor?;
    let last_line_offset = cursor.last_line_offset;
    let encoded_revision = cursor.last_synced_at as u64;
    if !accepts_revision_marker(flavor, encoded_revision >> REVISION_MARKER_SHIFT) {
        return None;
    }
    let file_size = match cursor.last_byte_offset {
        Some(size) => u64::try_from(size).ok()?,
        None => (encoded_revision >> REVISION_SIZE_SHIFT) & REVISION_SIZE_MASK,
    };
    if last_line_offset < 0
        || last_line_offset > crate::session_manager::providers::pi::MAX_TREE_ENTRIES as i64 + 1
    {
        return None;
    }
    Some(PiSyncState {
        revision: PiFileRevision {
            modified_nanos: cursor.last_modified,
            file_size,
            tail_fingerprint: encoded_revision as u32,
            complete: ((encoded_revision >> REVISION_COMPLETE_SHIFT) & 1) == 1,
        },
        last_line_offset,
        has_reasoning_context: cursor.parser_state.is_some(),
    })
}

fn update_pi_sync_state_on_conn(
    conn: &rusqlite::Connection,
    flavor: &'static Flavor,
    file_path: &str,
    revision: PiFileRevision,
    parsed: &ParsedPiFile,
) -> Result<(), AppError> {
    let context = serde_json::to_string(&parsed.reasoning_cache).map_err(|error| {
        AppError::Database(format!(
            "序列化 {} 思考强度上下文失败: {error}",
            flavor.label
        ))
    })?;
    update_sync_state_on_conn(
        conn,
        file_path,
        revision.modified_nanos,
        parsed.last_complete_line,
    )?;
    // Keep the append proof and branch context in the same transaction as
    // usage rows. The tagged revision is private to Pi's last_synced_at values.
    conn.execute(
        "UPDATE session_log_sync SET last_synced_at = ?2, last_byte_offset = ?3, parser_state = ?4
         WHERE file_path = ?1",
        rusqlite::params![
            file_path,
            revision.encoded(flavor),
            i64::try_from(revision.file_size).unwrap_or(i64::MAX),
            context
        ],
    )
    .map_err(|error| {
        AppError::Database(format!("更新 {} 会话同步状态失败: {error}", flavor.label))
    })?;
    Ok(())
}

fn pi_file_revision(
    flavor: &'static Flavor,
    file_path: &Path,
    metadata: &fs::Metadata,
    modified_nanos: i64,
) -> Result<PiFileRevision, AppError> {
    let tail_len = metadata.len().min(REVISION_TAIL_BYTES);
    let mut tail = vec![0; tail_len as usize];
    if tail_len > 0 {
        let mut file = File::open(file_path).map_err(|error| {
            AppError::Config(format!("无法打开 {} 会话文件: {error}", flavor.label))
        })?;
        file.seek(SeekFrom::Start(metadata.len() - tail_len))
            .and_then(|_| file.read_exact(&mut tail))
            .map_err(|error| {
                AppError::Config(format!("无法读取 {} 会话文件尾部: {error}", flavor.label))
            })?;
    }

    let complete = tail.last() == Some(&b'\n');
    let tail_fingerprint = pi_tail_fingerprint(&tail);
    Ok(PiFileRevision {
        modified_nanos,
        file_size: metadata.len(),
        tail_fingerprint,
        complete,
    })
}

fn pi_prefix_tail_matches(
    flavor: &'static Flavor,
    file_path: &Path,
    previous: PiFileRevision,
) -> Result<bool, AppError> {
    let tail_len = previous.file_size.min(REVISION_TAIL_BYTES);
    let mut tail = vec![0; tail_len as usize];
    if tail_len > 0 {
        let mut file = File::open(file_path).map_err(|error| {
            AppError::Config(format!("无法打开 {} 会话文件: {error}", flavor.label))
        })?;
        file.seek(SeekFrom::Start(previous.file_size - tail_len))
            .and_then(|_| file.read_exact(&mut tail))
            .map_err(|error| {
                AppError::Config(format!("无法校验 {} 会话追加边界: {error}", flavor.label))
            })?;
    }
    Ok(pi_tail_fingerprint(&tail) == previous.tail_fingerprint)
}

fn pi_tail_fingerprint(tail: &[u8]) -> u32 {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, b"pi-session-tail-v1");
    hash_field(&mut hasher, tail);
    let digest = hasher.finalize();
    u32::from_be_bytes(digest[..4].try_into().unwrap_or_default())
}

#[allow(clippy::too_many_arguments)]
fn parse_pi_file(
    flavor: &'static Flavor,
    file_path: &Path,
    start_after_line: i64,
    start_at_byte: Option<u64>,
    backfill_through_line: i64,
    snapshot_size: u64,
    file_modified_nanos: i64,
    scope: &ChildScope,
    mut reasoning_context: PiReasoningContext,
) -> Result<ParsedPiFile, AppError> {
    let file = File::open(file_path).map_err(|error| {
        AppError::Config(format!("无法打开 {} 会话文件: {error}", flavor.label))
    })?;
    let mut reader = BufReader::new(file);
    let mut buffer = String::new();
    let mut line_number = 0i64;
    let mut bytes_read = 0u64;
    let mut session_id = None;
    let mut session_timestamp = None;
    let mut records = Vec::new();
    let mut backfill = Vec::new();
    let mut incomplete_tail = false;
    let nested = scope.is_nested(file_path);
    let mut version = 1;

    loop {
        buffer.clear();
        let remaining = snapshot_size.saturating_sub(bytes_read);
        if remaining == 0 {
            break;
        }
        let read = Read::by_ref(&mut reader)
            .take(remaining.min(MAX_USAGE_LINE_BYTES + 1))
            .read_line(&mut buffer)
            .map_err(|error| {
                AppError::Config(format!("无法读取 {} 会话文件: {error}", flavor.label))
            })?;
        if read == 0 {
            return Err(AppError::Config(format!(
                "{} 会话文件在读取期间被截断",
                flavor.label
            )));
        }
        if read as u64 > MAX_USAGE_LINE_BYTES {
            return Err(AppError::Config(format!(
                "{} 会话单行超过 {MAX_USAGE_LINE_BYTES} 字节安全上限",
                flavor.label
            )));
        }
        bytes_read = bytes_read.saturating_add(read as u64);
        let has_newline = buffer.ends_with('\n');
        let line = buffer.trim();
        let value = if line.is_empty() {
            None
        } else {
            match serde_json::from_str::<Value>(line) {
                Ok(value) => Some(value),
                Err(_) if !has_newline => {
                    incomplete_tail = true;
                    break;
                }
                Err(_) => None,
            }
        };
        line_number = line_number.saturating_add(1);
        if line_number > crate::session_manager::providers::pi::MAX_TREE_ENTRIES as i64 + 1 {
            return Err(AppError::Config(format!(
                "{} 会话超过 {} 条 entry 安全上限",
                flavor.label,
                crate::session_manager::providers::pi::MAX_TREE_ENTRIES
            )));
        }
        let Some(value) = value else {
            if !has_newline {
                incomplete_tail = true;
                break;
            }
            continue;
        };

        if session_id.is_none() {
            let entry_type = value.get("type").and_then(Value::as_str);
            // Oh My Pi opens with a fixed-width `{"type":"title"}` slot before
            // the header. It carries no usage; skip it and keep looking.
            if flavor.title_slot && entry_type == Some("title") {
                continue;
            }
            if entry_type != Some("session") {
                return Err(AppError::Config(format!(
                    "{} 会话的首条有效 JSON 不是 session header",
                    flavor.label
                )));
            }
            session_id = value
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| crate::session_manager::providers::pi::is_valid_tree_id(id))
                .map(str::to_string);
            version = value.get("version").and_then(Value::as_u64).unwrap_or(1);
            if session_id.is_none() {
                return Err(AppError::Config(format!(
                    "{} 会话 header 缺少 id",
                    flavor.label
                )));
            }
            let header_timestamp_millis = value.get("timestamp").and_then(parse_timestamp_millis);
            session_timestamp = header_timestamp_millis.map(|timestamp| timestamp / 1000);
            if let Some(byte_offset) = start_at_byte.filter(|offset| *offset >= bytes_read) {
                reader.seek(SeekFrom::Start(byte_offset)).map_err(|error| {
                    AppError::Config(format!("无法定位 {} 会话增量边界: {error}", flavor.label))
                })?;
                bytes_read = byte_offset;
                line_number = start_after_line;
            }
            continue;
        }
        if reasoning_context.needs_history(&value, version) {
            // At most one retry: the fresh context keeps every level while
            // replaying this snapshot. Only entries after the original cursor
            // become usage records, so old/pruned requests stay untouched.
            drop((records, backfill, reasoning_context, reader, buffer));
            return parse_pi_file(
                flavor,
                file_path,
                start_after_line,
                None,
                backfill_through_line,
                snapshot_size,
                file_modified_nanos,
                scope,
                PiReasoningContext::default(),
            );
        }
        let reasoning_effort = reasoning_context.observe(&value, version);
        if line_number <= start_after_line {
            continue;
        }
        let target = if line_number <= backfill_through_line {
            &mut backfill
        } else {
            &mut records
        };
        if let Some(subagent) = parse_subagent_records(
            flavor,
            &value,
            session_id.as_deref().unwrap_or_default(),
            session_timestamp,
            file_modified_nanos / 1_000_000_000,
        ) {
            // Same rule as below: before the cutoff a nested file's usage is
            // carried by its parent's projection.
            target.extend(
                subagent
                    .into_iter()
                    .filter(|record| !nested || record.created_at >= scope.cutoff),
            );
            continue;
        }
        let Some(mut record) = parse_usage_record(
            flavor,
            &value,
            session_id.as_deref().unwrap_or_default(),
            session_timestamp,
            file_modified_nanos / 1_000_000_000,
        ) else {
            continue;
        };
        // Before the cutoff the parent's projections carry child usage; from it on, the child files do.
        let from_cutoff = record.created_at >= scope.cutoff;
        if (nested && !from_cutoff)
            || (from_cutoff && duplicates_imported_sessions(&value, &scope.imported))
        {
            continue;
        }
        // Tool usage and summaries can use independent models/settings.
        // Only assistant requests inherit the conversation's thinking level.
        if value.pointer("/message/role").and_then(Value::as_str) == Some("assistant") {
            record.reasoning_effort = record.reasoning_effort.or(reasoning_effort);
        }
        target.push(record);
    }

    if session_id.is_none() && !incomplete_tail {
        return Err(AppError::Config(format!(
            "{} 会话没有有效 header",
            flavor.label
        )));
    }
    Ok(ParsedPiFile {
        records,
        backfill,
        last_complete_line: line_number,
        incomplete_tail,
        reasoning_cache: reasoning_context.cache,
    })
}

/// Only recognize the official example extension's tool-result contract.
/// Preserve the legacy top-level usage path and request IDs for pi-subagents.
/// Do not walk arbitrary details/compaction snapshots looking for `usage`.
///
/// pi-subagents reuses the `subagent` tool name and a similar `details`
/// shape, but its children keep their own session files, linked through
/// `sessionFile`. Those files (or, before the cutoff, the projection's
/// top-level usage) are the record of that usage, so any linked session
/// leaves the entry to the projection path and nothing is read from details.
fn parse_subagent_records(
    flavor: &'static Flavor,
    entry: &Value,
    session_id: &str,
    session_timestamp: Option<i64>,
    file_timestamp: i64,
) -> Option<Vec<PiUsageRecord>> {
    if !flavor.subagent_tool_results || entry.get("type")?.as_str()? != "message" {
        return None;
    }
    let message = entry.get("message")?;
    if message.get("role")?.as_str()? != "toolResult"
        || message.get("toolName")?.as_str()? != "subagent"
        || message.get("usage").is_some()
    {
        return None;
    }
    let details = message.get("details")?;
    if !matches!(
        details.get("mode")?.as_str()?,
        "single" | "parallel" | "chain"
    ) {
        return None;
    }
    let mut linked_sessions = Vec::new();
    collect_session_files(details, &mut linked_sessions);
    if !linked_sessions.is_empty() {
        return None;
    }
    let results = details.get("results")?.as_array()?;
    let parent_identity =
        pi_request_identity(flavor, entry, "subagent", &Value::Null, Some(message));
    let mut records = Vec::new();
    for (result_index, result) in results.iter().enumerate() {
        let mut has_request_usage = false;
        if let Some(messages) = result.get("messages").and_then(Value::as_array) {
            for (message_index, child) in messages.iter().enumerate() {
                if child.get("role").and_then(Value::as_str) != Some("assistant")
                    || !child.get("usage").is_some_and(Value::is_object)
                {
                    continue;
                }
                has_request_usage = true;
                let child_entry = serde_json::json!({
                    "type": "message",
                    "id": format!("{}:result:{result_index}:message:{message_index}", parent_identity.request_id),
                    // The parent entry is written after the entire task; it is
                    // not a per-request end time. Never infer latency from it.
                    "timestamp": child.get("timestamp").or_else(|| entry.get("timestamp")),
                    "message": child,
                });
                if let Some(record) = parse_usage_record(
                    flavor,
                    &child_entry,
                    session_id,
                    session_timestamp,
                    file_timestamp,
                ) {
                    records.push(record);
                }
            }
        }
        if has_request_usage {
            continue; // `result.usage` is the sum of these requests.
        }
        // Some saved results retain only the summary. Its cost is a scalar,
        // unlike AssistantMessage.usage.cost. Keep it as one aggregate record;
        // `turns` cannot reconstruct individual requests or their timing.
        if let Some(usage) = result.get("usage").filter(|value| value.is_object()) {
            let mut usage = usage.clone();
            usage["cost"] = serde_json::json!({"total": usage.get("cost").cloned()});
            let aggregate_entry = serde_json::json!({
                "type": "message",
                "id": format!("{}:result:{result_index}:aggregate", parent_identity.request_id),
                "timestamp": entry.get("timestamp"),
                "message": {
                    "role": "assistant",
                    "model": result.get("model"),
                    "stopReason": result.get("stopReason"),
                    "errorMessage": result.get("errorMessage"),
                    "usage": usage,
                },
            });
            if let Some(record) = parse_usage_record(
                flavor,
                &aggregate_entry,
                session_id,
                session_timestamp,
                file_timestamp,
            ) {
                records.push(record);
            }
        }
    }
    Some(records)
}

/// A pi-subagents projection sums the usage of the child sessions it links.
fn duplicates_imported_sessions(entry: &Value, imported_sessions: &HashSet<PathBuf>) -> bool {
    let links = projection_session_files(entry);
    !links.is_empty()
        && links
            .into_iter()
            .all(|link| fs::canonicalize(link).is_ok_and(|path| imported_sessions.contains(&path)))
}

fn projection_session_files(entry: &Value) -> Vec<&str> {
    let mut links = Vec::new();
    let message = entry.get("message").filter(|message| {
        entry.get("type").and_then(Value::as_str) == Some("message")
            && message.get("role").and_then(Value::as_str) == Some("toolResult")
            && message.get("usage").is_some()
    });
    if let Some(details) = message.and_then(|message| message.get("details")) {
        collect_session_files(details, &mut links);
    }
    links
}

fn collect_session_files<'a>(value: &'a Value, links: &mut Vec<&'a str>) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                match field {
                    Value::String(link) if key == "sessionFile" => links.push(link),
                    _ => collect_session_files(field, links),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_session_files(item, links);
            }
        }
        _ => {}
    }
}

fn parse_usage_record(
    flavor: &'static Flavor,
    entry: &Value,
    session_id: &str,
    session_timestamp: Option<i64>,
    file_timestamp: i64,
) -> Option<PiUsageRecord> {
    let entry_type = entry.get("type").and_then(Value::as_str)?;
    // `carrier` holds the provider/model/stopReason/errorMessage fields: the
    // nested `message` for message entries, the entry itself for the carriers
    // Oh My Pi writes at top level.
    let (kind, usage_value, carrier) = match entry_type {
        "message" => {
            let message = entry.get("message")?;
            match message.get("role").and_then(Value::as_str) {
                Some("assistant") => ("assistant", message.get("usage")?, Some(message)),
                Some("toolResult") => ("tool_result", message.get("usage")?, Some(message)),
                _ => return None,
            }
        }
        // Pi 1.5+: calls that are not assistant messages, such as cache warming and
        // usage reported by extensions. Any `kind` counts as normal usage.
        "usage" if flavor.usage_entries => ("usage", entry.get("usage")?, Some(entry)),
        "compaction" => ("compaction", entry.get("usage")?, None),
        "branch_summary" => ("branch_summary", entry.get("usage")?, None),
        // Oh My Pi records calls outside the conversation — auto-thinking
        // judges, job widgets, completion probes — here, with the request
        // metadata at the entry's top level.
        "model_usage" if flavor.model_usage_carrier => {
            ("model_usage", entry.get("usage")?, Some(entry))
        }
        // Step Code persists auto-compaction LLM requests as `custom` entries
        // with `customType == "step-auto-clm-usage"`. Enforce upstream's origin
        // check (`data.sessionId === header.id`) so forked sessions never
        // double-count parent compaction usage.
        "custom"
            if flavor.step_auto_clm_usage
                && entry.get("customType").and_then(Value::as_str)
                    == Some("step-auto-clm-usage") =>
        {
            let data = entry.get("data").filter(|value| value.is_object())?;
            if data.get("sessionId").and_then(Value::as_str) != Some(session_id) {
                return None;
            }
            let usage = match data.get("usage") {
                Some(value) if value.is_object() => value,
                // Failed auto-compaction rows may omit `usage` (`missingUsage: true`);
                // non-error rows without usage are skipped by the zero-usage check below.
                None | Some(Value::Null) => &Value::Null,
                Some(_) => return None,
            };
            ("step_auto_clm_usage", usage, Some(data))
        }
        _ => return None,
    };
    let attributed = matches!(
        kind,
        "assistant" | "model_usage" | "usage" | "step_auto_clm_usage"
    );

    let event_timestamp_millis = entry
        .get("timestamp")
        .and_then(parse_timestamp_millis)
        .or_else(|| {
            carrier
                .and_then(|value| value.get("timestamp"))
                .and_then(parse_timestamp_millis)
        });
    let input_tokens = token_count(usage_value, "input");
    let output_tokens = token_count(usage_value, "output");
    let cache_read_tokens = token_count(usage_value, "cacheRead");
    let cache_write_tokens = token_count(usage_value, "cacheWrite");
    let costs = parse_costs(usage_value.get("cost"));
    let stop_reason = attributed
        .then(|| carrier.and_then(|value| nonempty_string(value.get("stopReason"))))
        .flatten();
    let auto_clm_error = (kind == "step_auto_clm_usage")
        .then(|| carrier.and_then(|value| nonempty_string(value.get("error"))))
        .flatten();
    let failed = matches!(stop_reason, Some("error" | "aborted")) || auto_clm_error.is_some();
    if input_tokens == 0
        && output_tokens == 0
        && cache_read_tokens == 0
        && cache_write_tokens == 0
        && costs.reported().is_none()
        && !failed
    {
        return None;
    }

    let (provider_id, model, request_model) = if attributed {
        let carrier = carrier?;
        let provider = bounded_label(carrier.get("provider"), flavor.provider_placeholder);
        let requested = bounded_label(carrier.get("model"), UNKNOWN_MODEL);
        let actual = nonempty_string(carrier.get("responseModel"))
            .map(truncate_usage_label)
            .unwrap_or(&requested)
            .to_string();
        (provider, actual, requested)
    } else {
        (
            flavor.provider_placeholder.to_string(),
            UNKNOWN_MODEL.to_string(),
            UNKNOWN_MODEL.to_string(),
        )
    };

    let created_at = event_timestamp_millis
        .map(|timestamp| timestamp / 1000)
        .or(session_timestamp)
        .unwrap_or(file_timestamp)
        .clamp(MIN_SQLITE_UNIX_MILLIS / 1000, MAX_SQLITE_UNIX_MILLIS / 1000);

    let (status_code, error_message) = if attributed {
        if stop_reason == Some("aborted")
            || stop_reason == Some("error")
            || auto_clm_error.is_some()
        {
            let fallback = if stop_reason == Some("aborted") {
                format!("{} request aborted", flavor.label)
            } else {
                format!("{} request failed", flavor.label)
            };
            let error: String = carrier
                .and_then(|value| {
                    nonempty_string(value.get("errorMessage")).or_else(|| {
                        (kind == "step_auto_clm_usage")
                            .then_some(())
                            .and_then(|()| nonempty_string(value.get("error")))
                    })
                })
                .unwrap_or(&fallback)
                .chars()
                .take(4096)
                .collect();
            (
                if stop_reason == Some("aborted") {
                    499
                } else {
                    500
                },
                Some(error),
            )
        } else {
            (200, None)
        }
    } else {
        (200, None)
    };

    let identity = pi_request_identity(flavor, entry, kind, usage_value, carrier);

    // Oh My Pi writes `duration` (milliseconds) and Pi (v1.10.0+) writes `durationMs`
    // (monotonic clock from stream creation to finalization) on the message itself;
    // both include first-token waiting, so they remain estimated latencies. Older Pi
    // sessions omit both, in which case we fall back to `entry.timestamp - message.timestamp`.
    // Other usage carriers have no equivalent request-start timestamp.
    let latency_ms = if attributed {
        match carrier.and_then(measured_duration_ms) {
            Some(measured) => measured.unwrap_or(0),
            None => (|| {
                let start = carrier?.get("timestamp").and_then(parse_timestamp_millis)?;
                let end = entry.get("timestamp").and_then(parse_timestamp_millis)?;
                estimated_latency_ms(start, end)
            })()
            .unwrap_or(0),
        }
    } else {
        0
    };

    // Oh My Pi reports `ttft` as fractional milliseconds from request start.
    let first_token_ms = carrier
        .and_then(|value| value.get("ttft"))
        .and_then(Value::as_f64)
        .and_then(|ms| estimated_first_token_ms(0, ms.round() as i64, latency_ms));

    Some(PiUsageRecord {
        request_id: identity.request_id,
        semantic_id: identity.semantic_id,
        has_entry_id: identity.has_entry_id,
        provider_id,
        model,
        request_model,
        reasoning_effort: carrier
            .and_then(|value| nonempty_string(value.get("thinkingLevel")))
            .map(truncate_usage_label)
            .map(str::to_owned),
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        costs,
        latency_ms,
        first_token_ms,
        status_code,
        error_message,
        created_at,
        session_id: session_id.to_string(),
    })
}

fn measured_duration_ms(carrier: &Value) -> Option<Option<i64>> {
    ["duration", "durationMs"].into_iter().find_map(|key| {
        let duration = carrier.get(key)?.as_f64()?;
        if !duration.is_finite() || duration <= 0.0 {
            return None;
        }
        let rounded = duration.round();
        let bounded = (rounded <= i64::MAX as f64)
            .then(|| estimated_latency_ms(0, rounded as i64))
            .flatten();
        Some(bounded)
    })
}

fn nonempty_string(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn bounded_label(value: Option<&Value>, fallback: &str) -> String {
    truncate_usage_label(nonempty_string(value).unwrap_or(fallback)).to_string()
}

fn truncate_usage_label(value: &str) -> &str {
    if value.len() <= MAX_USAGE_LABEL_BYTES {
        return value;
    }
    let mut end = MAX_USAGE_LABEL_BYTES;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

fn token_count(usage: &Value, key: &str) -> u32 {
    usage
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32
}

fn parse_costs(value: Option<&Value>) -> PiCosts {
    let decimal = |key| {
        value
            .and_then(|cost| cost.get(key))
            .and_then(parse_decimal)
            .unwrap_or(Decimal::ZERO)
            .max(Decimal::ZERO)
    };
    PiCosts {
        input: decimal("input"),
        output: decimal("output"),
        cache_read: decimal("cacheRead"),
        cache_write: decimal("cacheWrite"),
        total: decimal("total"),
    }
}

fn parse_decimal(value: &Value) -> Option<Decimal> {
    let raw = match value {
        Value::Number(number) => number.to_string(),
        Value::String(value) => value.clone(),
        _ => return None,
    };
    Decimal::from_str(&raw)
        .or_else(|_| Decimal::from_scientific(&raw))
        .ok()
}

fn parse_timestamp_millis(value: &Value) -> Option<i64> {
    let timestamp = if let Some(timestamp) = value.as_i64() {
        if !(-100_000_000_000..=100_000_000_000).contains(&timestamp) {
            timestamp
        } else {
            timestamp.saturating_mul(1000)
        }
    } else {
        value
            .as_str()
            .and_then(|timestamp| chrono::DateTime::parse_from_rfc3339(timestamp).ok())?
            .timestamp_millis()
    };
    (MIN_SQLITE_UNIX_MILLIS..=MAX_SQLITE_UNIX_MILLIS)
        .contains(&timestamp)
        .then_some(timestamp)
}

fn pi_request_identity(
    flavor: &'static Flavor,
    entry: &Value,
    kind: &str,
    usage: &Value,
    message: Option<&Value>,
) -> PiRequestIdentity {
    let mut hasher = Sha256::new();
    // Pi's tag and version stay byte-identical: the ledger that makes the ids
    // unique is durable, so a new domain separator would re-import history.
    let semantic_tag = format!("{}-semantic-v1", flavor.hash_tag);
    hash_field(&mut hasher, semantic_tag.as_bytes());
    hash_field(&mut hasher, kind.as_bytes());

    for (label, value) in [
        (b"entry_timestamp".as_slice(), entry.get("timestamp")),
        (
            b"message_timestamp".as_slice(),
            message.and_then(|value| value.get("timestamp")),
        ),
    ] {
        if let Some(value) = value {
            hash_field(&mut hasher, label);
            hash_json(&mut hasher, value);
        }
    }
    if let Some(message) = message {
        for key in [
            "provider",
            "model",
            "responseModel",
            "responseId",
            "api",
            "toolCallId",
            "toolName",
            "stopReason",
            "errorMessage",
        ] {
            if let Some(value) = message.get(key) {
                hash_field(&mut hasher, key.as_bytes());
                hash_json(&mut hasher, value);
            }
        }
        if kind == "step_auto_clm_usage" {
            for key in ["error", "attemptId", "request", "sessionId", "sourceLeafId"] {
                if let Some(value) = message.get(key) {
                    hash_field(&mut hasher, key.as_bytes());
                    hash_json(&mut hasher, value);
                }
            }
        }
        if let Some(content) = message.get("content") {
            hash_field(&mut hasher, b"content");
            hash_json(&mut hasher, content);
        }
    } else if let Some(summary) = entry.get("summary") {
        hash_field(&mut hasher, b"summary");
        hash_json(&mut hasher, summary);
    }
    hash_field(&mut hasher, b"usage");
    hash_json(&mut hasher, usage);
    let semantic_id = format!("{}_semantic:{:x}", flavor.id_prefix, hasher.finalize());
    let entry_id = nonempty_string(entry.get("id"));
    let auto_clm_attempt_id = (kind == "step_auto_clm_usage")
        .then(|| message.and_then(|data| nonempty_string(data.get("attemptId"))))
        .flatten();
    let auto_clm_request = (kind == "step_auto_clm_usage")
        .then(|| message.and_then(|data| data.get("request")))
        .flatten();
    let (request_id, has_entry_id) = if let Some(entry_id) = entry_id {
        let request_tag = format!("{}-request-v3", flavor.hash_tag);
        let mut request_hasher = Sha256::new();
        hash_field(&mut request_hasher, request_tag.as_bytes());
        hash_field(&mut request_hasher, kind.as_bytes());
        hash_field(&mut request_hasher, entry_id.as_bytes());
        if let Some(attempt_id) = auto_clm_attempt_id {
            hash_field(&mut request_hasher, b"attemptId");
            hash_field(&mut request_hasher, attempt_id.as_bytes());
        }
        if let Some(request) = auto_clm_request {
            hash_field(&mut request_hasher, b"request");
            hash_json(&mut request_hasher, request);
        }
        if let Some(timestamp) = entry.get("timestamp") {
            hash_json(&mut request_hasher, timestamp);
        }
        (
            format!("{}:{:x}", flavor.id_prefix, request_hasher.finalize()),
            true,
        )
    } else if let Some(attempt_id) = auto_clm_attempt_id {
        let request_tag = format!("{}-request-v3", flavor.hash_tag);
        let mut request_hasher = Sha256::new();
        hash_field(&mut request_hasher, request_tag.as_bytes());
        hash_field(&mut request_hasher, kind.as_bytes());
        hash_field(&mut request_hasher, b"attemptId");
        hash_field(&mut request_hasher, attempt_id.as_bytes());
        if let Some(request) = auto_clm_request {
            hash_field(&mut request_hasher, b"request");
            hash_json(&mut request_hasher, request);
        }
        if let Some(timestamp) = entry.get("timestamp") {
            hash_json(&mut request_hasher, timestamp);
        }
        (
            format!("{}:{:x}", flavor.id_prefix, request_hasher.finalize()),
            true,
        )
    } else {
        (semantic_id.clone(), false)
    };
    PiRequestIdentity {
        request_id,
        semantic_id,
        has_entry_id,
    }
}

fn hash_json(hasher: &mut Sha256, value: &Value) {
    match value {
        Value::Null => hash_field(hasher, b"null"),
        Value::Bool(value) => {
            hash_field(hasher, b"bool");
            hash_field(hasher, if *value { b"true" } else { b"false" });
        }
        Value::Number(value) => {
            hash_field(hasher, b"number");
            hash_field(hasher, value.to_string().as_bytes());
        }
        Value::String(value) => {
            hash_field(hasher, b"string");
            hash_field(hasher, value.as_bytes());
        }
        Value::Array(values) => {
            hash_field(hasher, b"array");
            hash_field(hasher, &(values.len() as u64).to_be_bytes());
            for value in values {
                hash_json(hasher, value);
            }
        }
        Value::Object(values) => {
            hash_field(hasher, b"object");
            hash_field(hasher, &(values.len() as u64).to_be_bytes());
            let mut keys: Vec<_> = values.keys().collect();
            keys.sort_unstable();
            for key in keys {
                hash_field(hasher, key.as_bytes());
                hash_json(hasher, &values[key]);
            }
        }
    }
}

fn hash_field(hasher: &mut Sha256, value: &[u8]) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value);
}

fn pi_ledger_error(flavor: &Flavor, action: &str, error: rusqlite::Error) -> AppError {
    AppError::Database(format!(
        "{action} {} 用量去重账本失败: {error}",
        flavor.label
    ))
}

/// Ledger lookup for an already imported request: `Some(true)` when its
/// request ID is known, `Some(false)` when only its semantic ID is.
fn pi_record_seen(
    conn: &rusqlite::Connection,
    flavor: &Flavor,
    record: &PiUsageRecord,
) -> Result<Option<bool>, AppError> {
    let request_seen: bool = conn
        .query_row(
            PI_REQUEST_DEDUP_SQL,
            rusqlite::params![flavor.data_source, record.request_id],
            |row| row.get(0),
        )
        .map_err(|error| pi_ledger_error(flavor, "查询", error))?;
    if request_seen {
        return Ok(Some(true));
    }
    let semantic_seen: bool = conn
        .query_row(
            if record.has_entry_id {
                PI_LEGACY_SEMANTIC_DEDUP_SQL
            } else {
                PI_SEMANTIC_DEDUP_SQL
            },
            rusqlite::params![flavor.data_source, record.semantic_id],
            |row| row.get(0),
        )
        .map_err(|error| pi_ledger_error(flavor, "查询", error))?;
    Ok(semantic_seen.then_some(false))
}

/// Fills a missing thinking level on an already imported request. Never
/// inserts usage: a request the ledger does not know stays unimported.
fn fill_pi_reasoning_effort(
    conn: &rusqlite::Connection,
    flavor: &Flavor,
    record: &PiUsageRecord,
) -> Result<bool, AppError> {
    match pi_record_seen(conn, flavor, record)? {
        Some(request_seen) => fill_seen_pi_reasoning_effort(conn, flavor, record, request_seen),
        None => Ok(false),
    }
}

fn fill_seen_pi_reasoning_effort(
    conn: &rusqlite::Connection,
    flavor: &Flavor,
    record: &PiUsageRecord,
    request_seen: bool,
) -> Result<bool, AppError> {
    let Some(effort) = &record.reasoning_effort else {
        return Ok(false);
    };
    // Keep normal backfills as primary-key lookups. The semantic
    // fallback is only needed for legacy IDs migrated by Pi.
    let changed = if request_seen {
        conn.execute(
            "UPDATE proxy_request_logs SET reasoning_effort = ?1
             WHERE data_source = ?2 AND reasoning_effort IS NULL AND request_id = ?3",
            rusqlite::params![effort, flavor.data_source, record.request_id],
        )?
    } else {
        conn.execute(
            "UPDATE proxy_request_logs SET reasoning_effort = ?1
             WHERE data_source = ?2 AND reasoning_effort IS NULL
               AND request_id IN (
                   SELECT request_id FROM session_usage_dedup
                   WHERE data_source = ?2 AND semantic_id = ?3
                     AND (?4 = 0 OR has_entry_id = 0)
               )",
            rusqlite::params![
                effort,
                flavor.data_source,
                record.semantic_id,
                record.has_entry_id
            ],
        )?
    };
    Ok(changed > 0)
}

fn insert_pi_record(
    conn: &rusqlite::Connection,
    flavor: &'static Flavor,
    record: &PiUsageRecord,
) -> Result<PiRecordOutcome, AppError> {
    if let Some(request_seen) = pi_record_seen(conn, flavor, record)? {
        return Ok(
            if fill_seen_pi_reasoning_effort(conn, flavor, record, request_seen)? {
                PiRecordOutcome::Updated
            } else {
                PiRecordOutcome::Skipped
            },
        );
    }
    conn.execute(
        "INSERT OR IGNORE INTO session_usage_dedup
         (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            flavor.data_source,
            record.request_id,
            record.semantic_id,
            i64::from(record.has_entry_id),
        ],
    )
    .map_err(|error| pi_ledger_error(flavor, "写入", error))?;

    let usage = TokenUsage {
        input_tokens: record.input_tokens,
        output_tokens: record.output_tokens,
        cache_read_tokens: record.cache_read_tokens,
        cache_creation_tokens: record.cache_write_tokens,
        cache_creation_1h_tokens: 0,
        model: Some(record.model.clone()),
        message_id: None,
    };
    let reported = record.costs.reported();
    let self_priced = reported.is_none();
    let costs = reported.or_else(|| {
        find_model_pricing(conn, &record.model).map(|pricing| {
            let calculated =
                CostCalculator::calculate_for_app(flavor.app_type, &usage, &pricing, Decimal::ONE);
            (
                calculated.input_cost,
                calculated.output_cost,
                calculated.cache_read_cost,
                calculated.cache_creation_cost,
                calculated.total_cost,
            )
        })
    });
    let (input_cost, output_cost, cache_read_cost, cache_write_cost, total_cost) =
        costs.unwrap_or((
            Decimal::ZERO,
            Decimal::ZERO,
            Decimal::ZERO,
            Decimal::ZERO,
            Decimal::ZERO,
        ));

    let changed = conn
        .execute(
            "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model, pricing_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_token_semantics,
            input_cost_usd, output_cost_usd, cache_read_cost_usd,
            cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id,
            provider_type, is_streaming, cost_multiplier, created_at, data_source, reasoning_effort
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
            ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27
        )",
            rusqlite::params![
                record.request_id,
                record.provider_id,
                flavor.app_type,
                record.model,
                record.request_model,
                record.model,
                record.input_tokens,
                record.output_tokens,
                record.cache_read_tokens,
                record.cache_write_tokens,
                INPUT_TOKEN_SEMANTICS_FRESH,
                input_cost.to_string(),
                output_cost.to_string(),
                cache_read_cost.to_string(),
                cache_write_cost.to_string(),
                total_cost.to_string(),
                record.latency_ms,
                record.first_token_ms,
                record.status_code,
                record.error_message,
                record.session_id,
                Some(flavor.data_source),
                1i64,
                "1.0",
                record.created_at,
                flavor.data_source,
                record.reasoning_effort,
            ],
        )
        .map_err(|error| {
            AppError::Database(format!("插入 {} 会话用量失败: {error}", flavor.label))
        })?;
    if changed == 0 {
        return Ok(PiRecordOutcome::Skipped);
    }
    if self_priced {
        Database::apply_session_peak_pricing(conn, &record.request_id, &record.model, None, None)?;
    }
    Ok(PiRecordOutcome::Inserted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs::FileTimes;
    use std::io::Write;

    fn session_path(root: &Path, name: &str) -> PathBuf {
        root.join(format!("{name}.jsonl"))
    }

    fn write_lines(path: &Path, lines: &[&str]) {
        let mut file = File::create(path).expect("create session");
        for line in lines {
            writeln!(file, "{line}").expect("write session line");
        }
    }

    fn write_nested_lines(path: &Path, lines: &[&str]) {
        fs::create_dir_all(path.parent().expect("session parent")).expect("create session parent");
        write_lines(path, lines);
    }

    fn session_header(id: &str, parent: Option<&Path>) -> String {
        let mut header = json!({
            "type": "session",
            "version": 3,
            "id": id,
            "timestamp": "2023-11-14T22:13:20Z",
            "cwd": "/work",
        });
        if let Some(parent) = parent {
            header["parentSession"] = Value::from(parent.to_string_lossy());
        }
        header.to_string()
    }

    fn run_session(stem: &Path, run: &str) -> PathBuf {
        stem.join(run).join("run-0").join("session.jsonl")
    }

    fn projection_line(
        id: &str,
        timestamp: &str,
        tool_name: &str,
        details: Value,
        input: u32,
    ) -> String {
        json!({
            "type": "message",
            "id": id,
            "parentId": null,
            "timestamp": timestamp,
            "message": {
                "role": "toolResult",
                "toolCallId": format!("call-{id}"),
                "toolName": tool_name,
                "content": [{"type": "text", "text": "done"}],
                "details": details,
                "usage": {
                    "input": input,
                    "output": 2,
                    "cacheRead": 5,
                    "cacheWrite": 2,
                    "totalTokens": 999,
                    "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}
                }
            }
        })
        .to_string()
    }

    fn pi_rows_input_and_unknown(db: &Database) -> Result<(i64, i64, i64), AppError> {
        let conn = lock_conn!(db.conn);
        let totals = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(model = 'unknown'), 0)
             FROM proxy_request_logs WHERE data_source = 'pi_session'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(totals)
    }

    fn set_child_cutoff(db: &Database, seconds: i64) -> Result<(), AppError> {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT OR REPLACE INTO session_log_sync
             (file_path, last_modified, last_line_offset, last_synced_at)
             VALUES (?1, 0, 0, ?2)",
            rusqlite::params![PI.cutoff_key.expect("Pi cutoff key"), seconds],
        )?;
        Ok(())
    }

    fn assistant_line(id: &str, timestamp: &str, input: u32) -> String {
        format!(
            r#"{{"type":"message","id":"{id}","parentId":null,"timestamp":"{timestamp}","message":{{"role":"assistant","content":[{{"type":"text","text":"ok"}}],"provider":"fixture-provider","model":"fixture-model","responseId":"reused-response-id","timestamp":1700000000000,"usage":{{"input":{input},"output":2,"cacheRead":5,"cacheWrite":2,"totalTokens":999,"cost":{{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}},"stopReason":"stop"}}}}"#
        )
    }

    fn assistant_child(id: &str, parent: &str) -> String {
        assistant_line(id, "2023-11-14T22:13:21Z", 10)
            .replace(r#""parentId":null"#, &format!(r#""parentId":"{parent}""#))
    }

    fn assert_reasoning_effort(
        db: &Database,
        line: &str,
        expected: Option<&str>,
    ) -> Result<(), AppError> {
        let entry: Value = serde_json::from_str(line).unwrap();
        let record = parse_usage_record(&PI, &entry, "session", None, 0).unwrap();
        let detail = db.get_request_detail(&record.request_id)?.unwrap();
        assert_eq!(detail.reasoning_effort.as_deref(), expected);
        Ok(())
    }

    #[test]
    fn reasoning_effort_follows_parent_branches_across_incremental_sync() -> Result<(), AppError> {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "reasoning-branches");
        let first = assistant_child("first", "high");
        let second = assistant_child("second", "low");
        let branch = assistant_child("branch", "first");
        let disabled = assistant_child("disabled", "off");
        let unknown = assistant_child("unknown", "missing");
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"reasoning"}"#,
                r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
                &first,
                r#"{"type":"thinking_level_change","id":"low","parentId":"first","thinkingLevel":"low"}"#,
                &second,
            ],
        );
        let db = Database::memory()?;
        let initial = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(initial.errors.is_empty(), "{:?}", initial.errors);
        assert_eq!(initial.imported, 2);
        assert_reasoning_effort(&db, &first, Some("high"))?;
        assert_reasoning_effort(&db, &second, Some("low"))?;

        // Only the database cursor carries state across passes; the appended
        // branch points back before the last level change in the original file.
        {
            let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(writer, "{branch}").unwrap();
            let disable = r#"{"type":"thinking_level_change","id":"off","parentId":"branch","thinkingLevel":"off"}"#;
            writeln!(writer, "{disable}").unwrap();
            writeln!(writer, "{disabled}").unwrap();
            writeln!(writer, "{unknown}").unwrap();
        }
        let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(appended.errors.is_empty(), "{:?}", appended.errors);
        assert_eq!((appended.imported, appended.skipped), (3, 0));
        assert_reasoning_effort(&db, &branch, Some("high"))?;
        assert_reasoning_effort(&db, &disabled, Some("off"))?;
        assert_reasoning_effort(&db, &unknown, None)?;
        let serialized: String = lock_conn!(db.conn).query_row(
            "SELECT parser_state FROM session_log_sync WHERE file_path = ?1",
            [path.to_string_lossy().as_ref()],
            |row| row.get(0),
        )?;
        let context: PiReasoningCache = serde_json::from_str(&serialized).unwrap();
        assert!(!context.recent_levels.iter().any(|(id, _)| id == "unknown"));
        Ok(())
    }

    #[test]
    fn reasoning_cache_stays_bounded_and_recovers_old_branches_without_reimport(
    ) -> Result<(), AppError> {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "bounded-reasoning");
        let first = assistant_child("first", "high");
        let tail_id = format!("node-{}", MAX_REASONING_CACHE_ENTRIES * 16 - 1);
        let last = assistant_child("last", &tail_id);
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"bounded-reasoning"}"#,
                r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
                &first,
                r#"{"type":"message","id":"unknown","parentId":null,"message":{"role":"user"}}"#,
                r#"{"type":"thinking_level_change","id":"low","parentId":"first","thinkingLevel":"low"}"#,
            ],
        );
        {
            let mut writer =
                std::io::BufWriter::new(fs::OpenOptions::new().append(true).open(&path).unwrap());
            let mut parent = "low".to_string();
            for index in 0..MAX_REASONING_CACHE_ENTRIES * 16 {
                let id = format!("node-{index}");
                writeln!(
                    writer,
                    "{}",
                    serde_json::json!({
                        "type": "message", "id": id, "parentId": parent,
                        "message": {"role": "user", "content": "continue"}
                    })
                )
                .unwrap();
                parent = id;
            }
            writeln!(writer, "{last}").unwrap();
            writer.flush().unwrap();
        }
        let db = Database::memory()?;
        let initial = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(initial.errors.is_empty(), "{:?}", initial.errors);
        assert_eq!(initial.imported, 2);
        assert_reasoning_effort(&db, &first, Some("high"))?;
        assert_reasoning_effort(&db, &last, Some("low"))?;

        let read_cache = || -> Result<String, AppError> {
            Ok(lock_conn!(db.conn).query_row(
                "SELECT parser_state FROM session_log_sync WHERE file_path = ?1",
                [path.to_string_lossy().as_ref()],
                |row| row.get(0),
            )?)
        };
        let serialized = read_cache()?;
        let cache: PiReasoningCache = serde_json::from_str(&serialized).unwrap();
        assert_eq!(cache.recent_levels.len(), MAX_REASONING_CACHE_ENTRIES);
        assert!(cache.history_omitted);
        assert!(!cache.recent_levels.iter().any(|(id, _)| id == "first"));
        assert!(serialized.len() < 16_384, "{} bytes", serialized.len());

        // Normal continuation still starts after the durable cursor.
        let continued = assistant_child("continued", "last");
        {
            let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(writer, "{continued}").unwrap();
        }
        let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(appended.errors.is_empty(), "{:?}", appended.errors);
        assert_eq!((appended.imported, appended.skipped), (1, 0));
        assert_reasoning_effort(&db, &continued, Some("low"))?;

        // Replaying only context must not backfill or modify old detail rows.
        lock_conn!(db.conn).execute(
            "UPDATE proxy_request_logs SET reasoning_effort = NULL, total_cost_usd = '0.42'",
            [],
        )?;
        let cached = assistant_child("cached-before-miss", "continued");
        let branch = assistant_child("old-branch", "first");
        let unknown = assistant_child("unknown-branch", "unknown");
        let missing = assistant_child("missing-branch", "missing");
        let another = assistant_child("another-old-branch", "node-0");
        {
            let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
            for line in [&cached, &branch, &unknown, &missing, &another] {
                writeln!(writer, "{line}").unwrap();
            }
        }
        let branched = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(branched.errors.is_empty(), "{:?}", branched.errors);
        assert_eq!((branched.imported, branched.skipped), (5, 0));
        assert_reasoning_effort(&db, &cached, Some("low"))?;
        assert_reasoning_effort(&db, &branch, Some("high"))?;
        assert_reasoning_effort(&db, &unknown, None)?;
        assert_reasoning_effort(&db, &missing, None)?;
        assert_reasoning_effort(&db, &another, Some("low"))?;
        let unchanged: i64 = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs
             WHERE reasoning_effort IS NULL AND total_cost_usd = '0.42'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(unchanged, 3);
        assert!(read_cache()?.len() < 16_384);

        // Old parents remain resolvable even after all their usage is rolled up.
        assert_eq!(db.rollup_and_prune(30)?, 8);
        let after_prune = assistant_child("after-prune", "first");
        {
            let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(writer, "{after_prune}").unwrap();
        }
        let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(appended.errors.is_empty(), "{:?}", appended.errors);
        assert_eq!((appended.imported, appended.skipped), (1, 0));
        assert_reasoning_effort(&db, &after_prune, Some("high"))?;
        let count: i64 = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 1);
        let cache_before = read_cache()?;
        let unchanged = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!((unchanged.imported, unchanged.skipped), (0, 0));
        assert_eq!(read_cache()?, cache_before);
        Ok(())
    }

    #[test]
    fn reasoning_cache_preserves_unknown_tails_and_compacts_legacy_checkpoints(
    ) -> Result<(), AppError> {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "legacy-checkpoint");
        let first = assistant_child("first", "high");
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"legacy-checkpoint"}"#,
                r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
                &first,
            ],
        );
        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        let mut legacy_levels = serde_json::Map::new();
        legacy_levels.insert("first".into(), Value::from("high"));
        legacy_levels.insert("unknown".into(), Value::Null);
        for index in 0..MAX_REASONING_CACHE_ENTRIES * 4 {
            legacy_levels.insert(format!("old-{index}"), Value::from("low"));
        }
        lock_conn!(db.conn).execute(
            "UPDATE session_log_sync SET parser_state = ?1",
            [serde_json::json!({
                "levels_by_entry": legacy_levels, "legacy_level": "high"
            })
            .to_string()],
        )?;
        let branch = assistant_child("branch", "first");
        let unknown = assistant_child("unknown-tail", "missing");
        {
            let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(writer, "{branch}").unwrap();
            writeln!(writer, "{unknown}").unwrap();
        }
        let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(appended.errors.is_empty(), "{:?}", appended.errors);
        assert_eq!((appended.imported, appended.skipped), (2, 0));
        assert_reasoning_effort(&db, &branch, Some("high"))?;
        assert_reasoning_effort(&db, &unknown, None)?;
        let serialized: String = lock_conn!(db.conn).query_row(
            "SELECT parser_state FROM session_log_sync",
            [],
            |row| row.get(0),
        )?;
        let context = PiReasoningContext::from_json(&serialized).unwrap();
        assert!(context.cache.history_omitted);
        assert!(context.cache.recent_levels.len() <= MAX_REASONING_CACHE_ENTRIES);
        assert!(!context.levels_by_entry.contains_key("unknown"));
        assert!(!context.levels_by_entry.contains_key("unknown-tail"));
        let continued = assistant_child("continued", "unknown-tail");
        let entry: Value = serde_json::from_str(&continued).unwrap();
        // Unknown linear tails are known absences, not cache misses.
        assert!(!context.needs_history(&entry, 3));
        {
            let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(writer, "{continued}").unwrap();
        }
        let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(appended.errors.is_empty(), "{:?}", appended.errors);
        assert_eq!((appended.imported, appended.skipped), (1, 0));
        assert_reasoning_effort(&db, &continued, None)?;
        Ok(())
    }

    #[test]
    fn reasoning_effort_supports_legacy_sessions_and_resets_after_rewrite() -> Result<(), AppError>
    {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "legacy-reasoning");
        let header = r#"{"type":"session","version":1,"id":"legacy-reasoning"}"#;
        let first = assistant_line("first", "2023-11-14T22:13:21Z", 1)
            .replace(r#""id":"first","parentId":null,"#, "");
        let second = assistant_line("second", "2023-11-14T22:13:22Z", 2)
            .replace(r#""id":"second","parentId":null,"#, "");
        write_lines(
            &path,
            &[
                header,
                r#"{"type":"thinking_level_change","thinkingLevel":"xhigh"}"#,
                &first,
            ],
        );
        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        {
            let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(writer, "{second}").unwrap();
        }
        let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!((appended.imported, appended.skipped), (1, 0));
        assert_reasoning_effort(&db, &first, Some("xhigh"))?;
        assert_reasoning_effort(&db, &second, Some("xhigh"))?;

        let replacement = assistant_line("replacement", "2023-11-14T22:13:23Z", 3);
        write_lines(&path, &[header, &replacement]);
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        assert_reasoning_effort(&db, &replacement, None)?;
        Ok(())
    }

    #[test]
    fn reasoning_effort_backfills_old_cursors_without_reimporting_usage() -> Result<(), AppError> {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "reasoning-backfill");
        let first = assistant_child("first", "high");
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"reasoning-backfill"}"#,
                r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
                &first,
            ],
        );
        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        {
            let conn = lock_conn!(db.conn);
            conn.execute("UPDATE proxy_request_logs SET reasoning_effort = NULL", [])?;
            conn.execute("UPDATE session_log_sync SET parser_state = NULL", [])?;
        }
        crate::usage_events::take_test_notify_count();
        let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!((result.imported, result.skipped), (0, 1));
        assert_eq!(crate::usage_events::take_test_notify_count(), 1);
        assert_reasoning_effort(&db, &first, Some("high"))?;
        let logs =
            db.get_request_logs(&crate::services::usage_stats::LogFilters::default(), 0, 20)?;
        assert_eq!(logs.total, 1);
        assert_eq!(logs.data[0].input_tokens, 10);
        assert_eq!(logs.data[0].reasoning_effort.as_deref(), Some("high"));
        let unchanged = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!((unchanged.imported, unchanged.skipped), (0, 0));
        assert_eq!(crate::usage_events::take_test_notify_count(), 0);

        // A metadata rescan must not recreate already rolled-up usage.
        assert_eq!(db.rollup_and_prune(30)?, 1);
        lock_conn!(db.conn).execute("UPDATE session_log_sync SET parser_state = NULL", [])?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            0
        );
        let conn = lock_conn!(db.conn);
        let totals: (i64, i64) = conn.query_row(
            "SELECT (SELECT COUNT(*) FROM proxy_request_logs), (SELECT SUM(request_count) FROM usage_daily_rollups)",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(totals, (0, 1));
        Ok(())
    }

    #[test]
    fn legacy_cursor_backfill_keeps_projections_of_removed_children_uncounted(
    ) -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let agent_dir = temp.path().join("agent");
        let _agent = crate::pi_config::test_support::TestAgentDir::at(&agent_dir);
        let parent = session_path(&agent_dir.join("sessions").join("project"), "parent");
        let child = run_session(&parent.with_extension(""), "run-a");
        let parent_call = assistant_line("p1", "2023-11-14T22:13:21Z", 100)
            .replace(r#""parentId":null"#, r#""parentId":"level""#);
        write_nested_lines(
            &parent,
            &[
                &session_header("session-parent", None),
                r#"{"type":"thinking_level_change","id":"level","parentId":null,"thinkingLevel":"high"}"#,
                &parent_call,
                &projection_line(
                    "t-a",
                    "2023-11-14T22:13:40Z",
                    "subagent",
                    json!({"results": [{"sessionFile": child.to_string_lossy()}]}),
                    10,
                ),
            ],
        );
        write_nested_lines(
            &child,
            &[
                &session_header("session-a", Some(&parent)),
                &assistant_line("a1", "2023-11-14T22:13:25Z", 10),
            ],
        );
        let db = Database::memory()?;
        set_child_cutoff(&db, 1_700_000_000)?;
        let first = sync_pi_usage(&db)?;
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert_eq!(pi_rows_input_and_unknown(&db)?, (2, 110, 0));

        // Cursors saved before thinking levels were recorded; the child run
        // was cleaned up afterwards. The projection that the child's own rows
        // already account for must stay out of the upgrade backfill.
        {
            let conn = lock_conn!(db.conn);
            conn.execute("UPDATE proxy_request_logs SET reasoning_effort = NULL", [])?;
            conn.execute("UPDATE session_log_sync SET parser_state = NULL", [])?;
        }
        fs::remove_file(&child).unwrap();
        let upgraded = sync_pi_usage(&db)?;
        assert!(upgraded.errors.is_empty(), "{:?}", upgraded.errors);
        assert_eq!(upgraded.imported, 0);
        assert_eq!(pi_rows_input_and_unknown(&db)?, (2, 110, 0));
        assert_reasoning_effort(&db, &parent_call, Some("high"))?;
        assert!(crate::services::session_usage::load_sync_cursors(&db)?
            [parent.to_string_lossy().as_ref()]
        .parser_state
        .is_some());
        Ok(())
    }

    fn set_modified(path: &Path, modified: std::time::SystemTime) {
        File::options()
            .write(true)
            .open(path)
            .expect("open session for timestamp restore")
            .set_times(FileTimes::new().set_modified(modified))
            .expect("restore session timestamp");
    }

    fn subagent_entry(mode: &str, results: Value) -> Value {
        serde_json::json!({
            "type": "message", "id": "subagent-result",
            "timestamp": "2023-11-14T22:14:20Z",
            "message": {
                "role": "toolResult", "toolName": "subagent", "toolCallId": "call-1",
                "details": {"mode": mode, "results": results}, "content": [],
            },
        })
    }

    #[test]
    fn official_subagent_modes_import_requests_once_with_original_semantics() -> Result<(), AppError>
    {
        for mode in ["single", "parallel", "chain"] {
            let temp = tempfile::tempdir().unwrap();
            let path = session_path(temp.path(), mode);
            let child = serde_json::json!({
                "role": "assistant", "provider": "child-provider", "model": "child-model",
                "timestamp": 1700000001000i64, "stopReason": "stop",
                "usage": {"input": 10, "output": 2, "cacheRead": 30, "cacheWrite": 4,
                    "cost": {"input": 0.01, "output": 0.02, "cacheRead": 0.003, "cacheWrite": 0.004, "total": 0.037}},
            });
            let entry = subagent_entry(
                mode,
                serde_json::json!([
                    {"messages": [child.clone(), {"role": "toolResult", "usage": {"input": 999}}, child],
                     "usage": {"input": 20, "output": 4, "cacheRead": 60, "cacheWrite": 8, "cost": 0.074}},
                    {"messages": [], "usage": {"input": 0, "output": 0, "cost": 0}},
                ]),
            );
            let header = r#"{"type":"session","version":3,"id":"subagent-session"}"#;
            let main = assistant_line("main", "2023-11-14T22:13:20Z", 1);
            write_lines(&path, &[header, &main, &entry.to_string()]);
            let db = Database::memory()?;
            let first = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
            assert!(first.errors.is_empty(), "{:?}", first.errors);
            assert_eq!(first.imported, 3);
            let repeated = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
            assert_eq!((repeated.imported, repeated.skipped), (0, 0));
            // Copies and rewrites must not import either child again, even
            // though the two genuine requests have identical usage/timestamps.
            let copy = session_path(temp.path(), "copy");
            fs::copy(&path, &copy).unwrap();
            assert_eq!(sync_pi_files(&db, &PI, &[copy]).imported, 0);
            write_lines(&path, &[header, &main, &entry.to_string(), ""]);
            assert_eq!(sync_pi_files(&db, &PI, &[path]).imported, 0);
            let conn = lock_conn!(db.conn);
            let mut stmt = conn.prepare(
                "SELECT input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, session_id FROM proxy_request_logs
                 WHERE provider_id = 'child-provider' AND model = 'child-model'",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, u32>(0)?,
                        row.get::<_, u32>(1)?,
                        row.get::<_, u32>(2)?,
                        row.get::<_, u32>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(rows.len(), 2);
            for row in rows {
                assert_eq!(
                    row,
                    (10, 2, 30, 4, "0.037".into(), 0, "subagent-session".into())
                );
            }
        }
        Ok(())
    }

    #[test]
    fn old_cursor_backfills_summary_only_results_and_preserves_scalar_cost() -> Result<(), AppError>
    {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "backfill");
        // The main request has another 9 output/cache tokens.
        let main = assistant_line("main", "2023-11-14T22:13:20Z", 82_961);
        // Synthetic totals exercise backfill; they do not reconstruct the
        // original report's 35 requests.
        let entry = subagent_entry(
            "parallel",
            serde_json::json!([
                {"model": "scout-model", "usage": {"input": 76186, "cost": 0.01}},
                {"model": "planner-model", "usage": {"cacheRead": 280247, "cost": 0.02}},
                {"model": "worker-model", "usage": {"output": 65676, "cost": 0.03}},
            ]),
        );
        write_lines(
            &path,
            &[
                r#"{"type":"session","id":"backfill"}"#,
                &main,
                &entry.to_string(),
            ],
        );
        let db = Database::memory()?;
        let metadata = fs::metadata(&path).unwrap();
        let revision = pi_file_revision(&PI, &path, &metadata, metadata_modified_nanos(&metadata))?;
        {
            let conn = lock_conn!(db.conn);
            let record = parse_usage_record(
                &PI,
                &serde_json::from_str(&main).unwrap(),
                "backfill",
                None,
                0,
            )
            .unwrap();
            assert!(matches!(
                insert_pi_record(&conn, &PI, &record)?,
                PiRecordOutcome::Inserted
            ));
            let old_revision = (revision.encoded(&PI) as u64 & ((1 << REVISION_MARKER_SHIFT) - 1))
                | (0b101 << REVISION_MARKER_SHIFT);
            update_pi_sync_state_on_conn(
                &conn,
                &PI,
                &path.to_string_lossy(),
                revision,
                &ParsedPiFile {
                    records: Vec::new(),
                    backfill: Vec::new(),
                    last_complete_line: 3,
                    incomplete_tail: false,
                    reasoning_cache: PiReasoningCache::default(),
                },
            )?;
            conn.execute(
                "UPDATE session_log_sync SET last_synced_at = ?1 WHERE file_path = ?2",
                rusqlite::params![old_revision as i64, path.to_string_lossy()],
            )?;
        }
        let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!((result.imported, result.skipped), (3, 1));
        let repeated = sync_pi_files(&db, &PI, &[path]);
        assert_eq!((repeated.imported, repeated.skipped), (0, 0));
        let conn = lock_conn!(db.conn);
        let total: i64 = conn.query_row(
            "SELECT SUM(input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens)
             FROM proxy_request_logs",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(total, 505_079);
        let cost: String = conn.query_row(
            "SELECT total_cost_usd FROM proxy_request_logs WHERE model = 'planner-model'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(cost, "0.02");
        Ok(())
    }

    #[test]
    fn top_level_subagent_usage_survives_upgrade_and_rewrite_without_double_counting(
    ) -> Result<(), AppError> {
        for mode in ["single", "parallel", "chain"] {
            let temp = tempfile::tempdir().unwrap();
            let path = session_path(temp.path(), mode);
            let header = r#"{"type":"session","id":"existing-subagent"}"#;
            let mut entry = subagent_entry(
                mode,
                serde_json::json!([
                    {"model": "child-model", "usage": {"input": 600, "output": 60, "cost": 0.3}},
                    {"model": "child-model", "usage": {"input": 400, "output": 40, "cost": 0.2}},
                ]),
            );
            entry["message"]["usage"] = serde_json::json!({
                "input": 1000, "output": 100, "cost": {"total": 0.5},
            });
            write_lines(&path, &[header, &entry.to_string()]);
            let db = Database::memory()?;
            let metadata = fs::metadata(&path).unwrap();
            let revision =
                pi_file_revision(&PI, &path, &metadata, metadata_modified_nanos(&metadata))?;
            // Seed the exact record and cursor produced by the old importer.
            {
                let conn = lock_conn!(db.conn);
                let record = parse_usage_record(&PI, &entry, "existing-subagent", None, 0).unwrap();
                assert!(matches!(
                    insert_pi_record(&conn, &PI, &record)?,
                    PiRecordOutcome::Inserted
                ));
                update_pi_sync_state_on_conn(
                    &conn,
                    &PI,
                    &path.to_string_lossy(),
                    revision,
                    &ParsedPiFile {
                        records: Vec::new(),
                        backfill: Vec::new(),
                        last_complete_line: 2,
                        incomplete_tail: false,
                        reasoning_cache: PiReasoningCache::default(),
                    },
                )?;
                let old_revision = (revision.encoded(&PI) as u64
                    & ((1 << REVISION_MARKER_SHIFT) - 1))
                    | (0b110 << REVISION_MARKER_SHIFT);
                conn.execute(
                    "UPDATE session_log_sync SET last_synced_at = ?1 WHERE file_path = ?2",
                    rusqlite::params![old_revision as i64, path.to_string_lossy()],
                )?;
            }
            for rewrite in [false, true] {
                if rewrite {
                    write_lines(&path, &[&format!("{header} "), &entry.to_string()]);
                }
                let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
                assert!(result.errors.is_empty(), "{:?}", result.errors);
                assert_eq!((result.imported, result.skipped), (0, 1));
                let conn = lock_conn!(db.conn);
                let totals: (i64, i64, f64) = conn.query_row(
                    "SELECT COUNT(*),
                        SUM(input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens),
                        SUM(CAST(total_cost_usd AS REAL)) FROM proxy_request_logs",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
                assert_eq!(totals, (1, 1100, 0.5));
            }
            let repeated = sync_pi_files(&db, &PI, &[path]);
            assert!(repeated.errors.is_empty(), "{:?}", repeated.errors);
            assert_eq!((repeated.imported, repeated.skipped), (0, 0));
        }
        Ok(())
    }

    #[test]
    fn ignores_unrelated_details_and_keeps_failed_child_usage() {
        let mut entry = subagent_entry(
            "single",
            serde_json::json!([
                {"messages": [{"role": "assistant", "stopReason": "aborted",
                    "usage": {"input": 3}, "errorMessage": "cancelled"}],
                 "usage": {"input": 3}},
            ]),
        );
        let records = parse_subagent_records(&PI, &entry, "session", None, 0).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status_code, 499);
        assert_eq!(records[0].input_tokens, 3);
        entry["message"]["toolName"] = serde_json::json!("other-plugin");
        assert!(parse_subagent_records(&PI, &entry, "session", None, 0).is_none());
        entry["message"]["toolName"] = serde_json::json!("subagent");
        entry["message"]["details"]["mode"] = serde_json::json!("unknown");
        assert!(parse_subagent_records(&PI, &entry, "session", None, 0).is_none());
    }

    #[test]
    fn pi_subagents_details_with_child_sessions_are_counted_once() -> Result<(), AppError> {
        // pi-subagents reuses the official `subagent` tool name and a similar
        // details shape, but links child session files. Whether or not the
        // projection carries top-level usage, the children are the only count.
        for with_projection_usage in [true, false] {
            let temp = tempfile::tempdir().unwrap();
            let parent = session_path(temp.path(), "parent");
            let child = run_session(&parent.with_extension(""), "run-a");
            let child_message = json!({
                "role": "assistant", "provider": "fixture-provider", "model": "fixture-model",
                "timestamp": 1700000001000i64, "stopReason": "stop",
                "usage": {"input": 10, "output": 2, "cacheRead": 5, "cacheWrite": 2,
                    "cost": {"total": 0}},
            });
            let mut entry = subagent_entry(
                "single",
                json!([{
                    "sessionFile": child.to_string_lossy(),
                    "messages": [child_message],
                    "usage": {"input": 10, "output": 2, "cacheRead": 5, "cacheWrite": 2, "cost": 0},
                }]),
            );
            entry["timestamp"] = json!("2023-11-14T22:13:40Z");
            if with_projection_usage {
                entry["message"]["usage"] = json!({
                    "input": 10, "output": 2, "cacheRead": 5, "cacheWrite": 2,
                    "cost": {"total": 0},
                });
            }
            write_nested_lines(
                &parent,
                &[&session_header("session-parent", None), &entry.to_string()],
            );
            write_nested_lines(
                &child,
                &[
                    &session_header("session-a", Some(&parent)),
                    &assistant_line("a1", "2023-11-14T22:13:25Z", 10),
                ],
            );

            let db = Database::memory()?;
            set_child_cutoff(&db, 1_700_000_000)?;
            let files = [parent.clone(), child.clone()];
            let result = sync_pi_files(&db, &PI, &files);
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert_eq!(pi_rows_input_and_unknown(&db)?, (1, 10, 0));
            let again = sync_pi_files(&db, &PI, &files);
            assert_eq!(again.imported, 0);
            assert!(parse_subagent_records(&PI, &entry, "session-parent", None, 0).is_none());
        }
        Ok(())
    }

    #[test]
    fn oh_my_pi_ignores_official_subagent_details_and_keeps_its_cursors() -> Result<(), AppError> {
        use crate::services::session_usage_omp::OMP;
        let child = json!({
            "role": "assistant", "provider": "child-provider", "model": "child-model",
            "usage": {"input": 10, "output": 2},
        });
        let entry = subagent_entry(
            "single",
            json!([{"messages": [child], "usage": {"input": 10}}]),
        );
        assert!(parse_subagent_records(&OMP, &entry, "session", None, 0).is_none());

        for marker in [0b101u64, 0b110] {
            let temp = tempfile::tempdir().unwrap();
            let path = session_path(temp.path(), "omp-cursor");
            let header = r#"{"type":"session","version":3,"id":"omp-cursor"}"#;
            let main = assistant_line("main", "2023-11-14T22:13:30Z", 1);
            write_lines(&path, &[header, &main, &entry.to_string()]);
            let db = Database::memory()?;
            let first = sync_pi_files(&db, &OMP, std::slice::from_ref(&path));
            assert!(first.errors.is_empty(), "{:?}", first.errors);
            assert_eq!(first.imported, 1);
            let cursors = crate::services::session_usage::load_sync_cursors(&db)?;
            let cursor = &cursors[path.to_string_lossy().as_ref()];
            assert_eq!(
                cursor.last_synced_at as u64 >> REVISION_MARKER_SHIFT,
                LEGACY_REVISION_MARKER
            );
            let revision = (cursor.last_synced_at as u64 & ((1 << REVISION_MARKER_SHIFT) - 1))
                | (marker << REVISION_MARKER_SHIFT);
            lock_conn!(db.conn).execute(
                "UPDATE session_log_sync SET last_synced_at = ?1 WHERE file_path = ?2",
                rusqlite::params![revision as i64, path.to_string_lossy()],
            )?;
            // Oh My Pi's existing cursors stay valid: no rescan, no import.
            let unchanged = sync_pi_files(&db, &OMP, std::slice::from_ref(&path));
            assert!(unchanged.errors.is_empty());
            assert_eq!((unchanged.imported, unchanged.skipped), (0, 0));
        }
        Ok(())
    }

    #[test]
    fn dedup_lookups_use_complete_identity_indexes() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        for (sql, expected) in [
            (PI_REQUEST_DEDUP_SQL, "(data_source=? AND request_id=?)"),
            (PI_SEMANTIC_DEDUP_SQL, "(data_source=? AND semantic_id=?)"),
            (
                PI_LEGACY_SEMANTIC_DEDUP_SQL,
                "(data_source=? AND semantic_id=? AND has_entry_id=?)",
            ),
        ] {
            let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let plan = statement
                .query_map(rusqlite::params![PI.data_source, "identity"], |row| {
                    row.get::<_, String>(3)
                })?
                .collect::<Result<Vec<_>, _>>()?;
            assert!(
                plan.iter().any(|step| step.contains(expected)),
                "lookup does not constrain the complete identity {expected}: {plan:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn reasoning_effort_backfills_legacy_identity_after_pi_migration() -> Result<(), AppError> {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "migrated-reasoning");
        let migrated = assistant_child("generated", "high");
        let legacy = migrated.replace(r#""id":"generated","parentId":"high","#, "");
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":1,"id":"migrated-reasoning"}"#,
                r#"{"type":"thinking_level_change","thinkingLevel":"high"}"#,
                &legacy,
            ],
        );
        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        {
            let conn = lock_conn!(db.conn);
            conn.execute("UPDATE proxy_request_logs SET reasoning_effort = NULL", [])?;
            conn.execute("UPDATE session_log_sync SET parser_state = NULL", [])?;
        }
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"migrated-reasoning"}"#,
                r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
                &migrated,
            ],
        );
        let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!((result.imported, result.skipped), (0, 1));
        assert_reasoning_effort(&db, &legacy, Some("high"))?;
        Ok(())
    }

    #[test]
    fn reasoning_effort_recovers_an_incomplete_level_change() -> Result<(), AppError> {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "partial-reasoning");
        let first = assistant_child("first", "high");
        let second = assistant_child("second", "low");
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"partial-reasoning"}"#,
                r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
                &first,
            ],
        );
        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        {
            let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
            let partial = r#"{"type":"thinking_level_change","id":"low","parentId":"first","thinkingLevel":"lo"#;
            write!(writer, "{partial}").unwrap();
        }
        let incomplete = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(incomplete.errors.is_empty(), "{:?}", incomplete.errors);
        assert_eq!((incomplete.imported, incomplete.deferred_files), (0, 1));
        {
            let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
            writer.write_all(b"w\"}\n").unwrap();
            writeln!(writer, "{second}").unwrap();
        }
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        assert_reasoning_effort(&db, &first, Some("high"))?;
        assert_reasoning_effort(&db, &second, Some("low"))?;
        Ok(())
    }

    #[test]
    fn imports_all_pi_usage_carriers_with_source_semantics() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "all-carriers");
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"session-a","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
                r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
                r#"{"type":"message","id":"user","parentId":"high","timestamp":"2023-11-14T22:13:20Z","message":{"role":"user","content":"question"}}"#,
                r#"{"type":"message","id":"assistant","parentId":"user","timestamp":"2023-11-14T22:13:21Z","message":{"role":"assistant","content":[{"type":"text","text":"answer"}],"provider":"custom-pi","model":"requested-model","responseModel":"actual-model","responseId":"response-1","timestamp":1700000000000,"usage":{"input":10,"output":7,"cacheRead":5,"cacheWrite":2,"reasoning":3,"totalTokens":23,"cost":{"input":0.00001,"output":0.000014,"cacheRead":5E-7,"cacheWrite":0.000001,"total":0.0000255}},"stopReason":"stop"}}"#,
                r#"{"type":"message","id":"tool","parentId":"assistant","timestamp":"2023-11-14T22:13:22Z","message":{"role":"toolResult","toolCallId":"tool-1","toolName":"nested","content":[],"usage":{"input":3,"output":4,"cacheRead":1,"cacheWrite":1,"totalTokens":9,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}}"#,
                r#"{"type":"compaction","id":"compact","parentId":"tool","timestamp":"2023-11-14T22:13:23Z","summary":"summary","usage":{"input":11,"output":12,"cacheRead":2,"cacheWrite":3,"totalTokens":28,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"details":{"retainedTail":[{"type":"message","message":{"role":"assistant","usage":{"input":999,"output":999,"cacheRead":999,"cacheWrite":999}}}]}}"#,
                r#"{"type":"branch_summary","id":"branch","parentId":"compact","timestamp":"2023-11-14T22:13:24Z","summary":"branch summary","usage":{"input":13,"output":14,"cacheRead":4,"cacheWrite":5,"totalTokens":36,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}"#,
                r#"{"type":"message","id":"empty-error","parentId":"branch","timestamp":"2023-11-14T22:13:25Z","message":{"role":"assistant","provider":"custom-pi","model":"actual-model","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"stopReason":"error"}}"#,
            ],
        );

        let db = Database::memory()?;
        let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!(result.imported, 5);
        assert!(result.errors.is_empty());

        {
            let conn = lock_conn!(db.conn);
            let totals: (i64, i64, i64, i64, i64) = conn.query_row(
                "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens),
                        SUM(cache_read_tokens), SUM(cache_creation_tokens)
                 FROM proxy_request_logs WHERE data_source = 'pi_session'",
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
            )?;
            assert_eq!(totals, (5, 37, 37, 12, 11));

            let assistant: (String, String, String, String, i64, i64, String) = conn.query_row(
                "SELECT provider_id, model, request_model, pricing_model, created_at,
                        input_token_semantics, total_cost_usd
                 FROM proxy_request_logs
                 WHERE provider_id = 'custom-pi' AND status_code = 200",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )?;
            assert_eq!(assistant.0, "custom-pi");
            assert_eq!(assistant.1, "actual-model");
            assert_eq!(assistant.2, "requested-model");
            assert_eq!(assistant.3, "actual-model");
            assert_eq!(assistant.4, 1_700_000_001);
            assert_eq!(assistant.5, INPUT_TOKEN_SEMANTICS_FRESH);
            assert_eq!(
                Decimal::from_str(&assistant.6).expect("reported total"),
                Decimal::from_str("0.0000255").expect("expected total")
            );

            let empty_failure: (i64, i64, String) = conn.query_row(
                "SELECT status_code, input_tokens, error_message
                 FROM proxy_request_logs
                 WHERE provider_id = 'custom-pi' AND status_code = 500",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            assert_eq!(empty_failure, (500, 0, "Pi request failed".to_string()));
        }

        let providers = db.get_provider_stats(None, None, Some("pi"), None, None)?;
        assert!(providers.iter().any(|provider| {
            provider.provider_id == PI.provider_placeholder
                && provider.provider_name == "Pi (Session)"
        }));
        let logs =
            db.get_request_logs(&crate::services::usage_stats::LogFilters::default(), 0, 20)?;
        for log in logs.data {
            let expected = (log.provider_id == "custom-pi").then_some("high");
            assert_eq!(log.reasoning_effort.as_deref(), expected);
        }
        Ok(())
    }

    #[test]
    fn imports_usage_entries_outside_the_conversation() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "usage-entries");
        write_lines(
            &path,
            &[
                &session_header("session-usage", None),
                r#"{"type":"usage","id":"warm","parentId":null,"timestamp":"2023-11-14T22:13:21Z","kind":"cache_warm","provider":"anthropic","model":"claude-opus-5-5","usage":{"input":0,"output":1,"cacheRead":50000,"cacheWrite":0,"totalTokens":50001,"cost":{"input":0,"output":0,"cacheRead":0.025,"cacheWrite":0,"total":0.025}}}"#,
                r#"{"type":"usage","id":"ext","parentId":"warm","timestamp":"2023-11-14T22:13:22Z","kind":"subagent","provider":"fake","model":"mp","usage":{"input":10,"output":2,"cacheRead":100,"cacheWrite":0,"totalTokens":112,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"note":"n"}"#,
            ],
        );
        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            2
        );
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            0
        );
        let conn = lock_conn!(db.conn);
        let warm: (String, String, i64, i64) = conn.query_row(
            "SELECT provider_id, total_cost_usd, cache_read_tokens, status_code
             FROM proxy_request_logs WHERE model = 'claude-opus-5-5'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        assert_eq!((warm.0.as_str(), warm.2, warm.3), ("anthropic", 50000, 200));
        assert_eq!(Decimal::from_str(&warm.1).unwrap(), Decimal::new(25, 3));
        Ok(())
    }

    #[test]
    fn zero_reported_cost_uses_fresh_input_pricing() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "pricing");
        let assistant = assistant_line("priced", "2023-11-14T22:13:21Z", 10);
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"session-priced","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
                &assistant,
            ],
        );

        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing (
                    model_id, display_name, input_cost_per_million,
                    output_cost_per_million, cache_read_cost_per_million,
                    cache_creation_cost_per_million
                 ) VALUES ('fixture-model', 'Fixture', '1', '2', '0.1', '0.5')",
                [],
            )?;
        }
        let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!(result.imported, 1);

        let conn = lock_conn!(db.conn);
        let total: String = conn.query_row(
            "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'pi_session'",
            [],
            |row| row.get(0),
        )?;
        // Pi input is already fresh; cache buckets are priced in addition to
        // all 10 input tokens rather than subtracted from them.
        assert_eq!(
            Decimal::from_str(&total).expect("calculated total"),
            Decimal::from_str("0.0000155").expect("expected total")
        );
        Ok(())
    }

    #[test]
    fn distinct_ids_keep_identical_usage_events_separate() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "same-payload");
        let first = assistant_line("first", "2023-11-14T22:13:21Z", 1);
        let second = assistant_line("second", "2023-11-14T22:13:21Z", 1);
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"session-same","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
                &first,
                &second,
            ],
        );

        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            2
        );
        Ok(())
    }

    #[test]
    fn bounds_untrusted_provider_and_model_labels_at_utf8_boundaries() {
        let mut entry: Value =
            serde_json::from_str(&assistant_line("bounded", "2023-11-14T22:13:21Z", 1))
                .expect("assistant entry");
        let oversized = "界".repeat(MAX_USAGE_LABEL_BYTES);
        let message = entry
            .get_mut("message")
            .and_then(Value::as_object_mut)
            .expect("message object");
        message.insert("provider".to_string(), Value::String(oversized.clone()));
        message.insert("model".to_string(), Value::String(oversized.clone()));
        message.insert("responseModel".to_string(), Value::String(oversized));

        let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
        for label in [record.provider_id, record.model, record.request_model] {
            assert!(label.len() <= MAX_USAGE_LABEL_BYTES);
            assert!(std::str::from_utf8(label.as_bytes()).is_ok());
        }
    }

    #[test]
    fn rejects_timestamps_outside_sqlite_date_range() {
        let mut entry: Value =
            serde_json::from_str(&assistant_line("time", "2023-11-14T22:13:21Z", 1))
                .expect("assistant entry");
        entry["timestamp"] = Value::from(i64::MIN);
        entry["message"]["timestamp"] = Value::from(i64::MAX);

        let record = parse_usage_record(&PI, &entry, "session", Some(1_700_000_000), 0)
            .expect("usage record");
        assert_eq!(record.created_at, 1_700_000_000);
    }

    #[test]
    fn estimates_assistant_latency_from_its_own_timestamps() {
        let mut entry: Value =
            serde_json::from_str(&assistant_line("timed", "2023-11-14T22:13:22.250Z", 1))
                .expect("assistant entry");
        for start in [
            Value::from(1_700_000_000_000i64),
            Value::from(1_700_000_000i64),
            Value::from("2023-11-14T22:13:20Z"),
        ] {
            entry["message"]["timestamp"] = start;
            for end in [
                Value::from("2023-11-14T22:13:22.250Z"),
                Value::from(1_700_000_002_250i64),
            ] {
                entry["timestamp"] = end;
                let record =
                    parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
                assert_eq!(record.latency_ms, 2_250);
                assert_eq!(record.created_at, 1_700_000_002);
            }
        }
    }

    #[test]
    fn missing_or_implausible_timestamps_do_not_estimate_latency() {
        let mut entry: Value =
            serde_json::from_str(&assistant_line("untimed", "2023-11-14T22:13:22Z", 1))
                .expect("assistant entry");
        let start_ms = 1_700_000_000_000i64;
        for (start, end) in [
            (Value::Null, Value::from(start_ms + 2_000)),
            (Value::from(start_ms), Value::Null),
            (Value::from("invalid"), Value::from(start_ms + 2_000)),
            (Value::from(start_ms), Value::from("invalid")),
            (Value::from(start_ms), Value::from(start_ms)),
            (Value::from(start_ms), Value::from(start_ms - 1_000)),
            (Value::from(start_ms), Value::from(start_ms + 99)),
            (Value::from(start_ms), Value::from(start_ms + 3_600_001)),
            (Value::from(i64::MIN), Value::from(i64::MAX)),
        ] {
            entry["message"]["timestamp"] = start;
            entry["timestamp"] = end;
            // Header/mtime fallbacks are for created_at only, never latency.
            let record =
                parse_usage_record(&PI, &entry, "session", Some(1_700_000_000), 1_700_000_000)
                    .expect("usage record");
            assert_eq!(record.latency_ms, 0, "{entry}");
        }
    }

    #[test]
    fn non_assistant_usage_does_not_infer_request_timing() {
        let mut entry: Value =
            serde_json::from_str(&assistant_line("tool", "2023-11-14T22:13:22Z", 1))
                .expect("assistant entry");
        entry["message"]["role"] = Value::from("toolResult");
        let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("tool usage");
        assert_eq!(record.latency_ms, 0);

        entry["usage"] = entry["message"]["usage"].clone();
        for kind in ["compaction", "branch_summary"] {
            entry["type"] = Value::from(kind);
            let record =
                parse_usage_record(&PI, &entry, "session", None, 0).expect("summary usage");
            assert_eq!(record.latency_ms, 0);
        }
    }

    #[test]
    fn imports_timing_on_initial_and_incremental_sync_for_speed_stats() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "timing");
        let first = assistant_line("first", "2023-11-14T22:13:30Z", 1)
            .replace(r#""output":2"#, r#""output":900"#);
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"session-timing","timestamp":"2023-11-14T22:00:00Z","cwd":"/work"}"#,
                &first,
            ],
        );
        let db = Database::memory()?;
        let initial = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(initial.errors.is_empty());
        assert_eq!(initial.imported, 1);

        let second = assistant_line("second", "2023-11-14T22:14:20Z", 1)
            .replace("1700000000000", &1_700_000_040_000i64.to_string())
            .replace(r#""output":2"#, r#""output":600"#);
        {
            let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(file, "{second}").unwrap();
        }
        let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(appended.errors.is_empty());
        assert_eq!((appended.imported, appended.skipped), (1, 0));
        {
            let conn = lock_conn!(db.conn);
            let mut statement = conn.prepare(
                "SELECT latency_ms, first_token_ms FROM proxy_request_logs ORDER BY created_at",
            )?;
            let timings = statement
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(timings, vec![(10_000, None), (20_000, None)]);
        }
        let stats = db.get_provider_stats(None, None, Some(PI.app_type), None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].est_speed_output_tokens, 1_500);
        assert_eq!(stats[0].est_speed_duration_ms, 30_000);
        assert_eq!(stats[0].speed_output_tokens, 0);
        assert_eq!(stats[0].speed_generation_ms, 0);
        Ok(())
    }

    #[test]
    fn old_cursors_rescan_once_without_changing_existing_history() -> Result<(), AppError> {
        for marker in [0b101u64, 0b110] {
            let temp = tempfile::tempdir().unwrap();
            let path = session_path(temp.path(), "compatible-cursor");
            let header = r#"{"type":"session","version":3,"id":"compatible-cursor"}"#;
            let first = assistant_line("untimed", "2023-11-14T22:13:30Z", 1);
            let second = assistant_line("timed", "2023-11-14T22:13:40Z", 2);
            write_lines(&path, &[header, &first, &second]);
            let db = Database::memory()?;
            assert_eq!(
                sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
                2
            );
            lock_conn!(db.conn).execute(
                "UPDATE proxy_request_logs SET latency_ms = CASE input_tokens WHEN 1 THEN 0 ELSE 1234 END,
                    total_cost_usd = '0.42'",
                [],
            )?;
            let cursors = crate::services::session_usage::load_sync_cursors(&db)?;
            let cursor = &cursors[path.to_string_lossy().as_ref()];
            let revision = (cursor.last_synced_at as u64 & ((1 << REVISION_MARKER_SHIFT) - 1))
                | (marker << REVISION_MARKER_SHIFT);
            lock_conn!(db.conn).execute(
                "UPDATE session_log_sync SET last_synced_at = ?1 WHERE file_path = ?2",
                rusqlite::params![revision as i64, path.to_string_lossy()],
            )?;

            let unchanged = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
            assert!(unchanged.errors.is_empty());
            assert_eq!((unchanged.imported, unchanged.skipped), (0, 2));
            let repeated = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
            assert_eq!((repeated.imported, repeated.skipped), (0, 0));

            let third = assistant_line("new", "2023-11-14T22:13:50Z", 3);
            {
                let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
                writeln!(file, "{third}").unwrap();
            }
            let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
            assert!(appended.errors.is_empty());
            assert_eq!((appended.imported, appended.skipped), (1, 0));
            let cursors = crate::services::session_usage::load_sync_cursors(&db)?;
            let cursor = &cursors[path.to_string_lossy().as_ref()];
            assert_eq!(cursor.last_line_offset, 4);
            assert_eq!(
                cursor.last_synced_at as u64 >> REVISION_MARKER_SHIFT,
                SUBAGENT_REVISION_MARKER
            );

            // A normal rewrite may revisit old requests, but deduplication must
            // leave their missing or previously recorded timing untouched.
            write_lines(&path, &[&format!("{header} "), &first, &second, &third]);
            let rewritten = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
            assert!(rewritten.errors.is_empty());
            assert_eq!((rewritten.imported, rewritten.skipped), (0, 3));
            let conn = lock_conn!(db.conn);
            let mut stmt = conn.prepare(
                "SELECT latency_ms, total_cost_usd FROM proxy_request_logs ORDER BY input_tokens",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(
                rows,
                vec![
                    (0, "0.42".into()),
                    (1234, "0.42".into()),
                    (30_000, "0".into())
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn legacy_entry_id_migration_preserves_existing_timing() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "legacy-timing");
        let header = r#"{"type":"session","version":1,"id":"session-legacy","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
        let migrated = assistant_line("generated", "2023-11-14T22:13:30Z", 1);
        let legacy = migrated.replace(r#""id":"generated","parentId":null,"#, "");
        write_lines(&path, &[header, &legacy]);
        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        lock_conn!(db.conn).execute("UPDATE proxy_request_logs SET latency_ms = 0", [])?;

        write_lines(
            &path,
            &[
                &header.replace(r#""version":1"#, r#""version":3"#),
                &migrated,
            ],
        );
        let migrated = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(migrated.errors.is_empty());
        assert_eq!((migrated.imported, migrated.skipped), (0, 1));
        let totals: (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(latency_ms) FROM proxy_request_logs",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(totals, (1, 0));
        Ok(())
    }

    #[test]
    fn forked_history_is_not_imported_twice() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let parent = session_path(temp.path(), "parent");
        let fork = session_path(temp.path(), "fork");
        let first = assistant_line("first", "2023-11-14T22:13:21Z", 1);
        let second = assistant_line("second", "2023-11-14T22:13:23Z", 3);
        write_lines(
            &parent,
            &[
                r#"{"type":"session","version":3,"id":"session-parent","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
                &first,
            ],
        );
        write_lines(
            &fork,
            &[
                r#"{"type":"session","version":3,"id":"session-fork","timestamp":"2023-11-14T22:13:22Z","cwd":"/work","parentSession":"parent.jsonl"}"#,
                &first,
                &second,
            ],
        );

        let db = Database::memory()?;
        let result = sync_pi_files(&db, &PI, &[parent.clone(), fork.clone()]);
        assert_eq!(result.imported, 2);
        assert_eq!(result.skipped, 1);

        // A fork is also a complete recovery source when its parent file is
        // absent from a fresh database.
        let orphan_db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&orphan_db, &PI, std::slice::from_ref(&fork)).imported,
            2
        );

        let second_pass = sync_pi_files(&db, &PI, &[parent, fork]);
        assert_eq!(second_pass.imported, 0);
        let count: i64 = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 2);
        Ok(())
    }

    #[test]
    fn rollup_then_legacy_migration_and_fork_do_not_reimport_history() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let parent = session_path(temp.path(), "legacy-parent");
        let fork = session_path(temp.path(), "migrated-fork");
        let migrated = assistant_line("generated", "2023-11-14T22:13:21Z", 1);
        let legacy = migrated.replace("\"id\":\"generated\",\"parentId\":null,", "");
        write_lines(
            &parent,
            &[
                r#"{"type":"session","version":1,"id":"session-legacy","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
                &legacy,
            ],
        );

        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&parent)).imported,
            1
        );
        assert_eq!(db.rollup_and_prune(30)?, 1);

        // Pi migrates v1 in place by adding generated entry IDs while keeping
        // the same logical rows. The line cursor prevents those rows from
        // being treated as new after the rewrite.
        write_lines(
            &parent,
            &[
                r#"{"type":"session","version":3,"id":"session-legacy","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
                &migrated,
            ],
        );
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&parent)).imported,
            0
        );

        let new_entry = assistant_line("new-entry", "2023-11-14T22:13:23Z", 2);
        write_lines(
            &fork,
            &[
                r#"{"type":"session","version":3,"id":"session-fork","timestamp":"2023-11-14T22:13:22Z","cwd":"/work","parentSession":"legacy-parent.jsonl"}"#,
                &migrated,
                &new_entry,
            ],
        );
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&fork)).imported,
            1
        );

        let conn = lock_conn!(db.conn);
        let rolled_up: i64 = conn.query_row(
            "SELECT COALESCE(SUM(request_count), 0) FROM usage_daily_rollups
             WHERE app_type = 'pi'",
            [],
            |row| row.get(0),
        )?;
        let details: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!((rolled_up, details), (1, 1));
        drop(conn);

        // Once the new fork request is rolled up too, a shorter repair forces
        // a full rescan. The durable ledger still rejects both old identities.
        assert_eq!(db.rollup_and_prune(30)?, 1);
        write_lines(
            &fork,
            &[
                r#"{"type":"session","version":3,"id":"session-fork","timestamp":"2023-11-14T22:13:22Z","cwd":"/work","parentSession":"legacy-parent.jsonl"}"#,
                &migrated,
            ],
        );
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&fork)).imported,
            0
        );
        let conn = lock_conn!(db.conn);
        let totals: (i64, i64) = conn.query_row(
            "SELECT
                (SELECT COALESCE(SUM(request_count), 0) FROM usage_daily_rollups
                 WHERE app_type = 'pi'),
                (SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(totals, (2, 0));
        Ok(())
    }

    #[test]
    fn assistant_failures_keep_status_and_error_message() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "failures");
        let failed = assistant_line("failed", "2023-11-14T22:13:21Z", 1).replace(
            r#""stopReason":"stop""#,
            r#""stopReason":"error","errorMessage":"provider failed""#,
        );
        let aborted = assistant_line("aborted", "2023-11-14T22:13:22Z", 1)
            .replace(r#""stopReason":"stop""#, r#""stopReason":"aborted""#);
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"session-failures","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
                &failed,
                &aborted,
            ],
        );

        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            2
        );
        let conn = lock_conn!(db.conn);
        let statuses: Vec<(i64, String)> = conn
            .prepare(
                "SELECT status_code, error_message FROM proxy_request_logs
                 WHERE data_source = 'pi_session' ORDER BY status_code",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        assert_eq!(
            statuses,
            vec![
                (499, "Pi request aborted".to_string()),
                (500, "provider failed".to_string()),
            ]
        );
        Ok(())
    }

    #[test]
    fn parser_stops_at_the_captured_file_size() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "snapshot");
        let header = r#"{"type":"session","version":3,"id":"session-snapshot","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
        let first = assistant_line("first", "2023-11-14T22:13:21Z", 1);
        let second = assistant_line("second", "2023-11-14T22:13:22Z", 2);
        write_lines(&path, &[header, &first]);
        let metadata = fs::metadata(&path).expect("snapshot metadata");
        let snapshot_size = metadata.len();
        let modified = metadata_modified_nanos(&metadata);
        {
            let mut file = File::options()
                .append(true)
                .open(&path)
                .expect("append after snapshot");
            writeln!(file, "{second}").expect("append second record");
        }

        let parsed = parse_pi_file(
            &PI,
            &path,
            0,
            None,
            0,
            snapshot_size,
            modified,
            &ChildScope::default(),
            PiReasoningContext::default(),
        )?;
        assert_eq!(parsed.records.len(), 1);
        assert_eq!(parsed.last_complete_line, 2);
        Ok(())
    }

    #[test]
    fn valid_unterminated_final_record_is_imported() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "unterminated");
        let header = r#"{"type":"session","version":3,"id":"session-unterminated","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
        let assistant = assistant_line("final", "2023-11-14T22:13:21Z", 1);
        let mut file = File::create(&path).expect("create session");
        writeln!(file, "{header}").expect("write header");
        file.write_all(assistant.as_bytes())
            .expect("write unterminated record");
        drop(file);

        let db = Database::memory()?;
        let first = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!((first.imported, first.deferred_files), (1, 0));
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            0
        );
        Ok(())
    }

    #[test]
    fn failed_append_prefix_proof_rescans_a_longer_rewrite() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "longer-rewrite");
        let header = r#"{"type":"session","version":3,"id":"session-rewrite","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
        let first = assistant_line("first", "2023-11-14T22:13:22Z", 1);
        write_lines(&path, &[header, &first]);

        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );

        let before = assistant_line("before", "2023-11-14T22:13:21Z", 2);
        let after = assistant_line("after", "2023-11-14T22:13:23Z", 3);
        write_lines(&path, &[header, &before, &first, &after]);
        let rewritten = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!((rewritten.imported, rewritten.skipped), (2, 1));
        Ok(())
    }

    #[test]
    fn same_size_middle_rewrite_is_detected_by_mtime() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "middle-rewrite");
        let header = r#"{"type":"session","version":3,"id":"session-middle","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
        let zero = assistant_line("middle", "2023-11-14T22:13:21Z", 0)
            .replace(r#""output":2"#, r#""output":0"#)
            .replace(r#""cacheRead":5"#, r#""cacheRead":0"#)
            .replace(r#""cacheWrite":2"#, r#""cacheWrite":0"#);
        let one = zero.replacen(r#""input":0,"output":0"#, r#""input":1,"output":0"#, 1);
        let filler = serde_json::json!({
            "type": "message",
            "id": "filler",
            "timestamp": "2023-11-14T22:13:22Z",
            "message": {"role": "user", "content": "x".repeat(5000)}
        })
        .to_string();
        write_lines(&path, &[header, &zero, &filler]);
        let initial_size = fs::metadata(&path).expect("initial metadata").len();

        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            0
        );
        let previous_mtime = fs::metadata(&path)
            .expect("previous metadata")
            .modified()
            .expect("previous mtime");

        write_lines(&path, &[header, &one, &filler]);
        assert_eq!(
            fs::metadata(&path).expect("rewrite metadata").len(),
            initial_size
        );
        set_modified(&path, previous_mtime + std::time::Duration::from_secs(2));
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        Ok(())
    }

    #[test]
    fn stable_entry_id_and_canonical_json_prevent_rewrite_duplicates() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let current = session_path(temp.path(), "current");
        let legacy = session_path(temp.path(), "legacy");
        let header = r#"{"type":"session","version":3,"id":"session-stable","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
        let ten = assistant_line("stable", "2023-11-14T22:13:21Z", 10);
        let eleven = assistant_line("stable", "2023-11-14T22:13:21Z", 11);
        write_lines(&current, &[header, &ten]);

        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&current)).imported,
            1
        );
        write_lines(&current, &[header, &eleven]);
        let correction = sync_pi_files(&db, &PI, std::slice::from_ref(&current));
        assert_eq!((correction.imported, correction.skipped), (0, 1));
        let current_count: i64 = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(current_count, 1);

        let without_id = ten.replace(r#""id":"stable","parentId":null,"#, "");
        let reordered = without_id.replace(
            r#"{"type":"text","text":"ok"}"#,
            r#"{"text":"ok","type":"text"}"#,
        );
        write_lines(&legacy, &[header, &without_id]);
        let legacy_db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&legacy_db, &PI, std::slice::from_ref(&legacy)).imported,
            1
        );
        write_lines(&legacy, &[header, &reordered]);
        let reordered_result = sync_pi_files(&legacy_db, &PI, std::slice::from_ref(&legacy));
        assert_eq!(
            (reordered_result.imported, reordered_result.skipped),
            (0, 1)
        );

        let legacy_count: i64 = lock_conn!(legacy_db.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(legacy_count, 1);
        Ok(())
    }

    #[test]
    fn incomplete_tail_and_truncated_rewrite_are_recovered() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "active");
        let header = r#"{"type":"session","version":3,"id":"session-active","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
        let first = assistant_line("first", "2023-11-14T22:13:21Z", 1);
        let first_bytes = first.as_bytes();
        let split = first_bytes.len() / 2;
        {
            let mut file = File::create(&path).expect("create partial session");
            writeln!(file, "{header}").expect("header");
            file.write_all(&first_bytes[..split]).expect("partial row");
        }

        let db = Database::memory()?;
        let deferred = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!(deferred.imported, 0);
        assert_eq!(deferred.deferred_files, 1);
        let deferred_state = decode_pi_sync_state(
            &PI,
            crate::services::session_usage::load_sync_cursors(&db)
                .unwrap()
                .get(path.to_string_lossy().as_ref()),
        )
        .expect("deferred sync state");
        assert!(!deferred_state.revision.complete);
        let unchanged = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!((unchanged.imported, unchanged.deferred_files), (0, 0));

        {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .expect("append session");
            file.write_all(&first_bytes[split..]).expect("finish row");
            writeln!(file).expect("finish newline");
        }
        let completed = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!(completed.imported, 1);
        let preserved_mtime = fs::metadata(&path)
            .expect("session metadata")
            .modified()
            .expect("session mtime");

        let second = assistant_line("second", "2023-11-14T22:13:22Z", 2);
        let third = assistant_line("third", "2023-11-14T22:13:23Z", 3);
        {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .expect("append complete row");
            writeln!(file, "{second}").expect("second row");
        }
        set_modified(&path, preserved_mtime);
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );

        // Rewrite to fewer lines than the saved cursor. Already billed rows
        // remain, while the new record is found even with a preserved mtime.
        write_lines(&path, &[header, &third]);
        set_modified(&path, preserved_mtime);
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );

        // A same-size, same-mtime repair is also detected by the bounded tail
        // fingerprint and rescanned from the header.
        let fifth = assistant_line("fifth", "2023-11-14T22:13:24Z", 4);
        let repaired_size = fs::metadata(&path).expect("repair metadata").len();
        write_lines(&path, &[header, &fifth]);
        assert_eq!(
            fs::metadata(&path).expect("replacement metadata").len(),
            repaired_size
        );
        set_modified(&path, preserved_mtime);
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            1
        );
        let count: i64 = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 4);
        Ok(())
    }

    #[test]
    fn session_beyond_browser_size_limit_is_still_imported() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "large");
        let header = r#"{"type":"session","version":3,"id":"session-large","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
        let filler = format!(
            r#"{{"type":"custom","customType":"fixture","data":"{}"}}"#,
            "x".repeat(1024 * 1024)
        );
        {
            let mut file = File::create(&path).expect("create large session");
            writeln!(file, "{header}").expect("header");
            while file.metadata().expect("large metadata").len()
                <= crate::session_manager::providers::pi::MAX_SESSION_BYTES
            {
                writeln!(file, "{filler}").expect("filler");
            }
            writeln!(
                file,
                "{}",
                assistant_line("first", "2023-11-14T22:13:21Z", 1)
            )
            .expect("first row");
        }

        let db = Database::memory()?;
        let initial = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(initial.errors.is_empty(), "{:?}", initial.errors);
        assert_eq!(initial.imported, 1);

        writeln!(
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .expect("append large session"),
            "{}",
            assistant_line("second", "2023-11-14T22:13:22Z", 2)
        )
        .expect("second row");
        let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(appended.errors.is_empty(), "{:?}", appended.errors);
        assert_eq!((appended.imported, appended.skipped), (1, 0));
        Ok(())
    }

    #[test]
    fn oversized_line_is_reported_instead_of_silently_skipped() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = session_path(temp.path(), "oversized");
        File::create(&path)
            .expect("create sparse session")
            .set_len(MAX_USAGE_LINE_BYTES + 1)
            .expect("size sparse session");

        let db = Database::memory()?;
        let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!(result.files_scanned, 1);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains("安全上限"));
        Ok(())
    }

    #[test]
    fn sync_state_keeps_sizes_beyond_revision_bits() {
        let revision = PiFileRevision {
            modified_nanos: 1,
            file_size: (REVISION_SIZE_MASK + 1) * 3,
            tail_fingerprint: 0xdead_beef,
            complete: true,
        };
        let cursor = crate::services::session_usage::SyncCursor {
            last_modified: revision.modified_nanos,
            last_line_offset: 7,
            last_byte_offset: Some(revision.file_size as i64),
            last_tail_fingerprint: None,
            parser_state: Some("{}".to_string()),
            model_hints: None,
            last_synced_at: revision.encoded(&PI),
            reasoning_effort_synced: false,
        };
        let state = decode_pi_sync_state(&PI, Some(&cursor)).expect("decodable state");
        assert_eq!(state.revision, revision);
        assert_eq!(state.last_line_offset, 7);
    }

    #[test]
    #[serial_test::serial]
    fn subagent_usage_is_counted_once_from_the_child_sessions() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let agent_dir = temp.path().join("agent");
        let _agent = crate::pi_config::test_support::TestAgentDir::at(&agent_dir);
        let project = agent_dir.join("sessions").join("project");
        let parent = session_path(&project, "parent");
        let native_fork = session_path(&project, "native-fork");
        let stem = parent.with_extension("");
        let child_a = run_session(&stem, "run-a");
        let grandchild = run_session(&child_a.with_extension(""), "run-g");
        let child_b = run_session(&stem, "run-b");
        let child_c = run_session(&stem, "run-c");
        let fork = stem.join("forks").join("fork.jsonl");
        let parent_call = assistant_line("p1", "2023-11-14T22:13:21Z", 100);
        let projection_a = projection_line(
            "t-a",
            "2023-11-14T22:13:40Z",
            "subagent",
            json!({"results": [{"sessionFile": child_a.to_string_lossy()}]}),
            10,
        );

        write_nested_lines(
            &parent,
            &[
                &session_header("session-parent", None),
                &parent_call,
                &projection_a,
                &projection_line(
                    "t-b",
                    "2023-11-14T22:13:41Z",
                    "bg_wait",
                    json!({"completions": [{"results": [{"sessionFile": child_b.to_string_lossy()}]}]}),
                    20,
                ),
                r#"{"type":"custom_message","id":"notice","parentId":null,"timestamp":"2023-11-14T22:13:50Z","customType":"subagent-notify","content":"run-c finished","display":true}"#,
                &projection_line(
                    "t-f",
                    "2023-11-14T22:13:55Z",
                    "subagent",
                    json!({"results": [{"sessionFile": fork.to_string_lossy()}]}),
                    80,
                ),
            ],
        );
        write_nested_lines(
            &child_a,
            &[
                &session_header("session-a", Some(&parent)),
                &assistant_line("a1", "2023-11-14T22:13:25Z", 10),
                &projection_line(
                    "t-g",
                    "2023-11-14T22:13:27Z",
                    "subagent",
                    json!({"results": [{"sessionFile": grandchild.to_string_lossy()}]}),
                    7,
                ),
            ],
        );
        write_nested_lines(
            &grandchild,
            &[
                &session_header("session-g", Some(&child_a)),
                &assistant_line("g1", "2023-11-14T22:13:26Z", 7),
            ],
        );
        write_nested_lines(
            &child_b,
            &[
                &session_header("session-b", Some(&parent)),
                &assistant_line("b1", "2023-11-14T22:13:32Z", 20),
            ],
        );
        write_nested_lines(
            &child_c,
            &[
                &session_header("session-c", Some(&parent)),
                &assistant_line("c1", "2023-11-14T22:13:37Z", 40),
            ],
        );
        write_nested_lines(
            &fork,
            &[
                &session_header("session-fork", Some(&parent)),
                &parent_call,
                &projection_a,
                &assistant_line("f1", "2023-11-14T22:13:47Z", 80),
            ],
        );
        write_nested_lines(
            &native_fork,
            &[
                &session_header("session-native-fork", Some(&parent)),
                &parent_call,
                &projection_a,
            ],
        );

        let db = Database::memory()?;
        set_child_cutoff(&db, 1_700_000_000)?;
        let result = sync_pi_usage(&db)?;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(pi_rows_input_and_unknown(&db)?, (6, 257, 0));

        let again = sync_pi_usage(&db)?;
        assert!(again.errors.is_empty(), "{:?}", again.errors);
        assert_eq!(again.imported, 0);
        Ok(())
    }

    #[test]
    fn usage_before_the_cutoff_stays_as_projections_and_later_usage_comes_from_the_children(
    ) -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let parent = session_path(temp.path(), "parent");
        let stem = parent.with_extension("");
        let child_a = run_session(&stem, "run-a");
        let child_c = run_session(&stem, "run-c");
        let parent_call = assistant_line("p1", "2023-11-14T22:13:21Z", 100);
        let projection_a = projection_line(
            "t-a",
            "2023-11-14T22:13:30Z",
            "subagent",
            json!({"results": [{"sessionFile": child_a.to_string_lossy()}]}),
            10,
        );
        write_lines(
            &parent,
            &[
                &session_header("session-parent", None),
                &parent_call,
                &projection_a,
            ],
        );
        write_nested_lines(
            &child_a,
            &[
                &session_header("session-a", Some(&parent)),
                &assistant_line("a1", "2023-11-14T22:13:25Z", 10),
                &assistant_line("a2", "2023-11-14T22:14:00Z", 5),
            ],
        );
        write_nested_lines(
            &child_c,
            &[
                &session_header("session-c", Some(&parent)),
                &assistant_line("c1", "2023-11-14T22:13:35Z", 40),
            ],
        );

        let db = Database::memory()?;
        set_child_cutoff(&db, 1_700_000_020)?;
        let files = [parent.clone(), child_a.clone(), child_c.clone()];
        let first = sync_pi_files(&db, &PI, &files);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert_eq!(first.imported, 3);
        assert_eq!(pi_rows_input_and_unknown(&db)?, (3, 115, 1));

        write_lines(
            &parent,
            &[
                &session_header("session-parent", None),
                &parent_call,
                &projection_a,
                &projection_line(
                    "t-a2",
                    "2023-11-14T22:14:05Z",
                    "subagent",
                    json!({"results": [{"sessionFile": child_a.to_string_lossy()}]}),
                    15,
                ),
            ],
        );
        let second = sync_pi_files(&db, &PI, &files);
        assert!(second.errors.is_empty(), "{:?}", second.errors);
        assert_eq!((second.imported, second.skipped), (0, 0));
        assert_eq!(pi_rows_input_and_unknown(&db)?, (3, 115, 1));

        lock_conn!(db.conn).execute(
            "DELETE FROM session_log_sync WHERE file_path = ?1",
            [parent.to_string_lossy().to_string()],
        )?;
        let rescan = sync_pi_files(&db, &PI, &files);
        assert!(rescan.errors.is_empty(), "{:?}", rescan.errors);
        assert_eq!((rescan.imported, rescan.skipped), (0, 2));
        assert_eq!(pi_rows_input_and_unknown(&db)?, (3, 115, 1));
        Ok(())
    }

    #[test]
    fn projections_of_children_outside_the_imported_files_are_still_counted() -> Result<(), AppError>
    {
        let temp = tempfile::tempdir().expect("tempdir");
        let parent = session_path(temp.path(), "parent");
        let inside = run_session(&parent.with_extension(""), "run-a");
        let relocated = session_path(&temp.path().join("moved"), "session");
        write_nested_lines(&inside, &[&session_header("session-a", Some(&parent))]);
        write_nested_lines(&relocated, &[&session_header("session-m", Some(&parent))]);
        write_lines(
            &parent,
            &[
                &session_header("session-parent", None),
                &projection_line(
                    "t-in",
                    "2023-11-14T22:13:30Z",
                    "subagent",
                    json!({"results": [{"sessionFile": inside.to_string_lossy()}]}),
                    10,
                ),
                &projection_line(
                    "t-out",
                    "2023-11-14T22:13:31Z",
                    "subagent",
                    json!({"results": [{"sessionFile": relocated.to_string_lossy()}]}),
                    20,
                ),
                &projection_line(
                    "t-mixed",
                    "2023-11-14T22:13:32Z",
                    "subagent",
                    json!({"results": [
                        {"sessionFile": inside.to_string_lossy()},
                        {"sessionFile": relocated.to_string_lossy()}
                    ]}),
                    30,
                ),
            ],
        );

        let db = Database::memory()?;
        set_child_cutoff(&db, 1_700_000_000)?;
        let result = sync_pi_files(&db, &PI, &[parent.clone(), inside.clone()]);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(pi_rows_input_and_unknown(&db)?, (2, 50, 2));
        Ok(())
    }

    #[test]
    fn the_first_import_records_the_cutoff_once() -> Result<(), AppError> {
        let recorded = |db: &Database| -> Result<i64, AppError> {
            let conn = lock_conn!(db.conn);
            Ok(conn.query_row(
                "SELECT last_synced_at FROM session_log_sync WHERE file_path = ?1",
                [PI.cutoff_key.expect("Pi cutoff key")],
                |row| row.get(0),
            )?)
        };
        let db = Database::memory()?;
        let before = chrono::Utc::now().timestamp();
        let first = sync_pi_files(&db, &PI, &[]);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert!(recorded(&db)? >= before);

        set_child_cutoff(&db, 42)?;
        let second = sync_pi_files(&db, &PI, &[]);
        assert!(second.errors.is_empty(), "{:?}", second.errors);
        assert_eq!(recorded(&db)?, 42);
        Ok(())
    }

    #[test]
    fn prefers_pi_duration_ms_over_timestamp_delta_and_validates_bounds() {
        let mut entry: Value =
            serde_json::from_str(&assistant_line("dur-ms", "2023-11-14T22:13:24Z", 10))
                .expect("assistant entry");
        // entry.timestamp - message.timestamp is 4_000 ms, while monotonic durationMs is 5_660 ms.
        entry["message"]["durationMs"] = Value::from(5_660);
        let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
        assert_eq!(record.latency_ms, 5_660);

        // Fractional durationMs rounds cleanly.
        entry["message"]["durationMs"] = Value::from(7_501.6);
        let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
        assert_eq!(record.latency_ms, 7_502);

        // Out-of-bounds positive measured duration rejects timing instead of falling back to wall clock.
        for out_of_bounds in [Value::from(50), Value::from(3_600_001), Value::from(1e30)] {
            entry["message"]["durationMs"] = out_of_bounds;
            let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
            assert_eq!(record.latency_ms, 0, "{entry}");
        }

        // Missing / null / zero durationMs falls back to entry.timestamp - message.timestamp.
        for absent in [Value::Null, Value::from(0)] {
            entry["message"]["durationMs"] = absent;
            let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
            assert_eq!(record.latency_ms, 4_000, "{entry}");
        }
    }

    #[test]
    fn subagent_child_messages_use_pi_duration_ms_when_present() {
        let entry = json!({
            "type": "message",
            "id": "subagent-call",
            "timestamp": "2023-11-14T22:14:00Z",
            "message": {
                "role": "toolResult",
                "toolName": "subagent",
                "details": {
                    "mode": "single",
                    "results": [
                        {
                            "messages": [
                                {
                                    "role": "assistant",
                                    "provider": "google-ai-ultra",
                                    "model": "gemini-4-neon",
                                    "timestamp": 1_700_000_000_000i64,
                                    "durationMs": 7_501,
                                    "stopReason": "stop",
                                    "usage": {"input": 100, "output": 250}
                                },
                                {
                                    "role": "assistant",
                                    "provider": "google-ai-ultra",
                                    "model": "gemini-4-neon",
                                    "timestamp": 1_700_000_010_000i64,
                                    "stopReason": "stop",
                                    "usage": {"input": 100, "output": 250}
                                }
                            ]
                        }
                    ]
                }
            }
        });
        let records =
            parse_subagent_records(&PI, &entry, "session", None, 0).expect("subagent records");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].latency_ms, 7_501);
        assert_eq!(records[1].latency_ms, 0);
    }
}
