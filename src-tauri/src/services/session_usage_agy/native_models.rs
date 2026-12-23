//! Read per-generation model names from Antigravity's native conversation database.
use prost::Message;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Duration,
};

// Only the fields needed for the step -> generation -> model association are decoded.
#[derive(Clone, PartialEq, Message)]
struct StepMetadata {
    #[prost(message, optional, tag = "20")]
    generation: Option<GenerationReference>,
}

#[derive(Clone, PartialEq, Message)]
struct GenerationReference {
    // Protobuf omits the scalar when the generation index is zero.
    #[prost(uint64, tag = "3")]
    index: u64,
    #[prost(string, tag = "4")]
    source_session: String,
}

#[derive(Clone, PartialEq, Message)]
struct GenerationMetadata {
    #[prost(message, optional, tag = "1")]
    response: Option<ResponseMetadata>,
}

#[derive(Clone, PartialEq, Message)]
struct ResponseMetadata {
    #[prost(string, tag = "19")]
    model: String,
}

// Field 21 carries the tiered ID (`gemini-4-argon-high`) that matches `Model Selection`;
// older builds leave it out or store a display name. It is decoded on its own so an
// unexpected value there can never hide field 19.
#[derive(Clone, PartialEq, Message)]
struct GenerationModelId {
    #[prost(message, optional, tag = "1")]
    response: Option<ResponseModelId>,
}

#[derive(Clone, PartialEq, Message)]
struct ResponseModelId {
    #[prost(string, tag = "21")]
    model_id: String,
}

// Field 11 is the wait for the first token and field 12 the rest of the stream; both match the
// step's own created / first-output / done timestamps to the millisecond. Decoded on their own
// so an unexpected wire type there can never hide the model name.
#[derive(Clone, PartialEq, Message)]
struct GenerationTiming {
    #[prost(message, optional, tag = "1")]
    response: Option<ResponseTiming>,
}

#[derive(Clone, PartialEq, Message)]
struct ResponseTiming {
    #[prost(message, optional, tag = "11")]
    first_token: Option<DurationValue>,
    #[prost(message, optional, tag = "12")]
    streaming: Option<DurationValue>,
}

/// `google.protobuf.Duration`.
#[derive(Clone, PartialEq, Message)]
struct DurationValue {
    #[prost(int64, tag = "1")]
    seconds: i64,
    #[prost(int32, tag = "2")]
    nanos: i32,
}

impl DurationValue {
    fn millis(&self) -> Option<i64> {
        let ms = self
            .seconds
            .checked_mul(1000)?
            .checked_add(i64::from(self.nanos) / 1_000_000)?;
        (ms >= 0).then_some(ms)
    }
}

/// Exact timing recorded by agy for one generation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Timing {
    pub latency_ms: i64,
    pub first_token_ms: i64,
}

#[derive(Default)]
pub(super) struct Generation {
    pub model: Option<String>,
    pub timing: Option<Timing>,
}

fn timing_of(bytes: &[u8]) -> Option<Timing> {
    let response = GenerationTiming::decode(bytes).ok()?.response?;
    let first_token_ms = response.first_token?.millis()?;
    let latency_ms = first_token_ms.checked_add(response.streaming?.millis()?)?;
    (latency_ms > 0).then_some(Timing {
        latency_ms,
        first_token_ms,
    })
}

pub(super) fn native_database_path(
    transcript: &Path,
) -> Result<Option<std::path::PathBuf>, String> {
    // brain/<id>/.system_generated/logs/transcript_full.jsonl and conversations/<id>.db
    // share the same CLI/IDE/private-profile root.
    if transcript.extension().is_some_and(|ext| ext == "db") {
        return Ok(Some(transcript.to_path_buf()));
    }
    let session = transcript
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or("Missing transcript session directory")?;
    let root = session
        .parent()
        .filter(|brain| brain.file_name().is_some_and(|name| name == "brain"))
        .and_then(Path::parent)
        .ok_or("Missing Antigravity root")?;
    let id = session
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Missing session id")?;
    crate::session_manager::providers::agy::resolve_conversation_db(&root.join("conversations"), id)
}

