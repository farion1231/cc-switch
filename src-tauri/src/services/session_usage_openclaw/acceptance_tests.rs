//! Acceptance tests for the OpenClaw session usage importer.
//!
//! Every test builds a temporary source database and never reads the real
//! `~/.openclaw` directory.

use super::{sync_openclaw_usage_from_path, CURSOR_PREFIX, EFFORT_RULE_VERSION};
use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::scope::Feature;
use crate::services::session_usage::{load_sync_cursors, SyncCursors};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, FileTimes, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use tempfile::TempDir;

const STORE_FILE: &str = "openclaw-agent.sqlite";
const TOP_TS: &str = "2026-12-29T10:00:02.500Z";
const START_MS: i64 = 1_798_538_400_000;
const DONE_MS: i64 = 1_798_538_402_500;

const STORE_SCHEMA: &str = r#"
CREATE TABLE transcript_events (
  session_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  event_json TEXT,
  created_at INTEGER NOT NULL,
  event_zstd BLOB,
  event_utf8_bytes INTEGER CHECK (event_utf8_bytes IS NULL OR event_utf8_bytes >= 0),
  navigation_json TEXT,
  navigation_type TEXT,
  navigation_custom_type TEXT,
  navigation_display INTEGER NOT NULL DEFAULT 0,
  message_role TEXT,
  navigation_last_type TEXT,
  navigation_last_custom_type TEXT,
  navigation_valid INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (session_id, seq),
  CHECK (
    (event_json IS NOT NULL AND event_zstd IS NULL)
    OR (
      event_json IS NULL AND event_zstd IS NOT NULL
      AND event_utf8_bytes IS NOT NULL
      AND event_utf8_bytes BETWEEN 1 AND 4194304
      AND length(event_zstd) BETWEEN 1 AND 4194304
      AND navigation_json IS NOT NULL
    )
  )
) STRICT;
"#;

const OLD_STORE_SCHEMA: &str = r#"
CREATE TABLE transcript_events (
  session_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  event_json TEXT,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (session_id, seq)
);
"#;

struct CursorRow {
    file_path: String,
    last_modified: i64,
    last_line_offset: i64,
    last_byte_offset: Option<i64>,
    parser_state: Option<String>,
    reasoning_effort_synced: i64,
}

fn usage(input: u64, output: u64, cache_read: u64, cache_write: u64, total: u64) -> Value {
    json!({
        "input": input,
        "output": output,
        "cacheRead": cache_read,
        "cacheWrite": cache_write,
        "totalTokens": total,
    })
}

fn assistant_event(
    id: &str,
    provider: &str,
    model: &str,
    tokens: Value,
    stop_reason: &str,
    error_message: Option<&str>,
) -> Value {
    let mut message = json!({
        "role": "assistant",
        "provider": provider,
        "model": model,
        "usage": tokens,
        "stopReason": stop_reason,
        "timestamp": START_MS,
    });
    if let Some(text) = error_message {
        message["errorMessage"] = json!(text);
    }
    json!({
        "type": "message",
        "id": id,
        "timestamp": TOP_TS,
        "message": message,
    })
}

fn assistant_event_without_provider(id: &str, model: &str, stop_reason: &str) -> Value {
    json!({
        "type": "message",
        "id": id,
        "timestamp": TOP_TS,
        "message": {
            "role": "assistant",
            "model": model,
            "usage": usage(0, 0, 0, 0, 0),
            "stopReason": stop_reason,
            "timestamp": START_MS,
        },
    })
}

fn thinking_event(level: &str) -> Value {
    json!({
        "type": "thinking_level_change",
        "timestamp": TOP_TS,
        "thinkingLevel": level,
    })
}

fn store_path(root: &Path, agent: &str) -> PathBuf {
    root.join("agents")
        .join(agent)
        .join("agent")
        .join(STORE_FILE)
}

fn open_store(path: &Path) -> Connection {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let conn = Connection::open(path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
    conn
}

fn create_store(root: &Path, agent: &str) -> (PathBuf, Connection) {
    let path = store_path(root, agent);
    let conn = open_store(&path);
    conn.execute_batch(STORE_SCHEMA).unwrap();
    (path, conn)
}

fn create_old_store(root: &Path, agent: &str) -> (PathBuf, Connection) {
    let path = store_path(root, agent);
    let conn = open_store(&path);
    conn.execute_batch(OLD_STORE_SCHEMA).unwrap();
    (path, conn)
}

fn insert_plain(conn: &Connection, session: &str, seq: i64, event: &Value) {
    insert_plain_raw(conn, session, seq, &event.to_string());
}

fn insert_plain_raw(conn: &Connection, session: &str, seq: i64, raw: &str) {
    conn.execute(
        "INSERT INTO transcript_events (session_id, seq, event_json, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![session, seq, raw, DONE_MS],
    )
    .unwrap();
}

fn insert_plain_at(conn: &Connection, session: &str, seq: i64, event: &Value, created_at: i64) {
    conn.execute(
        "INSERT INTO transcript_events (session_id, seq, event_json, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![session, seq, event.to_string(), created_at],
    )
    .unwrap();
}

fn insert_zstd(conn: &Connection, session: &str, seq: i64, event: &Value) {
    let text = event.to_string();
    let bytes = zstd::stream::encode_all(text.as_bytes(), 3).expect("encode zstd");
    conn.execute(
        "INSERT INTO transcript_events
         (session_id, seq, created_at, event_zstd, event_utf8_bytes, navigation_json)
         VALUES (?1, ?2, ?3, ?4, ?5, '{}')",
        params![session, seq, DONE_MS, bytes, text.len() as i64],
    )
    .unwrap();
}

fn set_mtime(path: &Path, nanos: i64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_nanos(nanos as u64))
        .unwrap();
}

fn cursors(db: &Database) -> Vec<CursorRow> {
    let conn = db.conn.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT file_path, last_modified, last_line_offset, last_byte_offset,
                    parser_state, reasoning_effort_synced
             FROM session_log_sync WHERE file_path LIKE 'openclaw:%'",
        )
        .unwrap();
    stmt.query_map([], |row| {
        Ok(CursorRow {
            file_path: row.get(0)?,
            last_modified: row.get(1)?,
            last_line_offset: row.get(2)?,
            last_byte_offset: row.get(3)?,
            parser_state: row.get(4)?,
            reasoning_effort_synced: row.get(5)?,
        })
    })
    .unwrap()
    .collect::<Result<Vec<_>, _>>()
    .unwrap()
}

fn only_cursor(db: &Database) -> CursorRow {
    let rows = cursors(db);
    assert_eq!(rows.len(), 1, "expected exactly one OpenClaw cursor");
    rows.into_iter().next().unwrap()
}

fn empty_cursors() -> SyncCursors {
    SyncCursors::new()
}

fn sync(
    root: &Path,
    db: &Database,
    cursors: &SyncCursors,
) -> Result<crate::services::session_usage::SessionSyncResult, AppError> {
    sync_openclaw_usage_from_path(root, db, cursors)
}

fn count(db: &Database, sql: &str) -> i64 {
    db.conn
        .lock()
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

/// 把文件修改时间固定为给定的纳秒时间戳。
///
/// 游标里的 mtime 是导入器在打开源库之前采样的；同步结束后再读文件时间并不可靠，
/// Linux 上 SQLite 关闭连接时会合并 WAL 并改写主库或 `-wal` 的 mtime。测试因此
/// 先固定时间，再断言游标等于预期的较大者，与平台无关。
fn set_mtime_nanos(path: &Path, nanos: i64) {
    let file = OpenOptions::new().write(true).open(path).unwrap();
    file.set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_nanos(nanos as u64)))
        .unwrap();
}

fn count_param(db: &Database, sql: &str, value: &str) -> i64 {
    db.conn
        .lock()
        .unwrap()
        .query_row(sql, params![value], |row| row.get(0))
        .unwrap()
}

#[derive(Debug)]
struct RequestRow {
    provider_id: String,
    app_type: String,
    data_source: String,
    model: String,
    pricing_model: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    input_token_semantics: i64,
    status_code: i64,
    error_message: Option<String>,
    latency_ms: i64,
    duration_ms: Option<i64>,
    first_token_ms: Option<i64>,
    created_at: i64,
    reasoning_effort: Option<String>,
    input_cost_usd: String,
    output_cost_usd: String,
    cache_read_cost_usd: String,
    cache_creation_cost_usd: String,
    total_cost_usd: String,
    session_id: Option<String>,
}