/// Fingerprint of the companion `conversations/<id>.db` (and its WAL file when present) so
/// `session_log_sync` cursors stay valid across steady-state syncs while still re-importing
/// when the native database is created or updated after the transcript.
///
/// Returns `Ok("none")` only when the database is genuinely absent; containment, broken-link,
/// or OS access errors are propagated as `Err`.
pub(super) fn native_state_fingerprint(transcript: &Path) -> Result<String, String> {
    match native_database_path(transcript)? {
        Some(path) => Ok(database_fingerprint(&path)),
        None => Ok("none".to_string()),
    }
}

fn database_fingerprint(path: &Path) -> String {
    let file_sig = |target: &Path| -> (i64, u64) {
        std::fs::metadata(target)
            .map(|meta| {
                (
                    crate::services::session_usage::metadata_modified_nanos(&meta),
                    meta.len(),
                )
            })
            .unwrap_or((0, 0))
    };
    let (db_mtime, db_len) = file_sig(path);
    let mut wal_os = path.as_os_str().to_os_string();
    wal_os.push("-wal");
    let (wal_mtime, wal_len) = file_sig(Path::new(&wal_os));
    format!("{db_mtime}:{db_len}:{wal_mtime}:{wal_len}")
}

fn is_foreign_step(session: &str, source_session: &str) -> bool {
    uuid::Uuid::parse_str(source_session)
        .ok()
        .is_some_and(|origin| uuid::Uuid::parse_str(session).ok() != Some(origin))
}

pub(super) fn foreign_steps_for_transcript(
    transcript: &Path,
    session: &str,
    steps: &[u64],
) -> Result<HashSet<u64>, String> {
    if steps.is_empty() {
        return Ok(HashSet::new());
    }
    let Some(path) = native_database_path(transcript)? else {
        return Ok(HashSet::new());
    };
    read_foreign_steps(&path, session, steps).map_err(|error| error.to_string())
}

fn read_foreign_steps(path: &Path, session: &str, steps: &[u64]) -> rusqlite::Result<HashSet<u64>> {
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::ZERO)?;
    let tx = conn.transaction()?;
    let mut step_query =
        match tx.prepare("SELECT metadata FROM steps WHERE idx=?1 AND step_type=15") {
            Err(error) if is_schema_gap(&error) => return Ok(HashSet::new()),
            query => query?,
        };
    let mut foreign = HashSet::new();
    for &step in steps {
        let Ok(index) = i64::try_from(step) else {
            continue;
        };
        let metadata: Option<Vec<u8>> = step_query
            .query_row([index], |row| row.get(0))
            .optional()?
            .flatten();
        if metadata
            .and_then(|bytes| StepMetadata::decode(bytes.as_slice()).ok())
            .and_then(|metadata| metadata.generation)
            .is_some_and(|reference| is_foreign_step(session, &reference.source_session))
        {
            foreign.insert(step);
        }
    }
    Ok(foreign)
}

pub(super) fn generations_for_transcript(
    transcript: &Path,
    steps: &[u64],
) -> Result<HashMap<u64, Generation>, String> {
    let Some(path) = native_database_path(transcript)? else {
        return Ok(HashMap::new());
    };
    read_generations(&path, steps).map_err(|error| error.to_string())
}

fn read_generations(path: &Path, steps: &[u64]) -> rusqlite::Result<HashMap<u64, Generation>> {
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    // A busy native writer must not hold up the usage refresh. Normal SQLite reads
    // include the WAL; immutable mode would miss live generations.
    conn.busy_timeout(Duration::ZERO)?;
    let tx = conn.transaction()?;
    let mut step_query = tx.prepare("SELECT metadata FROM steps WHERE idx=?1 AND step_type=15")?;
    let mut generation_query = tx.prepare("SELECT data FROM gen_metadata WHERE idx=?1")?;
    let mut generations = HashMap::new();
    for &step in steps {
        let Ok(index) = i64::try_from(step) else {
            continue;
        };
        let metadata: Option<Vec<u8>> = step_query
            .query_row([index], |row| row.get(0))
            .optional()?
            .flatten();
        let Some(reference) = metadata
            .and_then(|bytes| StepMetadata::decode(bytes.as_slice()).ok())
            .and_then(|metadata| metadata.generation)
        else {
            continue;
        };
        let Ok(generation) = i64::try_from(reference.index) else {
            continue;
        };
        let data: Option<Vec<u8>> = generation_query
            .query_row([generation], |row| row.get(0))
            .optional()?;
        let Some(bytes) = data else {
            continue;
        };
        let Generation { model, timing } = generation_of(&bytes);
        if model.is_some() || timing.is_some() {
            generations.insert(step, Generation { model, timing });
        }
    }
    Ok(generations)
}