fn request_row(db: &Database, request_id: &str) -> Option<RequestRow> {
    let conn = db.conn.lock().unwrap();
    conn.query_row(
        "SELECT provider_id, app_type, data_source, model, pricing_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_token_semantics, status_code, error_message, latency_ms,
                duration_ms, first_token_ms, created_at, reasoning_effort,
                input_cost_usd, output_cost_usd, cache_read_cost_usd,
                cache_creation_cost_usd, total_cost_usd, session_id
         FROM proxy_request_logs WHERE request_id = ?1",
        params![request_id],
        |row| {
            Ok(RequestRow {
                provider_id: row.get(0)?,
                app_type: row.get(1)?,
                data_source: row.get(2)?,
                model: row.get(3)?,
                pricing_model: row.get(4)?,
                input_tokens: row.get(5)?,
                output_tokens: row.get(6)?,
                cache_read_tokens: row.get(7)?,
                cache_creation_tokens: row.get(8)?,
                input_token_semantics: row.get(9)?,
                status_code: row.get(10)?,
                error_message: row.get(11)?,
                latency_ms: row.get(12)?,
                duration_ms: row.get(13)?,
                first_token_ms: row.get(14)?,
                created_at: row.get(15)?,
                reasoning_effort: row.get(16)?,
                input_cost_usd: row.get(17)?,
                output_cost_usd: row.get(18)?,
                cache_read_cost_usd: row.get(19)?,
                cache_creation_cost_usd: row.get(20)?,
                total_cost_usd: row.get(21)?,
                session_id: row.get(22)?,
            })
        },
    )
    .optional()
    .unwrap()
}

fn decimal(value: &str) -> rust_decimal::Decimal {
    value.parse().unwrap()
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn ac1_discovers_stores_ignores_siblings_and_uses_wal_mtime() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_a_path, a_conn) = create_store(root.path(), "a");
    insert_plain(
        &a_conn,
        "s-a",
        0,
        &assistant_event("a1", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );

    let (b_path, b_conn) = create_store(root.path(), "b");
    b_conn
        .execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;")
        .unwrap();
    insert_plain(
        &b_conn,
        "s-b",
        0,
        &assistant_event("b1", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    let wal = b_path.with_extension("sqlite-wal");
    assert!(wal.exists());

    let sibling_path = b_path.with_file_name("openclaw-agent.sqlite.generation-lock.sqlite");
    let sibling = open_store(&sibling_path);
    sibling.execute_batch(STORE_SCHEMA).unwrap();
    insert_plain(
        &sibling,
        "s-sibling",
        0,
        &assistant_event("sibling", "real", "m", usage(9, 9, 0, 0, 18), "stop", None),
    );
    fs::create_dir_all(root.path().join("agents/c")).unwrap();
    let config = root.path().join("openclaw.json");
    fs::write(&config, b"{\"decoy\":true}").unwrap();
    let config_before = fs::read(&config).unwrap();

    // 主库时间较早、WAL 较晚：游标应取较大者。长度也在同步前记录。
    let db_mtime_ns = 1_700_000_000_000_000_000_i64;
    let wal_mtime_ns = db_mtime_ns + 7_000_000_000_000;
    set_mtime_nanos(&b_path, db_mtime_ns);
    set_mtime_nanos(&wal, wal_mtime_ns);
    let b_len_before = fs::metadata(&b_path).unwrap().len() as i64;
    let b_wal_len_before = fs::metadata(&wal).unwrap().len() as i64;

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.files_scanned, 2);
    assert_eq!(result.imported, 2);
    assert_eq!(result.skipped, 0);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.suspected_duplicates, 0);
    assert_eq!(result.deferred_files, 0);
    assert!(request_row(&db, "openclaw:a1").is_some());
    assert!(request_row(&db, "openclaw:b1").is_some());
    assert!(request_row(&db, "openclaw:sibling").is_none());
    assert_eq!(fs::read(&config).unwrap(), config_before);

    let rows = cursors(&db);
    assert_eq!(rows.len(), 2);
    let b_key = format!(
        "{CURSOR_PREFIX}{}",
        b_path.canonicalize().unwrap().display()
    );
    let b_cursor = rows.iter().find(|row| row.file_path == b_key).unwrap();
    assert_eq!(b_cursor.last_modified, wal_mtime_ns);
    assert_eq!(b_cursor.last_line_offset, b_len_before + b_wal_len_before);

    drop(b_conn);
    drop(a_conn);
    Ok(())
}

#[test]
fn ac22_wal_growth_with_same_mtime_is_rescanned() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (path, conn) = create_store(root.path(), "a");
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;")
        .unwrap();
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("first", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    let wal = path.with_extension("sqlite-wal");
    assert!(wal.exists());

    let db_mtime_ns = 1_700_000_000_000_000_000_i64;
    let wal_mtime_ns = db_mtime_ns + 7_000_000_000_000;
    set_mtime_nanos(&path, db_mtime_ns);
    set_mtime_nanos(&wal, wal_mtime_ns);

    let db = Database::memory()?;
    let first = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(first.imported, 1);
    let first_cursor = only_cursor(&db);
    assert_eq!(first_cursor.last_modified, wal_mtime_ns);
    let first_size = first_cursor.last_line_offset;

    insert_plain(
        &conn,
        "s",
        1,
        &assistant_event("second", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    // 只改 WAL 长度、不改 mtime，模拟同一时间片内的连续提交。
    set_mtime_nanos(&path, db_mtime_ns);
    set_mtime_nanos(&wal, wal_mtime_ns);

    let second = sync(root.path(), &db, &load_sync_cursors(&db)?)?;
    assert_eq!(second.imported, 1);
    assert!(request_row(&db, "openclaw:second").is_some());
    let second_cursor = only_cursor(&db);
    assert!(
        second_cursor.last_line_offset > first_size,
        "cursor size must include WAL growth: {} -> {}",
        first_size,
        second_cursor.last_line_offset
    );
    drop(conn);
    Ok(())
}

#[test]
fn ac2_imports_plain_and_zstd_events() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event(
            "plain",
            "real",
            "m",
            usage(1000, 100, 200, 50, 1350),
            "stop",
            None,
        ),
    );
    insert_zstd(
        &conn,
        "s",
        1,
        &assistant_event(
            "zstd",
            "real",
            "m",
            usage(1000, 100, 200, 50, 1350),
            "stop",
            None,
        ),
    );
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 2);
    assert_eq!(result.skipped, 0);
    for id in ["plain", "zstd"] {
        let row = request_row(&db, &format!("openclaw:{id}")).unwrap();
        assert_eq!(row.provider_id, "real");
        assert_eq!(row.input_tokens, 1000);
        assert_eq!(row.output_tokens, 100);
        assert_eq!(row.cache_read_tokens, 200);
        assert_eq!(row.cache_creation_tokens, 50);
    }
    Ok(())
}

#[test]
fn ac3_counts_real_calls_and_excludes_synthetic_or_missing_provider() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event(
            "real-token",
            "real",
            "m",
            usage(1, 1, 0, 0, 2),
            "stop",
            None,
        ),
    );
    insert_plain(
        &conn,
        "s",
        1,
        &assistant_event(
            "synthetic",
            "openclaw",
            "m",
            usage(10, 10, 0, 0, 20),
            "stop",
            None,
        ),
    );
    insert_plain(
        &conn,
        "s",
        2,
        &assistant_event("zero-stop", "real", "m", usage(0, 0, 0, 0, 0), "stop", None),
    );
    insert_plain(
        &conn,
        "s",
        3,
        &assistant_event(
            "zero-tool",
            "real",
            "m",
            usage(0, 0, 0, 0, 0),
            "toolUse",
            None,
        ),
    );
    insert_plain(
        &conn,
        "s",
        4,
        &assistant_event(
            "zero-error",
            "real",
            "m",
            usage(0, 0, 0, 0, 0),
            "error",
            Some("boom"),
        ),
    );
    insert_plain(
        &conn,
        "s",
        5,
        &assistant_event(
            "zero-aborted",
            "real",
            "m",
            usage(0, 0, 0, 0, 0),
            "aborted",
            Some("stopped"),
        ),
    );
    insert_plain(
        &conn,
        "s",
        6,
        &assistant_event_without_provider("missing-provider", "m", "stop"),
    );
    insert_plain(
        &conn,
        "s",
        7,
        &json!({"type":"compaction","timestamp":TOP_TS,"usage":usage(10,10,0,0,20)}),
    );
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 5);
    assert_eq!(result.skipped, 2);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(request_row(&db, "openclaw:synthetic").is_none());
    assert!(request_row(&db, "openclaw:missing-provider").is_none());
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM proxy_request_logs WHERE provider_id = '_openclaw_session'"
        ),
        0
    );
    for (id, status) in [
        ("zero-stop", 200),
        ("zero-tool", 200),
        ("zero-error", 500),
        ("zero-aborted", 499),
    ] {
        let row = request_row(&db, &format!("openclaw:{id}")).unwrap();
        assert_eq!(row.status_code, status, "{id}");
        assert_eq!(row.input_tokens, 0);
        assert_eq!(row.total_cost_usd, "0");
    }
    Ok(())
}