fn generation_of(bytes: &[u8]) -> Generation {
    let tiered = GenerationModelId::decode(bytes)
        .ok()
        .and_then(|metadata| metadata.response)
        .map(|response| response.model_id);
    let base = GenerationMetadata::decode(bytes)
        .ok()
        .and_then(|metadata| metadata.response)
        .map(|response| response.model);
    // Orchestrator's display field names the mode (or just "Gemini Flash"),
    // while field 19 identifies the planner/worker that produced this step.
    // Only these exact AGY aliases are mapped; unknown IDs keep their configured pricing.
    // https://antigravity.google/docs/models#orchestrator
    let orchestrator_model = match base.as_deref() {
        Some("gemini-pro-orchestrator") => Some("gemini-4-carbon"),
        Some("gemini-pro-orchestrator-argon" | "gemini-pro-orchestrator-g1-pro") => {
            Some("gemini-4-argon")
        }
        Some("gemini-pro-orchestrator-neon") => Some("gemini-4-neon"),
        Some("gemini-flash-worker-agy") => Some("gemini-4-hydrogen"),
        _ => None,
    };
    let tiered = tiered.filter(|model| {
        let id = super::model_id_of(model);
        // Keep a concrete field-21 model/tier if a newer AGY build supplies one.
        !(orchestrator_model.is_some()
            && (super::is_orchestrator(&id)
                || matches!(id.as_str(), "gemini-flash" | "gemini-flash-worker-agy")))
    });
    let model = [tiered, orchestrator_model.map(str::to_string), base]
        .into_iter()
        .flatten()
        .map(|model| model.trim().to_string())
        .find(|model| !model.is_empty() && !model.eq_ignore_ascii_case("unknown"));
    let timing = timing_of(bytes);
    Generation { model, timing }
}

#[derive(Clone, PartialEq, Message)]
struct UsageStepMetadata {
    #[prost(message, optional, tag = "1")]
    created: Option<DurationValue>,
    #[prost(message, optional, tag = "9")]
    usage: Option<StepUsage>,
    #[prost(message, optional, tag = "20")]
    generation: Option<GenerationReference>,
}

#[derive(Clone, PartialEq, Message)]
struct StepUsage {
    #[prost(uint32, tag = "2")]
    input: u32,
    #[prost(uint32, tag = "3")]
    billed_output: u32,
    #[prost(uint32, tag = "4")]
    cache_write: u32,
    #[prost(uint32, tag = "5")]
    cache_read: u32,
    #[prost(uint32, tag = "9")]
    thinking: u32,
    #[prost(uint32, optional, tag = "10")]
    response_output: Option<u32>,
}

pub(super) struct RecoveredStep {
    pub index: u64,
    pub timestamp_ms: i64,
    pub tokens: [u64; 4],
    pub generation: Generation,
}

/// Read only completed steps whose usage is not in `counted`: never exported, or exported
/// without token counts. Preserve the step's own counters; generation-level counters can
/// aggregate multiple planner steps.
pub(super) fn missing_usage(
    path: &Path,
    session: &str,
    counted: &HashSet<u64>,
) -> Result<Vec<RecoveredStep>, String> {
    let mut conn = crate::session_manager::providers::agy::open_db(path)
        .ok_or("cannot open native conversation database")?;
    read_missing_usage(&mut conn, session, counted).map_err(|error| error.to_string())
}

fn read_missing_usage(
    conn: &mut Connection,
    session: &str,
    counted: &HashSet<u64>,
) -> rusqlite::Result<Vec<RecoveredStep>> {
    let tx = conn.transaction()?;
    // A build without these tables/columns has nothing to recover; deferring would
    // re-read the whole transcript on every sync.
    let mut query =
        match tx.prepare("SELECT idx, metadata FROM steps WHERE step_type=15 AND status=3") {
            Err(error) if is_schema_gap(&error) => return Ok(Vec::new()),
            query => query?,
        };
    let mut rows = query.query([])?;
    let mut recovered = Vec::new();
    while let Some(row) = rows.next()? {
        let index: u64 = row.get(0)?;
        if counted.contains(&index) {
            continue;
        }
        let metadata: Option<Vec<u8>> = row.get(1)?;
        let Some(metadata) = metadata
            .as_deref()
            .and_then(|bytes| UsageStepMetadata::decode(bytes).ok())
        else {
            continue;
        };
        let Some(timestamp_ms) = metadata
            .created
            .and_then(|created| created.millis())
            .filter(|ms| *ms > 0)
        else {
            continue;
        };
        let Some(usage) = metadata.usage else {
            continue;
        };
        let output = usage
            .response_output
            .map_or(u64::from(usage.billed_output), |visible| {
                u64::from(visible) + u64::from(usage.thinking)
            });
        let tokens = [
            u64::from(usage.input),
            output,
            u64::from(usage.cache_read),
            u64::from(usage.cache_write),
        ];
        if tokens == [0; 4] {
            continue;
        }
        // A fork can replay a step whose usage belongs to the original session.
        let generation = if let Some(reference) = metadata.generation {
            if is_foreign_step(session, &reference.source_session) {
                continue;
            }
            match tx.prepare_cached("SELECT data FROM gen_metadata WHERE idx=?1") {
                Err(error) if is_schema_gap(&error) => Generation::default(),
                statement => statement?
                    .query_row([reference.index], |row| {
                        let data: Vec<u8> = row.get(0)?;
                        Ok(generation_of(&data))
                    })
                    .optional()?
                    .unwrap_or_default(),
            }
        } else {
            Generation::default()
        };
        recovered.push(RecoveredStep {
            index,
            timestamp_ms,
            tokens,
            generation,
        });
    }
    Ok(recovered)
}

/// Prepare errors arrive as `SqliteFailure` or `SqlInputError` depending on the SQLite build.
fn is_schema_gap(error: &rusqlite::Error) -> bool {
    let message = error.to_string();
    message.contains("no such table") || message.contains("no such column")
}

#[cfg(test)]
fn read_models(path: &Path, steps: &[u64]) -> rusqlite::Result<HashMap<u64, String>> {
    Ok(read_generations(path, steps)?
        .into_iter()
        .filter_map(|(step, generation)| Some((step, generation.model?)))
        .collect())
}

#[cfg(test)]
pub(super) fn set_test_step_usage(
    conn: &Connection,
    index: i64,
    generation: u64,
    status: i64,
    source_session: &str,
) {
    let metadata = UsageStepMetadata {
        created: Some(DurationValue {
            seconds: 1_700_000_000,
            nanos: 0,
        }),
        usage: Some(StepUsage {
            input: 60,
            billed_output: 7,
            cache_read: 20,
            cache_write: 8,
            thinking: 2,
            response_output: Some(5),
        }),
        generation: Some(GenerationReference {
            index: generation,
            source_session: source_session.to_owned(),
        }),
    };
    conn.execute(
        "UPDATE steps SET metadata=?1,status=?2 WHERE idx=?3",
        rusqlite::params![metadata.encode_to_vec(), status, index],
    )
    .unwrap();
}

#[cfg(test)]
pub(super) fn write_test_database(path: &Path, entries: &[(i64, u64, &str)]) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, metadata BLOB, status INTEGER DEFAULT 3);
         CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);",
    )
    .unwrap();
    for &(step, generation, model) in entries {
        let metadata = StepMetadata {
            generation: Some(GenerationReference {
                index: generation,
                source_session: String::new(),
            }),
        };
        let data = GenerationMetadata {
            response: Some(ResponseMetadata {
                model: model.into(),
            }),
        };
        conn.execute(
            "INSERT INTO steps (idx, step_type, metadata) VALUES (?1,15,?2)",
            rusqlite::params![step, metadata.encode_to_vec()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO gen_metadata VALUES (?1,?2)",
            rusqlite::params![generation, data.encode_to_vec()],
        )
        .unwrap();
    }
    conn
}