#[test]
fn ac4_forked_event_dedupes_and_rerun_skips_both() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    let event = assistant_event("shared", "real", "m", usage(1, 1, 0, 0, 2), "stop", None);
    insert_plain(&conn, "session-a", 0, &event);
    insert_plain(&conn, "session-b", 0, &event);
    drop(conn);

    let db = Database::memory()?;
    let first = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(first.imported, 1);
    assert_eq!(first.skipped, 1);
    assert_eq!(
        count_param(
            &db,
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
            "openclaw:shared"
        ),
        1
    );
    assert_eq!(
        count_param(
            &db,
            "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id = ?1",
            "openclaw:shared"
        ),
        1
    );

    let second = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(second.imported, 0);
    assert_eq!(second.skipped, 2);
    Ok(())
}

#[test]
fn ac5_maps_fresh_tokens_and_clamps_large_values() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event(
            "normal",
            "real",
            "m",
            usage(1000, 100, 200, 50, 1350),
            "stop",
            None,
        ),
    );
    insert_plain(
        &conn,
        "s",
        1,
        &assistant_event(
            "clamp",
            "real",
            "m",
            usage(4_294_967_306, 1, 0, 0, 4_294_967_307),
            "stop",
            None,
        ),
    );
    insert_plain(
        &conn,
        "s",
        2,
        &assistant_event(
            "mismatch",
            "real",
            "m",
            usage(10, 20, 30, 40, 999),
            "stop",
            None,
        ),
    );
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 3);
    let normal = request_row(&db, "openclaw:normal").unwrap();
    assert_eq!(normal.input_tokens, 1000);
    assert_eq!(normal.output_tokens, 100);
    assert_eq!(normal.cache_read_tokens, 200);
    assert_eq!(normal.cache_creation_tokens, 50);
    assert_eq!(normal.input_token_semantics, 2);
    assert_eq!(
        request_row(&db, "openclaw:clamp").unwrap().input_tokens,
        u32::MAX as i64
    );
    let mismatch = request_row(&db, "openclaw:mismatch").unwrap();
    assert_eq!(
        (
            mismatch.input_tokens,
            mismatch.output_tokens,
            mismatch.cache_read_tokens,
            mismatch.cache_creation_tokens
        ),
        (10, 20, 30, 40)
    );
    Ok(())
}

#[test]
fn ac6_rerun_after_cursor_delete_is_idempotent() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    for seq in 0..3 {
        insert_plain(
            &conn,
            "s",
            seq,
            &assistant_event(
                &format!("e{seq}"),
                "real",
                "m",
                usage(1, 1, 0, 0, 2),
                "stop",
                None,
            ),
        );
    }
    drop(conn);

    let db = Database::memory()?;
    let first = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(first.imported, 3);
    let detail = count(
        &db,
        "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id LIKE 'openclaw:%'",
    );
    let ledger = count(
        &db,
        "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'openclaw_session'",
    );
    db.conn
        .lock()
        .unwrap()
        .execute(
            "DELETE FROM session_log_sync WHERE file_path LIKE 'openclaw:%'",
            [],
        )
        .unwrap();

    let second = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(second.imported, 0);
    assert_eq!(second.skipped, 3);
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id LIKE 'openclaw:%'"
        ),
        detail
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'openclaw_session'"
        ),
        ledger
    );
    Ok(())
}

#[test]
fn ac7_incremental_scan_and_fast_path_does_not_open_database() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("e0", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(
        &conn,
        "s",
        1,
        &assistant_event("e1", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);

    let db = Database::memory()?;
    sync(root.path(), &db, &empty_cursors())?;
    let first = only_cursor(&db);
    let state: Value = serde_json::from_str(first.parser_state.as_deref().unwrap()).unwrap();
    assert_eq!(state["sessions"]["s"]["next_seq"].as_i64(), Some(2));

    let conn = Connection::open(&path).unwrap();
    insert_plain(
        &conn,
        "s",
        2,
        &assistant_event("e2", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(
        &conn,
        "s",
        3,
        &assistant_event("e3", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);
    let second = sync(root.path(), &db, &load_sync_cursors(&db)?)?;
    assert_eq!(second.imported, 2);
    let cursor = only_cursor(&db);
    let state: Value = serde_json::from_str(cursor.parser_state.as_deref().unwrap()).unwrap();
    assert_eq!(state["sessions"]["s"]["next_seq"].as_i64(), Some(4));

    // Same-size replacement with a decoy event; force next_seq to 0 so an
    // incorrect open would import the decoy.
    let replacement = path.with_extension("replacement.sqlite");
    fs::copy(&path, &replacement).unwrap();
    let replacement_conn = Connection::open(&replacement).unwrap();
    let (session, seq, original): (String, i64, String) = replacement_conn
        .query_row(
            "SELECT session_id, seq, event_json FROM transcript_events
             WHERE event_json IS NOT NULL ORDER BY session_id, seq LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    let decoy = assistant_event(
        "decoy-fast-path",
        "real",
        "m",
        usage(7, 7, 0, 0, 14),
        "stop",
        None,
    )
    .to_string();
    let padded = format!(
        "{decoy}{}",
        " ".repeat(original.len().saturating_sub(decoy.len()))
    );
    replacement_conn
        .execute(
            "UPDATE transcript_events SET event_json = ?1 WHERE session_id = ?2 AND seq = ?3",
            params![padded, session, seq],
        )
        .unwrap();
    drop(replacement_conn);
    assert_eq!(
        fs::metadata(&replacement).unwrap().len() as i64,
        cursor.last_line_offset
    );
    fs::copy(&replacement, &path).unwrap();
    set_mtime(&path, cursor.last_modified);
    let mut state: Value = serde_json::from_str(cursor.parser_state.as_deref().unwrap()).unwrap();
    state["sessions"]["s"]["next_seq"] = json!(0);
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE session_log_sync SET parser_state = ?1 WHERE file_path = ?2",
            params![state.to_string(), cursor.file_path],
        )
        .unwrap();

    let third = sync(root.path(), &db, &load_sync_cursors(&db)?)?;
    assert_eq!(
        third.imported, 0,
        "fast path must not open the source database"
    );
    assert!(request_row(&db, "openclaw:decoy-fast-path").is_none());
    Ok(())
}

#[test]
fn ac8_maps_status_and_redacts_error_message() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    for (seq, (id, stop)) in [
        ("stop", "stop"),
        ("tool", "toolUse"),
        ("length", "length"),
        ("unknown", "something-new"),
        ("timeout", "timeout"),
    ]
    .into_iter()
    .enumerate()
    {
        insert_plain(
            &conn,
            "s",
            seq as i64,
            &assistant_event(id, "real", "m", usage(1, 1, 0, 0, 2), stop, None),
        );
    }
    let secret = "sk-ABCDEFGHIJKLMNOPQRSTUVWXYZ012345";
    let long = format!("failed with {secret} and {}", "x".repeat(400));
    insert_plain(
        &conn,
        "s",
        10,
        &assistant_event(
            "error-redacted",
            "real",
            "m",
            usage(0, 0, 0, 0, 0),
            "error",
            Some(&long),
        ),
    );
    insert_plain(
        &conn,
        "s",
        11,
        &assistant_event(
            "aborted",
            "real",
            "m",
            usage(0, 0, 0, 0, 0),
            "aborted",
            Some("stopped"),
        ),
    );
    insert_plain(
        &conn,
        "s",
        12,
        &assistant_event(
            "empty-error",
            "real",
            "m",
            usage(0, 0, 0, 0, 0),
            "error",
            Some(""),
        ),
    );
    insert_plain(
        &conn,
        "s",
        13,
        &assistant_event(
            "success-with-error",
            "real",
            "m",
            usage(1, 1, 0, 0, 2),
            "stop",
            Some("old"),
        ),
    );
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 9);
    assert_eq!(request_row(&db, "openclaw:stop").unwrap().status_code, 200);
    assert_eq!(request_row(&db, "openclaw:tool").unwrap().status_code, 200);
    assert_eq!(
        request_row(&db, "openclaw:length").unwrap().status_code,
        200
    );
    assert_eq!(
        request_row(&db, "openclaw:unknown").unwrap().status_code,
        200
    );
    let timeout = request_row(&db, "openclaw:timeout").unwrap();
    assert_eq!(timeout.status_code, 504);
    assert_eq!(timeout.error_message.as_deref(), Some("timeout"));
    assert_eq!(
        request_row(&db, "openclaw:aborted").unwrap().status_code,
        499
    );
    assert_eq!(
        request_row(&db, "openclaw:error-redacted")
            .unwrap()
            .status_code,
        500
    );

    let redacted = request_row(&db, "openclaw:error-redacted")
        .unwrap()
        .error_message
        .unwrap();
    assert!(redacted.contains("[REDACTED]"), "{redacted}");
    assert!(
        !redacted.contains(secret),
        "secret must not survive: {redacted}"
    );
    assert!(redacted.chars().count() <= 300);
    assert_eq!(
        request_row(&db, "openclaw:empty-error")
            .unwrap()
            .error_message
            .as_deref(),
        Some("error")
    );
    assert!(request_row(&db, "openclaw:success-with-error")
        .unwrap()
        .error_message
        .is_none());
    Ok(())
}

#[test]
fn ac18_superseded_copy_is_not_billed() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("original", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    let mut copy = assistant_event("copy", "real", "m", usage(1, 1, 0, 0, 2), "stop", None);
    copy["supersedesEntryId"] = json!("original");
    insert_plain(&conn, "s", 1, &copy);
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 1);
    assert_eq!(result.skipped, 1);
    assert!(request_row(&db, "openclaw:original").is_some());
    assert!(request_row(&db, "openclaw:copy").is_none());
    Ok(())
}

#[test]
fn ac19_compaction_attempt_is_billed() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    let compaction = json!({
        "type": "custom",
        "customType": "openclaw.compaction-attempt",
        "id": "compaction-1",
        "timestamp": TOP_TS,
        "data": {
            "provider": "real",
            "model": "m",
            "usage": usage(10, 5, 0, 0, 15),
            "timestamp": DONE_MS - 2_000,
            "durationMs": 5_660
        }
    });
    insert_plain(&conn, "s", 0, &compaction);
    let compaction_without_duration = json!({
        "type": "custom",
        "customType": "openclaw.compaction-attempt",
        "id": "compaction-2",
        "timestamp": TOP_TS,
        "data": {
            "provider": "real",
            "model": "m",
            "usage": usage(2, 1, 0, 0, 3),
            "timestamp": DONE_MS - 1_000
        }
    });
    insert_plain(&conn, "s", 1, &compaction_without_duration);
    let other = json!({
        "type": "custom",
        "customType": "other",
        "id": "other",
        "timestamp": TOP_TS,
        "data": "not-an-object"
    });
    insert_plain(&conn, "s", 2, &other);
    let malformed = json!({
        "type": "custom",
        "customType": "openclaw.compaction-attempt",
        "id": "malformed",
        "timestamp": TOP_TS,
        "data": "not-an-object"
    });
    insert_plain(&conn, "s", 3, &malformed);
    let missing_data = json!({
        "type": "custom",
        "customType": "openclaw.compaction-attempt",
        "id": "missing-data",
        "timestamp": TOP_TS
    });
    insert_plain(&conn, "s", 4, &missing_data);
    let missing_timestamp = json!({
        "type": "custom",
        "customType": "openclaw.compaction-attempt",
        "id": "missing-timestamp",
        "timestamp": TOP_TS,
        "data": {
            "provider": "real",
            "model": "m",
            "usage": usage(3, 2, 0, 0, 5),
            "durationMs": 1_000
        }
    });
    insert_plain(&conn, "s", 5, &missing_timestamp);
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 3);
    assert_eq!(result.skipped, 2);
    let row = request_row(&db, "openclaw:compaction-1").unwrap();
    assert_eq!(row.provider_id, "real");
    assert_eq!(row.model, "m");
    assert_eq!(row.status_code, 200);
    assert!(row.error_message.is_none());
    assert_eq!(row.input_tokens, 10);
    assert_eq!(row.output_tokens, 5);
    assert_eq!(row.latency_ms, 5_660);
    assert_eq!(row.duration_ms, Some(5_660));
    assert_eq!(row.created_at, (DONE_MS - 2_000) / 1000);
    assert_eq!(row.reasoning_effort, None);
    let without_duration = request_row(&db, "openclaw:compaction-2").unwrap();
    assert_eq!(without_duration.latency_ms, 0);
    assert_eq!(without_duration.duration_ms, None);
    assert_eq!(without_duration.created_at, (DONE_MS - 1_000) / 1000);
    let missing_timestamp = request_row(&db, "openclaw:missing-timestamp").unwrap();
    assert_eq!(missing_timestamp.latency_ms, 1_000);
    assert_eq!(missing_timestamp.duration_ms, Some(1_000));
    assert_eq!(missing_timestamp.created_at, DONE_MS / 1000);
    assert!(request_row(&db, "openclaw:other").is_none());
    assert!(request_row(&db, "openclaw:malformed").is_none());
    assert!(request_row(&db, "openclaw:missing-data").is_none());
    Ok(())
}

#[test]
fn ac20_duration_ms_preferred_over_timestamp_delta() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    let mut message_duration = assistant_event(
        "message-duration",
        "real",
        "m",
        usage(1, 1, 0, 0, 2),
        "stop",
        None,
    );
    message_duration["message"]["durationMs"] = json!(5_660);
    insert_plain(&conn, "s", 0, &message_duration);

    let mut event_duration = assistant_event(
        "event-duration",
        "real",
        "m",
        usage(1, 1, 0, 0, 2),
        "stop",
        None,
    );
    event_duration["durationMs"] = json!(7_501);
    insert_plain(&conn, "s", 1, &event_duration);

    let mut invalid_duration = assistant_event(
        "invalid-duration",
        "real",
        "m",
        usage(1, 1, 0, 0, 2),
        "stop",
        None,
    );
    invalid_duration["message"]["durationMs"] = json!(-1);
    insert_plain(&conn, "s", 2, &invalid_duration);
    let mut event_fallback = assistant_event(
        "event-fallback",
        "real",
        "m",
        usage(1, 1, 0, 0, 2),
        "stop",
        None,
    );
    event_fallback["message"]["durationMs"] = json!(-1);
    event_fallback["durationMs"] = json!(7_501);
    insert_plain(&conn, "s", 3, &event_fallback);
    let mut both_durations = assistant_event(
        "both-durations",
        "real",
        "m",
        usage(1, 1, 0, 0, 2),
        "stop",
        None,
    );
    both_durations["message"]["durationMs"] = json!(3_000);
    both_durations["durationMs"] = json!(9_000);
    insert_plain(&conn, "s", 4, &both_durations);
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 5);
    let message_row = request_row(&db, "openclaw:message-duration").unwrap();
    assert_eq!(message_row.latency_ms, 5_660);
    assert_eq!(message_row.duration_ms, Some(5_660));
    let event_row = request_row(&db, "openclaw:event-duration").unwrap();
    assert_eq!(event_row.latency_ms, 7_501);
    assert_eq!(event_row.duration_ms, Some(7_501));
    let invalid_row = request_row(&db, "openclaw:invalid-duration").unwrap();
    assert_eq!(invalid_row.latency_ms, DONE_MS - START_MS);
    assert_eq!(invalid_row.duration_ms, Some(DONE_MS - START_MS));
    let event_fallback = request_row(&db, "openclaw:event-fallback").unwrap();
    assert_eq!(event_fallback.latency_ms, 7_501);
    assert_eq!(event_fallback.duration_ms, Some(7_501));
    let both_durations = request_row(&db, "openclaw:both-durations").unwrap();
    assert_eq!(both_durations.latency_ms, 3_000);
    assert_eq!(both_durations.duration_ms, Some(3_000));
    Ok(())
}