/// Rewrites a generation with field 19 and an optional raw field 21 (any wire type).
#[cfg(test)]
pub(super) fn set_test_generation(conn: &Connection, generation: i64, base: &str, field21: &[u8]) {
    let mut response = ResponseMetadata { model: base.into() }.encode_to_vec();
    response.extend_from_slice(field21);
    let mut data = Vec::new();
    prost::encoding::bytes::encode(1, &response, &mut data);
    conn.execute(
        "UPDATE gen_metadata SET data=?1 WHERE idx=?2",
        rusqlite::params![data, generation],
    )
    .unwrap();
}

/// Field 21 encoded as a string.
#[cfg(test)]
pub(super) fn test_model_id(id: &str) -> Vec<u8> {
    let mut field = Vec::new();
    prost::encoding::string::encode(21, &id.to_string(), &mut field);
    field
}

/// Fields 11 and 12 as durations of the given milliseconds.
#[cfg(test)]
pub(super) fn test_timing(first_token_ms: i64, streaming_ms: i64) -> Vec<u8> {
    let duration = |ms: i64| DurationValue {
        seconds: ms / 1000,
        nanos: i32::try_from(ms % 1000 * 1_000_000).unwrap(),
    };
    let mut fields = Vec::new();
    prost::encoding::message::encode(11, &duration(first_token_ms), &mut fields);
    prost::encoding::message::encode(12, &duration(streaming_ms), &mut fields);
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_usage_treats_an_older_schema_as_nothing_to_recover() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, metadata BLOB);",
        )
        .unwrap();
        drop(conn);
        assert!(missing_usage(&path, "old", &HashSet::new())
            .unwrap()
            .is_empty());
        // Unreadable databases still fail, so the sync defers instead of settling.
        assert!(missing_usage(&dir.path().join("absent.db"), "absent", &HashSet::new()).is_err());
    }

    #[test]
    fn orchestrator_native_aliases_use_generation_role_instead_of_generic_display() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let conn = write_test_database(
            &path,
            &[
                (1, 0, "gemini-pro-orchestrator"),
                (3, 7, "gemini-flash-worker-agy"),
                (5, 2, "gemini-pro-orchestrator-argon"),
                (7, 3, "future-worker"),
                (9, 4, "gemini-flash-worker-agy"),
                (11, 5, "gemini-pro-orchestrator-neon"),
                (13, 6, "gemini-pro-orchestrator-g1-pro"),
            ],
        );
        set_test_generation(
            &conn,
            0,
            "gemini-pro-orchestrator",
            &test_model_id("Orchestrator (Carbon)"),
        );
        set_test_generation(
            &conn,
            7,
            "gemini-flash-worker-agy",
            &test_model_id("Gemini Flash"),
        );
        set_test_generation(
            &conn,
            2,
            "gemini-pro-orchestrator-argon",
            &test_model_id("Orchestrator (Argon)"),
        );
        set_test_generation(
            &conn,
            4,
            "gemini-flash-worker-agy",
            &test_model_id("gemini-4-hydrogen-high"),
        );
        set_test_generation(
            &conn,
            5,
            "gemini-pro-orchestrator-neon",
            &test_model_id("Orchestrator (Neon)"),
        );
        set_test_generation(
            &conn,
            6,
            "gemini-pro-orchestrator-g1-pro",
            &test_model_id("Orchestrator (Argon)"),
        );
        let models = read_models(&path, &[1, 3, 5, 7, 9, 11, 13]).unwrap();
        assert_eq!(models[&1], "gemini-4-carbon");
        assert_eq!(models[&3], "gemini-4-hydrogen");
        assert_eq!(models[&5], "gemini-4-argon");
        assert_eq!(models[&7], "future-worker");
        assert_eq!(models[&9], "gemini-4-hydrogen-high");
        assert_eq!(models[&11], "gemini-4-neon");
        assert_eq!(models[&13], "gemini-4-argon");
    }

    #[test]
    fn uses_step_references_including_zero_instead_of_generation_order() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let conn = write_test_database(
            &path,
            &[
                (1, 0, "gemini-4-argon"),
                (3, 7, "gemini-3.8-flash-tiered"),
                (8, 2, "claude-opus-5-5-medium"),
            ],
        );
        // Unknown fields contain misleading model text and must be skipped.
        let mut data: Vec<u8> = conn
            .query_row("SELECT data FROM gen_metadata WHERE idx=0", [], |r| {
                r.get(0)
            })
            .unwrap();
        data.extend_from_slice(b"\x22\x0efake-model-pro");
        conn.execute("UPDATE gen_metadata SET data=?1 WHERE idx=0", [data])
            .unwrap();
        let models = read_models(&path, &[8, 1, 3, 99]).unwrap();
        assert_eq!(models.len(), 3);
        assert_eq!(models[&1], "gemini-4-argon");
        assert_eq!(models[&3], "gemini-3.8-flash-tiered");
        assert_eq!(models[&8], "claude-opus-5-5-medium");
    }

    #[test]
    fn skips_missing_references_and_malformed_metadata() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let conn = write_test_database(&path, &[(1, 0, "gemini-4-argon")]);
        conn.execute_batch(
            "INSERT INTO steps (idx, step_type, metadata) VALUES (2,15,X'');
             INSERT INTO steps (idx, step_type, metadata) VALUES (3,15,X'80');
             INSERT INTO steps (idx, step_type, metadata) VALUES (4,15,X'A201021809');
             INSERT INTO steps (idx, step_type, metadata) VALUES (5,15,NULL);",
        )
        .unwrap();
        let models = read_models(&path, &[1, 2, 3, 4, 5]).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[&1], "gemini-4-argon");
        conn.execute("UPDATE gen_metadata SET data=X'80'", [])
            .unwrap();
        assert!(read_models(&path, &[1]).unwrap().is_empty());
    }

    #[test]
    fn prefers_tiered_model_id_and_falls_back_to_the_base_name() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let conn = write_test_database(
            &path,
            &[
                (1, 0, "gemini-3.8-flash-n"),
                (2, 1, "gemini-3.8-flash-n"),
                (3, 2, "gemini-4-argon"),
                (4, 3, "gemini-4-argon"),
                (5, 4, "gemini-4-argon"),
            ],
        );
        set_test_generation(
            &conn,
            0,
            "gemini-3.8-flash-n",
            &test_model_id("gemini-3.8-flash-high"),
        );
        set_test_generation(&conn, 2, "gemini-4-argon", &test_model_id("  "));
        set_test_generation(&conn, 3, "gemini-4-argon", &test_model_id("unknown"));
        // Field 21 as a varint (wrong wire type) must not hide field 19.
        set_test_generation(&conn, 4, "gemini-4-argon", b"\xa8\x01\x07");
        let models = read_models(&path, &[1, 2, 3, 4, 5]).unwrap();
        assert_eq!(models[&1], "gemini-3.8-flash-high");
        // Older builds have no field 21.
        assert_eq!(models[&2], "gemini-3.8-flash-n");
        assert_eq!(models[&3], "gemini-4-argon");
        assert_eq!(models[&4], "gemini-4-argon");
        assert_eq!(models[&5], "gemini-4-argon");
    }

    #[test]
    fn reads_committed_wal_and_returns_promptly_for_an_exclusive_writer() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let conn = write_test_database(&path, &[(1, 0, "gemini-4-argon")]);
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        let data = GenerationMetadata {
            response: Some(ResponseMetadata {
                model: "gemini-3.8-flash-tiered".into(),
            }),
        }
        .encode_to_vec();
        conn.execute("UPDATE gen_metadata SET data=?1 WHERE idx=0", [data])
            .unwrap();
        assert!(path.with_extension("db-wal").exists());
        assert_eq!(
            read_models(&path, &[1]).unwrap()[&1],
            "gemini-3.8-flash-tiered"
        );
        conn.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode=DELETE;
                            BEGIN EXCLUSIVE;",
        )
        .unwrap();
        let start = std::time::Instant::now();
        assert!(read_models(&path, &[1]).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
        conn.execute_batch("ROLLBACK").unwrap();
    }

    #[test]
    fn missing_database_is_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir
            .path()
            .join("brain/session/.system_generated/logs/transcript_full.jsonl");
        assert!(generations_for_transcript(&transcript, &[1])
            .unwrap()
            .is_empty());
        assert!(!dir.path().join("conversations").exists());
    }

    #[test]
    fn reads_first_token_and_streaming_durations_without_hiding_the_model() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let conn = write_test_database(
            &path,
            &[
                (1, 0, "gemini-4-argon"),
                (2, 1, "gemini-4-argon"),
                (3, 2, "gemini-4-argon"),
                (4, 3, "gemini-4-argon"),
            ],
        );
        // Values taken from a real claude-opus generation: 2.799 s wait, 1.722 s stream.
        set_test_generation(&conn, 0, "gemini-4-argon", &test_timing(2799, 1722));
        // Only the wait recorded: no total to compare against, so no timing.
        let mut wait_only = Vec::new();
        prost::encoding::message::encode(
            11,
            &DurationValue {
                seconds: 3,
                nanos: 0,
            },
            &mut wait_only,
        );
        set_test_generation(&conn, 1, "gemini-4-argon", &wait_only);
        // Field 11 as a varint (wrong wire type) must not hide the model.
        set_test_generation(&conn, 2, "gemini-4-argon", b"\x58\x07");
        let got = read_generations(&path, &[1, 2, 3, 4]).unwrap();
        assert_eq!(
            got[&1].timing,
            Some(Timing {
                latency_ms: 4521,
                first_token_ms: 2799,
            })
        );
        for step in [2, 3, 4] {
            assert_eq!(got[&step].model.as_deref(), Some("gemini-4-argon"));
            assert_eq!(got[&step].timing, None, "step {step}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn does_not_follow_database_symlinks_outside_the_profile() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = outside.path().join("session.db");
        write_test_database(&path, &[(1, 0, "gemini-4-argon")]);
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        std::os::unix::fs::symlink(&path, dir.path().join("conversations/session.db")).unwrap();
        let transcript = dir
            .path()
            .join("brain/session/.system_generated/logs/transcript_full.jsonl");
        assert!(generations_for_transcript(&transcript, &[1]).is_err());
    }

    #[test]
    fn resolves_relocated_conversations_link_and_rejects_escapes_and_broken_links() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        use crate::agy_config::create_dir_link;
        let dir = tempfile::tempdir().unwrap();
        let ext = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let (conv, brain) = (ext.path().join("conversations"), ext.path().join("brain"));
        std::fs::create_dir_all(&conv).unwrap();
        std::fs::create_dir_all(&brain).unwrap();
        let db = write_test_database(&conv.join("sess-1.db"), &[(1, 0, "gemini-4-argon")]);
        set_test_generation(&db, 0, "gemini-4-argon", &test_timing(2100, 1400));
        drop(db);
        create_dir_link(&conv, &dir.path().join("conversations")).unwrap();
        create_dir_link(&brain, &dir.path().join("brain")).unwrap();

        let log = ".system_generated/logs/transcript_full.jsonl";
        let tx = |id: &str| dir.path().join("brain").join(id).join(log);
        let want = Timing {
            latency_ms: 3500,
            first_token_ms: 2100,
        };
        assert_eq!(
            generations_for_transcript(&tx("sess-1"), &[1]).unwrap()[&1].timing,
            Some(want)
        );
        // Escaping directory link inside conversations/ must fail before checking file type.
        create_dir_link(out.path(), &conv.join("escape-dir.db")).unwrap();
        for id in ["bad.id", "escape-dir"] {
            assert!(native_database_path(&tx(id)).is_err());
        }
        #[cfg(unix)]
        {
            let secret = out.path().join("secret.db");
            write_test_database(&secret, &[(1, 0, "gemini-4-argon")]);
            std::os::unix::fs::symlink(&secret, conv.join("escape-file.db")).unwrap();
            std::os::unix::fs::symlink(out.path().join("missing.db"), conv.join("broken-db.db"))
                .unwrap();
            for id in ["escape-file", "broken-db"] {
                assert!(native_database_path(&tx(id)).is_err());
            }
        }
        std::fs::remove_dir_all(&conv).unwrap();
        assert!(native_database_path(&tx("sess-1")).is_err());
    }
}