#[test]
fn ac21_source_cost_is_preserved() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    let mut billed = assistant_event(
        "billed",
        "real",
        "known-model",
        usage(1000, 100, 200, 50, 1350),
        "stop",
        None,
    );
    billed["message"]["usage"]["cost"] = json!({
        "input": "0.2",
        "output": "0.22",
        "total": "0.42"
    });
    insert_plain(&conn, "s", 0, &billed);

    let mut fallback = assistant_event(
        "fallback",
        "real",
        "known-model",
        usage(1000, 100, 200, 50, 1350),
        "stop",
        None,
    );
    fallback["message"]["usage"]["cost"] = json!({"total": 0});
    insert_plain(&conn, "s", 1, &fallback);
    let mut billed_peak = assistant_event(
        "billed-peak",
        "real",
        "deepseek-v4.1-flash",
        usage(1000, 100, 200, 50, 1350),
        "stop",
        None,
    );
    billed_peak["message"]["usage"]["cost"] = json!({"total": "0.42"});
    insert_plain(&conn, "s", 2, &billed_peak);
    drop(conn);

    let db = Database::memory()?;
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO model_pricing
                (model_id, display_name, input_cost_per_million, output_cost_per_million,
                 cache_read_cost_per_million, cache_creation_cost_per_million)
             VALUES ('known-model', 'Test', '1', '2', '0.5', '1')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
             VALUES ('openclaw-peak', 'openclaw', 'openclaw-peak',
                     '{\"url\":\"https://api.deepseek.com\",\"m\":\"deepseek-v4.1-flash\"}', '{}')",
            [],
        )
        .unwrap();
    }
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 3);

    let billed = request_row(&db, "openclaw:billed").unwrap();
    assert_eq!(decimal(&billed.input_cost_usd), decimal("0.2"));
    assert_eq!(decimal(&billed.output_cost_usd), decimal("0.22"));
    assert_eq!(decimal(&billed.cache_read_cost_usd), decimal("0"));
    assert_eq!(decimal(&billed.cache_creation_cost_usd), decimal("0"));
    assert_eq!(decimal(&billed.total_cost_usd), decimal("0.42"));

    let fallback = request_row(&db, "openclaw:fallback").unwrap();
    assert_eq!(decimal(&fallback.input_cost_usd), decimal("0.001"));
    assert_eq!(decimal(&fallback.output_cost_usd), decimal("0.0002"));
    assert_eq!(decimal(&fallback.total_cost_usd), decimal("0.00135"));

    let billed_peak = request_row(&db, "openclaw:billed-peak").unwrap();
    assert_eq!(decimal(&billed_peak.total_cost_usd), decimal("0.42"));
    let pricing_tier: Option<String> = db
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT pricing_tier FROM proxy_request_logs WHERE request_id = 'openclaw:billed-peak'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pricing_tier, None);
    Ok(())
}

#[test]
fn ac9_prices_known_unknown_and_route_prefixed_models() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event(
            "known",
            "real",
            "known-model",
            usage(1000, 100, 200, 50, 1350),
            "stop",
            None,
        ),
    );
    insert_plain(
        &conn,
        "s",
        1,
        &assistant_event(
            "unknown",
            "real",
            "unknown-model",
            usage(1000, 100, 200, 50, 1350),
            "stop",
            None,
        ),
    );
    insert_plain(
        &conn,
        "s",
        2,
        &assistant_event(
            "prefixed",
            "real",
            "cc-router:deepseek-chat",
            usage(1000, 100, 200, 50, 1350),
            "stop",
            None,
        ),
    );
    drop(conn);

    let db = Database::memory()?;
    {
        let conn = db.conn.lock().unwrap();
        for model in ["known-model", "deepseek-chat"] {
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing
                 (model_id, display_name, input_cost_per_million, output_cost_per_million,
                  cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES (?1, ?1, '1', '2', '0.5', '1')",
                params![model],
            )
            .unwrap();
        }
    }
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 3);
    for id in ["known", "prefixed"] {
        let row = request_row(&db, &format!("openclaw:{id}")).unwrap();
        assert_eq!(decimal(&row.input_cost_usd), decimal("0.001"));
        assert_eq!(decimal(&row.output_cost_usd), decimal("0.0002"));
        assert_eq!(decimal(&row.cache_read_cost_usd), decimal("0.0001"));
        assert_eq!(decimal(&row.cache_creation_cost_usd), decimal("0.00005"));
        assert_eq!(decimal(&row.total_cost_usd), decimal("0.00135"));
    }
    let unknown = request_row(&db, "openclaw:unknown").unwrap();
    for cost in [
        &unknown.input_cost_usd,
        &unknown.output_cost_usd,
        &unknown.cache_read_cost_usd,
        &unknown.cache_creation_cost_usd,
        &unknown.total_cost_usd,
    ] {
        assert_eq!(decimal(cost), decimal("0"));
    }
    assert_eq!(
        request_row(&db, "openclaw:prefixed")
            .unwrap()
            .pricing_model
            .as_deref(),
        Some("deepseek-chat")
    );
    assert_eq!(
        request_row(&db, "openclaw:known").unwrap().pricing_model,
        None
    );
    Ok(())
}

#[test]
fn ac10_measures_latency_and_falls_back_to_source_created_at() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("normal", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    let mut no_start = assistant_event("no-start", "real", "m", usage(1, 1, 0, 0, 2), "stop", None);
    no_start["message"]
        .as_object_mut()
        .unwrap()
        .remove("timestamp");
    insert_plain(&conn, "s", 1, &no_start);
    let mut no_top = assistant_event("no-top", "real", "m", usage(1, 1, 0, 0, 2), "stop", None);
    no_top.as_object_mut().unwrap().remove("timestamp");
    insert_plain(&conn, "s", 2, &no_top);
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 3);
    let normal = request_row(&db, "openclaw:normal").unwrap();
    assert_eq!(normal.latency_ms, DONE_MS - START_MS);
    assert_eq!(normal.duration_ms, Some(DONE_MS - START_MS));
    assert_eq!(normal.first_token_ms, None);
    assert_eq!(normal.created_at, DONE_MS / 1000);
    let no_start = request_row(&db, "openclaw:no-start").unwrap();
    assert_eq!(no_start.latency_ms, 0);
    assert_eq!(no_start.duration_ms, None);
    assert_eq!(
        request_row(&db, "openclaw:no-top").unwrap().created_at,
        DONE_MS / 1000
    );
    Ok(())
}

#[test]
fn ac11_derives_reasoning_effort_per_session() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(&conn, "s1", 0, &thinking_event("high"));
    insert_plain(
        &conn,
        "s1",
        1,
        &assistant_event("a", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(&conn, "s1", 2, &thinking_event("off"));
    insert_plain(
        &conn,
        "s1",
        3,
        &assistant_event("b", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(&conn, "s1", 4, &thinking_event("unknown"));
    insert_plain(
        &conn,
        "s1",
        5,
        &assistant_event("c", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(
        &conn,
        "s2",
        0,
        &json!({"type":"thinking_level_change","timestamp":TOP_TS,"level":"medium"}),
    );
    insert_plain(
        &conn,
        "s2",
        1,
        &assistant_event("d", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(
        &conn,
        "s3",
        0,
        &assistant_event("e", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(&conn, "s4", 0, &thinking_event("adaptive"));
    insert_plain(
        &conn,
        "s4",
        1,
        &assistant_event("f", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 6);
    assert_eq!(
        request_row(&db, "openclaw:a")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    assert_eq!(
        request_row(&db, "openclaw:b")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("none")
    );
    assert_eq!(
        request_row(&db, "openclaw:c").unwrap().reasoning_effort,
        None
    );
    assert_eq!(
        request_row(&db, "openclaw:d")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("medium")
    );
    assert_eq!(
        request_row(&db, "openclaw:e").unwrap().reasoning_effort,
        None
    );
    assert_eq!(
        request_row(&db, "openclaw:f")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("adaptive")
    );

    Ok(())
}

#[test]
fn ac11_restores_level_on_incremental_scan() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (path, conn) = create_store(root.path(), "a");
    insert_plain(&conn, "s1", 0, &thinking_event("high"));
    insert_plain(
        &conn,
        "s1",
        1,
        &assistant_event("a", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);

    let db = Database::memory()?;
    let first = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(first.imported, 1);
    assert_eq!(
        request_row(&db, "openclaw:a")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );

    let conn = Connection::open(&path).unwrap();
    insert_plain(
        &conn,
        "s1",
        2,
        &assistant_event("b", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);

    let second = sync(root.path(), &db, &load_sync_cursors(&db)?)?;
    assert_eq!(second.imported, 1);
    assert_eq!(
        request_row(&db, "openclaw:b")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    let state: Value =
        serde_json::from_str(only_cursor(&db).parser_state.as_deref().unwrap()).unwrap();
    assert_eq!(state["sessions"]["s1"]["level"].as_str(), Some("high"));
    Ok(())
}

#[test]
fn ac11_ev_migration_backfills_reasoning_effort() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(&conn, "s", 0, &thinking_event("high"));
    insert_plain(
        &conn,
        "s",
        1,
        &assistant_event("a", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);

    let db = Database::memory()?;
    sync(root.path(), &db, &empty_cursors())?;
    let mut state: Value =
        serde_json::from_str(only_cursor(&db).parser_state.as_deref().unwrap()).unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE proxy_request_logs SET reasoning_effort = NULL WHERE request_id = 'openclaw:a'",
            [],
        )
        .unwrap();
        // 模拟升级前的规则版本，验证 1 -> 2 会触发全量补录。
        state["ev"] = json!(1);
        conn.execute(
            "UPDATE session_log_sync SET parser_state = ?1 WHERE file_path LIKE 'openclaw:%'",
            params![state.to_string()],
        )
        .unwrap();
    }
    let second = sync(root.path(), &db, &load_sync_cursors(&db)?)?;
    assert_eq!(second.imported, 0);
    assert_eq!(
        request_row(&db, "openclaw:a")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    let state: Value =
        serde_json::from_str(only_cursor(&db).parser_state.as_deref().unwrap()).unwrap();
    assert_eq!(state["ev"].as_i64(), Some(EFFORT_RULE_VERSION as i64));
    Ok(())
}

#[test]
fn ac12_other_app_rows_and_cursors_are_untouched_and_gate_is_closed() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("a", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);

    let db = Database::memory()?;
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO proxy_request_logs
             (request_id, provider_id, app_type, model, input_tokens, output_tokens,
              input_cost_usd, output_cost_usd, total_cost_usd, latency_ms, status_code,
              created_at, data_source)
             VALUES ('zcode:other', 'zcode-provider', 'zcode', 'zcode-model',
                     11, 22, '0.5', '0.25', '0.75', 100, 200, 1700000000, 'zcode_session')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES ('zcode_session', 'zcode:other', 'zcode:other', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_log_sync
             (file_path, last_modified, last_line_offset, last_synced_at, parser_state, reasoning_effort_synced)
             VALUES ('zcode:other', 123, 456, 789, '{\"v\":1}', 1)",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER reject_other_update BEFORE UPDATE ON proxy_request_logs
             WHEN OLD.app_type <> 'openclaw'
             BEGIN SELECT RAISE(ABORT, 'other app row updated'); END;
             CREATE TRIGGER reject_other_delete BEFORE DELETE ON proxy_request_logs
             WHEN OLD.app_type <> 'openclaw'
             BEGIN SELECT RAISE(ABORT, 'other app row deleted'); END;",
        )
        .unwrap();
    }

    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 1);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(request_row(&db, "openclaw:a").unwrap().app_type, "openclaw");
    assert_eq!(
        request_row(&db, "openclaw:a").unwrap().data_source,
        "openclaw_session"
    );
    let conn = db.conn.lock().unwrap();
    let (input, output, total): (String, String, String) = conn
        .query_row(
            "SELECT input_cost_usd, output_cost_usd, total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'zcode:other'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (input.as_str(), output.as_str(), total.as_str()),
        ("0.5", "0.25", "0.75")
    );
    let other: (i64, i64, String, i64) = conn
        .query_row(
            "SELECT last_modified, last_line_offset, parser_state, reasoning_effort_synced
             FROM session_log_sync WHERE file_path = 'zcode:other'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(other, (123, 456, "{\"v\":1}".to_string(), 1));
    drop(conn);

    let _scope = crate::scope::enable_only_for_test(&[AppType::Claude]);
    assert!(!Feature::Usage.enabled_for(&AppType::OpenClaw));
    Ok(())
}

#[test]
fn ac15_read_only_sync_does_not_change_source_files() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("a", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);
    let config = root.path().join("openclaw.json");
    fs::write(&config, b"{\"keep\":true}").unwrap();
    let db_before = fs::read(&path).unwrap();
    let config_before = fs::read(&config).unwrap();

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 1);
    assert_eq!(fs::read(&path).unwrap(), db_before);
    assert_eq!(fs::read(&config).unwrap(), config_before);
    Ok(())
}

#[test]
fn ac16_boundary_cases() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let db = Database::memory()?;
    let missing = sync(&root.path().join("missing"), &db, &empty_cursors())?;
    assert_eq!(missing.files_scanned, 0);
    assert_eq!(missing.imported, 0);
    assert!(missing.errors.is_empty());

    let root2 = TempDir::new().unwrap();
    open_store(&store_path(root2.path(), "a"));
    let db2 = Database::memory()?;
    let result = sync(root2.path(), &db2, &empty_cursors())?;
    assert_eq!(result.files_scanned, 1);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(cursors(&db2).is_empty());

    let root3 = TempDir::new().unwrap();
    let (_path, conn) = create_store(root3.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("good", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    conn.execute(
        "INSERT INTO transcript_events
         (session_id, seq, created_at, event_zstd, event_utf8_bytes, navigation_json)
         VALUES ('s', 1, ?1, X'00FF00', 3, '{}')",
        params![DONE_MS],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO transcript_events (session_id, seq, event_json, created_at)
         VALUES ('s', 2, CAST(X'FF' AS TEXT), ?1)",
        params![DONE_MS],
    )
    .unwrap();
    insert_plain(
        &conn,
        "s",
        3,
        &assistant_event("good2", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);
    let db3 = Database::memory()?;
    let result = sync(root3.path(), &db3, &empty_cursors())?;
    assert_eq!(result.imported, 2);
    assert_eq!(result.skipped, 2);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(only_cursor(&db3).last_byte_offset, None);

    let root4 = TempDir::new().unwrap();
    let (_path, conn) = create_store(root4.path(), "a");
    let raw = r#"{"type":"message","timestamp":"2026-12-29T10:00:02.500Z","message":{"role":"assistant","provider":"real","model":"m","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2},"stopReason":"stop","timestamp":1792994902500}}"#;
    let spaced = format!("  {raw}  ");
    let reordered = r#"{"message":{"role":"assistant","provider":"real","model":"m","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2},"stopReason":"stop","timestamp":1792994902500},"timestamp":"2026-12-29T10:00:02.500Z","type":"message"}"#;
    insert_plain_raw(&conn, "s1", 0, raw);
    insert_plain_raw(&conn, "s2", 0, raw);
    insert_plain_raw(&conn, "s3", 0, &spaced);
    insert_plain_raw(&conn, "s4", 0, reordered);
    drop(conn);
    let db4 = Database::memory()?;
    let result = sync(root4.path(), &db4, &empty_cursors())?;
    assert_eq!(result.imported, 3);
    assert_eq!(result.skipped, 1);
    let expected = format!(
        "openclaw:{}",
        hex_encode(Sha256::digest(raw.as_bytes()).as_slice())
    );
    assert!(
        request_row(&db4, &expected).is_some(),
        "expected {expected}"
    );
    let spaced_id = format!(
        "openclaw:{}",
        hex_encode(Sha256::digest(spaced.as_bytes()).as_slice())
    );
    assert!(request_row(&db4, &spaced_id).is_some());
    let reordered_id = format!(
        "openclaw:{}",
        hex_encode(Sha256::digest(reordered.as_bytes()).as_slice())
    );
    assert!(request_row(&db4, &reordered_id).is_some());
    let conn = db4.conn.lock().unwrap();
    let has_entry: i64 = conn
        .query_row(
            "SELECT has_entry_id FROM session_usage_dedup WHERE request_id = ?1",
            params![expected],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(has_entry, 0);
    drop(conn);

    let root5 = TempDir::new().unwrap();
    let (_path, conn) = create_store(root5.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("backfill", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);
    let db5 = Database::memory()?;
    sync(root5.path(), &db5, &empty_cursors())?;
    db5.conn
        .lock()
        .unwrap()
        .execute(
            "DELETE FROM session_usage_dedup WHERE request_id = 'openclaw:backfill'",
            [],
        )
        .unwrap();
    let result = sync(root5.path(), &db5, &empty_cursors())?;
    assert_eq!(result.imported, 0);
    assert_eq!(result.skipped, 1);
    assert_eq!(
        count_param(
            &db5,
            "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id = ?1",
            "openclaw:backfill"
        ),
        1
    );

    let root6 = TempDir::new().unwrap();
    let (_path, conn) = create_store(root6.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event(
            "empty-model",
            "real",
            "",
            usage(1, 1, 0, 0, 2),
            "stop",
            None,
        ),
    );
    insert_plain(
        &conn,
        "s",
        1,
        &assistant_event(
            "empty-error",
            "real",
            "m",
            usage(0, 0, 0, 0, 0),
            "error",
            Some(""),
        ),
    );
    drop(conn);
    let db6 = Database::memory()?;
    sync(root6.path(), &db6, &empty_cursors())?;
    assert_eq!(
        request_row(&db6, "openclaw:empty-model").unwrap().model,
        "unknown"
    );
    assert_eq!(
        request_row(&db6, "openclaw:empty-error")
            .unwrap()
            .error_message
            .as_deref(),
        Some("error")
    );

    let root7 = TempDir::new().unwrap();
    let (_path, conn) = create_old_store(root7.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("old", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);
    let db7 = Database::memory()?;
    let result = sync(root7.path(), &db7, &empty_cursors())?;
    assert_eq!(result.imported, 1);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    Ok(())
}

#[test]
fn ac16_session_rollback_and_deleted_session() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "a",
        0,
        &assistant_event("a0", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(
        &conn,
        "a",
        1,
        &assistant_event("a1", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(
        &conn,
        "b",
        0,
        &assistant_event("b0", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);

    let db = Database::memory()?;
    sync(root.path(), &db, &empty_cursors())?;
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "DELETE FROM transcript_events WHERE session_id = 'a' AND seq = 1",
        [],
    )
    .unwrap();
    conn.execute("DELETE FROM transcript_events WHERE session_id = 'b'", [])
        .unwrap();
    drop(conn);

    let second = sync(root.path(), &db, &load_sync_cursors(&db)?)?;
    assert_eq!(second.imported, 0);
    let state: Value =
        serde_json::from_str(only_cursor(&db).parser_state.as_deref().unwrap()).unwrap();
    assert!(state["sessions"].get("b").is_none());
    assert!(state["sessions"].get("a").is_some());
    Ok(())
}

#[test]
fn ac17_permanent_error_is_skipped_and_cursor_advances() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (path, conn) = create_store(root.path(), "a");
    for (seq, id) in ["good1", "bad", "good2"].into_iter().enumerate() {
        insert_plain(
            &conn,
            "s",
            seq as i64,
            &assistant_event(id, "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
        );
    }
    drop(conn);

    let db = Database::memory()?;
    db.conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_bad_dedup
         BEFORE INSERT ON session_usage_dedup
         WHEN NEW.request_id = 'openclaw:bad'
         BEGIN SELECT RAISE(ABORT, 'forced permanent failure'); END;",
        )
        .unwrap();

    let first = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(first.imported, 2);
    assert_eq!(first.skipped, 1);
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert!(request_row(&db, "openclaw:bad").is_none());
    assert_eq!(
        count_param(
            &db,
            "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id = ?1",
            "openclaw:bad"
        ),
        0
    );
    assert_eq!(only_cursor(&db).reasoning_effort_synced, 1);

    db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_bad_dedup;")
        .unwrap();
    let conn = Connection::open(&path).unwrap();
    insert_plain(
        &conn,
        "s",
        3,
        &assistant_event("after", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);
    let second = sync(root.path(), &db, &load_sync_cursors(&db)?)?;
    assert_eq!(second.imported, 1);
    assert!(request_row(&db, "openclaw:after").is_some());
    assert!(request_row(&db, "openclaw:bad").is_none());
    Ok(())
}

#[test]
#[serial_test::serial]
fn ac17_transient_error_keeps_cursor() -> Result<(), AppError> {
    let home = crate::test_support::TestHome::new();
    let db = Database::init()?;
    let root = TempDir::new().unwrap();
    let (path, conn) = create_store(root.path(), "a");
    for (seq, id) in ["t1", "t2", "t3"].into_iter().enumerate() {
        insert_plain(
            &conn,
            "s",
            seq as i64,
            &assistant_event(id, "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
        );
    }
    drop(conn);

    let first = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(first.imported, 3);
    let before = only_cursor(&db);

    let conn = Connection::open(&path).unwrap();
    insert_plain(
        &conn,
        "s",
        3,
        &assistant_event("t4", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);
    db.conn
        .lock()
        .unwrap()
        .execute_batch("PRAGMA busy_timeout = 0;")
        .unwrap();

    let db_path = crate::config::get_app_config_dir().join("cc-switch.db");
    let blocker = Connection::open(&db_path).unwrap();
    blocker
        .execute_batch("PRAGMA busy_timeout = 0; BEGIN IMMEDIATE;")
        .unwrap();

    let result = sync(root.path(), &db, &load_sync_cursors(&db)?)
        .expect("transient errors must be reported in SessionSyncResult");
    assert!(
        !result.errors.is_empty(),
        "busy write must surface an error"
    );
    assert_eq!(result.imported, 0);
    let after = only_cursor(&db);
    assert_eq!(after.last_modified, before.last_modified);
    assert_eq!(after.last_line_offset, before.last_line_offset);
    assert_eq!(after.parser_state, before.parser_state);

    blocker.execute_batch("ROLLBACK;").unwrap();
    drop(blocker);
    let retried = sync(root.path(), &db, &load_sync_cursors(&db)?)?;
    assert_eq!(retried.imported, 1);
    assert!(request_row(&db, "openclaw:t4").is_some());
    drop(db);
    drop(home);
    Ok(())
}

#[test]
fn ac16_write_boundary_does_not_touch_rollups() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("a", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);

    let db = Database::memory()?;
    db.conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_rollup_insert BEFORE INSERT ON usage_daily_rollups
         BEGIN SELECT RAISE(ABORT, 'rollup write'); END;
         CREATE TRIGGER reject_rollup_update BEFORE UPDATE ON usage_daily_rollups
         BEGIN SELECT RAISE(ABORT, 'rollup write'); END;
         CREATE TRIGGER reject_rollup_delete BEFORE DELETE ON usage_daily_rollups
         BEGIN SELECT RAISE(ABORT, 'rollup write'); END;",
        )
        .unwrap();

    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 1);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id LIKE 'openclaw:%' AND (app_type <> 'openclaw' OR data_source <> 'openclaw_session')"),
        0
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM usage_daily_rollups WHERE app_type = 'openclaw'"
        ),
        0
    );
    Ok(())
}

/// fork 子会话的 id 字典序排在父会话之前时，父会话仍须先扫描，共享的继承
/// 历史才能归属父会话；子会话独有的新增事件仍归子会话。
#[test]
fn ac23_fork_parent_scanned_before_lexicographically_smaller_child() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "z-parent",
        0,
        &json!({"type": "session", "id": "z-parent", "timestamp": TOP_TS}),
    );
    let shared = assistant_event("shared", "real", "m", usage(1, 1, 0, 0, 2), "stop", None);
    insert_plain(&conn, "z-parent", 1, &shared);
    insert_plain(
        &conn,
        "z-parent",
        2,
        &assistant_event(
            "parent-only",
            "real",
            "m",
            usage(1, 1, 0, 0, 2),
            "stop",
            None,
        ),
    );
    insert_plain(
        &conn,
        "a-child",
        0,
        &json!({
            "type": "session",
            "id": "a-child",
            "parentSession": "z-parent",
            "timestamp": TOP_TS,
        }),
    );
    // 子会话复制了父会话的继承历史：同一条 assistant 事件、同一个 event id。
    insert_plain(&conn, "a-child", 1, &shared);
    insert_plain(
        &conn,
        "a-child",
        2,
        &assistant_event(
            "child-only",
            "real",
            "m",
            usage(1, 1, 0, 0, 2),
            "stop",
            None,
        ),
    );
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 3);
    assert_eq!(result.skipped, 1);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        request_row(&db, "openclaw:shared")
            .unwrap()
            .session_id
            .as_deref(),
        Some("z-parent")
    );
    assert_eq!(
        request_row(&db, "openclaw:parent-only")
            .unwrap()
            .session_id
            .as_deref(),
        Some("z-parent")
    );
    assert_eq!(
        request_row(&db, "openclaw:child-only")
            .unwrap()
            .session_id
            .as_deref(),
        Some("a-child")
    );
    Ok(())
}

/// 多个 fork 子会话之间按首条事件时间升序扫描；较早的子会话先占住共享历史。
#[test]
fn ac28_fork_children_ordered_by_created_at() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "z-parent",
        0,
        &json!({"type": "session", "id": "z-parent", "timestamp": TOP_TS}),
    );
    insert_plain_at(
        &conn,
        "a-child",
        0,
        &json!({
            "type": "session",
            "id": "a-child",
            "parentSession": "z-parent",
            "timestamp": TOP_TS,
        }),
        DONE_MS + 2_000,
    );
    insert_plain_at(
        &conn,
        "b-child",
        0,
        &json!({
            "type": "session",
            "id": "b-child",
            "parentSession": "z-parent",
            "timestamp": TOP_TS,
        }),
        DONE_MS + 1_000,
    );
    let shared = assistant_event("shared", "real", "m", usage(1, 1, 0, 0, 2), "stop", None);
    insert_plain(&conn, "a-child", 1, &shared);
    insert_plain(&conn, "b-child", 1, &shared);
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 1);
    assert_eq!(result.skipped, 1);
    assert_eq!(
        request_row(&db, "openclaw:shared")
            .unwrap()
            .session_id
            .as_deref(),
        Some("b-child")
    );
    Ok(())
}

/// 单会话 seq 回退后从 0 重扫时，不能沿用旧游标里的强度：切档事件可能已被删除，
/// 否则早期请求会被回填成已不存在的档位。
#[test]
fn ac24_seq_regression_resets_thinking_level() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event("a", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    insert_plain(&conn, "s", 1, &thinking_event("high"));
    drop(conn);

    let db = Database::memory()?;
    let first = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(first.imported, 1);
    assert_eq!(
        request_row(&db, "openclaw:a").unwrap().reasoning_effort,
        None,
        "a 之前没有任何切档事件，首次同步不应带强度"
    );
    let state: Value =
        serde_json::from_str(only_cursor(&db).parser_state.as_deref().unwrap()).unwrap();
    assert_eq!(state["sessions"]["s"]["next_seq"], 2);
    assert_eq!(state["sessions"]["s"]["level"], "high");

    // 删除切档事件后，源库最大 seq(0) 低于游标 next_seq(2)，该会话从 0 重扫。
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "DELETE FROM transcript_events WHERE session_id = 's' AND seq = 1",
        [],
    )
    .unwrap();
    drop(conn);

    let second = sync(root.path(), &db, &load_sync_cursors(&db)?)?;
    assert_eq!(second.imported, 0);
    assert_eq!(
        request_row(&db, "openclaw:a").unwrap().reasoning_effort,
        None,
        "重扫不得用已删除的 high 回填早期请求"
    );
    let state: Value =
        serde_json::from_str(only_cursor(&db).parser_state.as_deref().unwrap()).unwrap();
    assert_eq!(state["sessions"]["s"]["next_seq"], 1);
    assert!(state["sessions"]["s"]["level"].is_null());
    Ok(())
}

/// 带 `supersedesEntryId` 的切档事件仍须更新强度：fork 子会话重新追加的切档
/// 事件要能被继承，改写过滤只应作用于计费事件。
#[test]
fn ac25_superseded_thinking_level_still_updates() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    let mut superseded = thinking_event("high");
    superseded["supersedesEntryId"] = json!("stale-thinking");
    insert_plain(&conn, "s", 0, &superseded);
    insert_plain(
        &conn,
        "s",
        1,
        &assistant_event("a", "real", "m", usage(1, 1, 0, 0, 2), "stop", None),
    );
    drop(conn);

    let db = Database::memory()?;
    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 1);
    assert_eq!(result.skipped, 0, "切档事件不是计费事件，不应计入跳过");
    assert_eq!(
        request_row(&db, "openclaw:a")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    let state: Value =
        serde_json::from_str(only_cursor(&db).parser_state.as_deref().unwrap()).unwrap();
    assert_eq!(state["sessions"]["s"]["level"], "high");
    Ok(())
}

/// `:` 后缀不是路由前缀：`:free`、`:32b` 不得写进 `pricing_model`。缺价行保持
/// `pricing_model` 为空，之后补价时回填才能按 `model` 列命中。
#[test]
fn ac27_pricing_model_colon_suffix() -> Result<(), AppError> {
    let root = TempDir::new().unwrap();
    let (_path, conn) = create_store(root.path(), "a");
    insert_plain(
        &conn,
        "s",
        0,
        &assistant_event(
            "free-tier",
            "real",
            "openrouter/moonshot/kimi-k2-novel:free",
            usage(1000, 100, 200, 50, 1350),
            "stop",
            None,
        ),
    );
    insert_plain(
        &conn,
        "s",
        1,
        &assistant_event(
            "size-suffix",
            "real",
            "qwen3:32b",
            usage(1000, 100, 200, 50, 1350),
            "stop",
            None,
        ),
    );
    drop(conn);

    let db = Database::memory()?;

    let result = sync(root.path(), &db, &empty_cursors())?;
    assert_eq!(result.imported, 2);
    for id in ["free-tier", "size-suffix"] {
        let row = request_row(&db, &format!("openclaw:{id}")).unwrap();
        assert_eq!(row.pricing_model, None, "{id} 不得把冒号后缀当作计价模型");
        for cost in [
            &row.input_cost_usd,
            &row.output_cost_usd,
            &row.cache_read_cost_usd,
            &row.cache_creation_cost_usd,
            &row.total_cost_usd,
        ] {
            assert_eq!(decimal(cost), decimal("0"));
        }
    }

    {
        let conn = db.conn.lock().unwrap();
        // 查价层把 `openrouter/.../kimi-k2-novel:free` 归一化为 `kimi-k2-novel`，
        // 定价表按归一化后的名字存储。
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing
             (model_id, display_name, input_cost_per_million, output_cost_per_million,
              cache_read_cost_per_million, cache_creation_cost_per_million)
             VALUES ('kimi-k2-novel', 'Kimi K2 Novel', '1', '2', '0.5', '1')",
            [],
        )
        .unwrap();
    }
    assert_eq!(db.backfill_missing_usage_costs()?, 1);

    let free_tier = request_row(&db, "openclaw:free-tier").unwrap();
    assert_eq!(free_tier.pricing_model, None);
    assert_eq!(decimal(&free_tier.input_cost_usd), decimal("0.001"));
    assert_eq!(decimal(&free_tier.output_cost_usd), decimal("0.0002"));
    assert_eq!(decimal(&free_tier.cache_read_cost_usd), decimal("0.0001"));
    assert_eq!(
        decimal(&free_tier.cache_creation_cost_usd),
        decimal("0.00005")
    );
    assert_eq!(decimal(&free_tier.total_cost_usd), decimal("0.00135"));
    let size_suffix = request_row(&db, "openclaw:size-suffix").unwrap();
    assert_eq!(size_suffix.pricing_model, None);
    assert_eq!(decimal(&size_suffix.total_cost_usd), decimal("0"));
    Ok(())
}
