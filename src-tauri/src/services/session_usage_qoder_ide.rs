//! Import usage from Qoder IDE's local SQLite store.
//!
//! Qoder IDE (Electron) writes chat data to `<userData>/main.sqlite`:
//! `chat_sessions` holds the session-level model, and `chat_session_messages`
//! holds one assistant row per completed turn with `turn_total_tokens` (the
//! total across all model calls in that turn, including subagents).
//!
//! Qoder IDE does not split input/output/cache tokens in this database and
//! does not store USD costs; account Credits are not USD. The importer stores
//! the total token count as fresh input so `real_total_tokens` is exact, leaves
//! output/cache at zero, and never calculates a price.
//!
//! Qoder IDE and Qoder CLI can share `~/.qoder/projects` JSONL transcripts.
//! Official models record zero tokens there, so the CLI importer skips them;
//! Qoder IDE rows are imported from `main.sqlite` instead. If the CLI importer
//! already imported detailed usage for a session, the IDE rows for that session
//! are skipped so the same requests are not counted twice.

use crate::{
    database::{lock_conn, Database},
    error::AppError,
    qoder_config::QoderEdition,
    services::{
        session_usage::{
            metadata_modified_nanos, update_sync_state_on_conn, SessionSyncResult, SyncCursors,
        },
        sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH,
    },
};
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const PROVIDER_GLOBAL: &str = "_qoder_ide_session";
const PROVIDER_CN: &str = "_qoder_ide_cn_session";
const SOURCE_GLOBAL: &str = "qoder_ide_session";
const SOURCE_CN: &str = "qoder_cn_ide_session";
const CURSOR_PREFIX: &str = "qoder-ide:v1:";

fn bundle_name(edition: QoderEdition) -> &'static str {
    match edition {
        QoderEdition::Global => "com.qoder.app.stable",
        QoderEdition::Cn => "com.qodercn.app.stable",
    }
}

fn user_data_base(home: &Path, os: &str) -> PathBuf {
    match os {
        "windows" => home.join("AppData").join("Roaming"),
        "macos" => home.join("Library").join("Application Support"),
        _ => home.join(".config"),
    }
}

fn database_path_for(home: &Path, edition: QoderEdition, os: &str) -> PathBuf {
    user_data_base(home, os)
        .join(bundle_name(edition))
        .join("main.sqlite")
}

fn edition_id(edition: QoderEdition) -> &'static str {
    match edition {
        QoderEdition::Global => "qoder",
        QoderEdition::Cn => "qoder-cn",
    }
}

fn provider_id(edition: QoderEdition) -> &'static str {
    match edition {
        QoderEdition::Global => PROVIDER_GLOBAL,
        QoderEdition::Cn => PROVIDER_CN,
    }
}

fn data_source(edition: QoderEdition) -> &'static str {
    match edition {
        QoderEdition::Global => SOURCE_GLOBAL,
        QoderEdition::Cn => SOURCE_CN,
    }
}

pub fn sync_qoder_ide_usage(
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let home = crate::config::get_home_dir();
    let os = std::env::consts::OS;
    let mut result = SessionSyncResult::default();
    for edition in QoderEdition::ALL {
        let path = database_path_for(&home, edition, os);
        if !path.is_file() {
            continue;
        }
        match sync_database(db, cursors, edition, &path) {
            Ok(part) => result.merge(part),
            Err(error) => result
                .errors
                .push(format!("Qoder IDE {}: {error}", edition.as_str())),
        }
    }
    Ok(result)
}

fn has_table(conn: &Connection, table: &str) -> Result<bool, AppError> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get(0),
        )
        .map_err(|error| AppError::Database(format!("读取 Qoder IDE 数据库结构失败: {error}")))?;
    Ok(exists)
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, AppError> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info(\"{table}\")"))
        .map_err(|error| AppError::Database(format!("读取 Qoder IDE 数据库结构失败: {error}")))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|error| AppError::Database(format!("读取 Qoder IDE 数据库结构失败: {error}")))?;
    for name in columns {
        if name.map_err(|error| {
            AppError::Database(format!("读取 Qoder IDE 数据库结构失败: {error}"))
        })? == column
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn has_expected_schema(conn: &Connection) -> Result<bool, AppError> {
    if !has_table(conn, "chat_sessions")? || !has_table(conn, "chat_session_messages")? {
        return Ok(false);
    }
    for (table, column) in [
        ("chat_sessions", "session_id"),
        ("chat_sessions", "model"),
        ("chat_session_messages", "session_id"),
        ("chat_session_messages", "message_id"),
        ("chat_session_messages", "role"),
        ("chat_session_messages", "turn_total_tokens"),
        ("chat_session_messages", "created_at"),
    ] {
        if !has_column(conn, table, column)? {
            return Ok(false);
        }
    }
    Ok(true)
}

struct TurnRow {
    session_id: String,
    message_id: String,
    total_tokens: i64,
    model: String,
    created_at_ms: i64,
}

fn query_turns(conn: &Connection) -> Result<Vec<TurnRow>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT m.session_id, m.message_id, m.turn_total_tokens,
                    COALESCE(s.model, ''), m.created_at
             FROM chat_session_messages m
             JOIN chat_sessions s ON s.session_id = m.session_id
             WHERE m.role = 'assistant'
               AND m.turn_total_tokens IS NOT NULL
               AND m.turn_total_tokens > 0
             ORDER BY m.created_at, m.message_id",
        )
        .map_err(|error| AppError::Database(format!("查询 Qoder IDE 用量失败: {error}")))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(TurnRow {
                session_id: row.get(0)?,
                message_id: row.get(1)?,
                total_tokens: row.get(2)?,
                model: row.get(3)?,
                created_at_ms: row.get(4)?,
            })
        })
        .map_err(|error| AppError::Database(format!("查询 Qoder IDE 用量失败: {error}")))?;
    let mut turns = Vec::new();
    for row in rows {
        turns.push(
            row.map_err(|error| AppError::Database(format!("读取 Qoder IDE 用量失败: {error}")))?,
        );
    }
    Ok(turns)
}

fn sessions_with_detailed_cli_usage(
    conn: &rusqlite::Connection,
) -> Result<HashSet<String>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT session_id FROM proxy_request_logs
             WHERE app_type = 'qoder'
               AND data_source IN ('qoder_session', 'qoder_cn_session')
               AND (input_tokens > 0 OR output_tokens > 0
                    OR cache_read_tokens > 0 OR cache_creation_tokens > 0)",
        )
        .map_err(|error| AppError::Database(format!("查询已有 Qoder 会话用量失败: {error}")))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| AppError::Database(format!("查询已有 Qoder 会话用量失败: {error}")))?;
    let mut sessions = HashSet::new();
    for session in rows {
        sessions.insert(session.map_err(|error| {
            AppError::Database(format!("读取已有 Qoder 会话用量失败: {error}"))
        })?);
    }
    Ok(sessions)
}

fn sync_database(
    db: &Database,
    cursors: &SyncCursors,
    edition: QoderEdition,
    path: &Path,
) -> Result<SessionSyncResult, AppError> {
    let metadata = fs::metadata(path).map_err(|error| AppError::io(path, error))?;
    let mut modified = metadata_modified_nanos(&metadata);
    let wal_path = PathBuf::from(format!("{}-wal", path.display()));
    if let Ok(wal_metadata) = fs::metadata(&wal_path) {
        modified = modified.max(metadata_modified_nanos(&wal_metadata));
    }

    let key = format!("{CURSOR_PREFIX}{}", path.display());
    if cursors
        .get(&key)
        .is_some_and(|cursor| cursor.last_modified == modified)
    {
        return Ok(SessionSyncResult::default());
    }

    let source_conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| AppError::Database(format!("无法打开 Qoder IDE 数据库: {error}")))?;
    source_conn
        .busy_timeout(Duration::from_secs(2))
        .map_err(|error| AppError::Database(format!("无法设置 Qoder IDE 读取超时: {error}")))?;

    let mut result = SessionSyncResult {
        files_scanned: 1,
        ..Default::default()
    };
    if !has_expected_schema(&source_conn)? {
        return Ok(result);
    }
    let turns = query_turns(&source_conn)?;

    let mut conn = lock_conn!(db.conn);
    let detailed_sessions = sessions_with_detailed_cli_usage(&conn)?;
    let tx = conn.transaction()?;
    let source = data_source(edition);
    let provider = provider_id(edition);
    let id_prefix = edition_id(edition);
    for turn in turns {
        if turn.session_id.is_empty() || turn.message_id.is_empty() {
            result.skipped += 1;
            continue;
        }
        if detailed_sessions.contains(&turn.session_id) {
            result.skipped += 1;
            continue;
        }
        if turn.created_at_ms <= 0 {
            result.skipped += 1;
            continue;
        }
        let request_id = format!(
            "qoder-ide:{id_prefix}:{}:{}",
            turn.session_id, turn.message_id
        );
        if tx.execute(
            "INSERT OR IGNORE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id) VALUES (?1, ?2, ?2, 1)",
            rusqlite::params![source, request_id],
        )? == 0
        {
            result.skipped += 1;
            continue;
        }
        let total = turn.total_tokens.min(u32::MAX as i64) as u32;
        let model = if turn.model.trim().is_empty() {
            "unknown"
        } else {
            turn.model.as_str()
        };
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, input_cost_usd, output_cost_usd,
                cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd, latency_ms,
                status_code, session_id, provider_type, is_streaming, cost_multiplier, created_at,
                data_source, input_token_semantics
            ) VALUES (?1, ?2, 'qoder', ?3, ?3, ?4, 0, 0, 0, '0', '0', '0', '0', '0', 0, 200, ?5, ?6, 1, '1', ?7, ?6, ?8)",
            rusqlite::params![
                request_id,
                provider,
                model,
                total,
                turn.session_id,
                source,
                turn.created_at_ms / 1000,
                INPUT_TOKEN_SEMANTICS_FRESH,
            ],
        )?;
        if inserted > 0 {
            result.imported += 1;
        } else {
            result.skipped += 1;
        }
    }
    update_sync_state_on_conn(&tx, &key, modified, 0)?;
    tx.commit()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session_usage::load_sync_cursors;
    use rusqlite::Connection;
    use serial_test::serial;

    fn fixture_db(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "
            CREATE TABLE chat_sessions (session_id TEXT PRIMARY KEY, model TEXT);
            CREATE TABLE chat_session_messages (
                session_id TEXT NOT NULL,
                message_id TEXT NOT NULL,
                role TEXT,
                turn_total_tokens INTEGER,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (session_id, message_id)
            );
            INSERT INTO chat_sessions VALUES ('s1', 'dfmodel'), ('s2', 'jmodel');
            INSERT INTO chat_session_messages VALUES
                ('s1', 'm1', 'assistant', 2563845, 1797264915122),
                ('s1', 'm2', 'assistant', NULL, 1797264915123),
                ('s1', 'm3', 'user', 999999, 1797264915124),
                ('s2', 'm4', 'assistant', 731983, 1797264915125);
            ",
        )
        .unwrap();
    }

    #[test]
    fn database_path_follows_qoder_editor_per_platform() {
        let home = Path::new("/h");
        assert_eq!(
            database_path_for(home, QoderEdition::Global, "windows"),
            Path::new("/h/AppData/Roaming/com.qoder.app.stable/main.sqlite")
        );
        assert_eq!(
            database_path_for(home, QoderEdition::Cn, "macos"),
            Path::new("/h/Library/Application Support/com.qodercn.app.stable/main.sqlite")
        );
        assert_eq!(
            database_path_for(home, QoderEdition::Global, "linux"),
            Path::new("/h/.config/com.qoder.app.stable/main.sqlite")
        );
    }

    #[test]
    fn imports_historical_ide_turns_and_preserves_existing_usage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.sqlite");
        fixture_db(&path);

        let db = Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO proxy_request_logs (request_id, provider_id, app_type, model, input_tokens, output_tokens, latency_ms, status_code, created_at, data_source, input_token_semantics)
                 VALUES ('existing-row', '_zcode_session', 'zcode', 'deepseek-flash', 10, 2, 5, 200, 1797000000, 'zcode_session', 2)",
                [],
            )
            .unwrap();
        }

        let cursors = load_sync_cursors(&db).unwrap();
        let result = sync_database(&db, &cursors, QoderEdition::Global, &path).unwrap();
        assert_eq!((result.imported, result.files_scanned), (2, 1));
        assert!(result.errors.is_empty());

        let conn = db.conn.lock().unwrap();
        let existing: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = 'existing-row'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(existing, 1, "existing usage must be preserved");

        let row = conn
            .query_row(
                "SELECT provider_id, app_type, model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, total_cost_usd, data_source, input_token_semantics FROM proxy_request_logs WHERE request_id = 'qoder-ide:qoder:s1:m1'",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, u32>(3)?,
                        row.get::<_, u32>(4)?,
                        row.get::<_, u32>(5)?,
                        row.get::<_, u32>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, i64>(9)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "_qoder_ide_session".into(),
                "qoder".into(),
                "dfmodel".into(),
                2_563_845,
                0,
                0,
                0,
                "0".into(),
                "qoder_ide_session".into(),
                INPUT_TOKEN_SEMANTICS_FRESH,
            )
        );
        let created_at: i64 = conn
            .query_row(
                "SELECT created_at FROM proxy_request_logs WHERE request_id = 'qoder-ide:qoder:s2:m4'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(created_at, 1_797_264_915);
        drop(conn);

        // Unchanged DB is skipped by the cursor.
        let cursors = load_sync_cursors(&db).unwrap();
        let again = sync_database(&db, &cursors, QoderEdition::Global, &path).unwrap();
        assert_eq!(again.files_scanned, 0);

        // A forced rescan is deduplicated by permanent receipts.
        let conn = db.conn.lock().unwrap();
        conn.execute("DELETE FROM session_log_sync", []).unwrap();
        drop(conn);
        let cursors = load_sync_cursors(&db).unwrap();
        let forced = sync_database(&db, &cursors, QoderEdition::Global, &path).unwrap();
        assert_eq!((forced.imported, forced.skipped), (0, 2));
    }

    #[test]
    fn skips_ide_turns_when_detailed_cli_usage_already_exists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.sqlite");
        fixture_db(&path);

        let db = Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO proxy_request_logs (request_id, provider_id, app_type, model, input_tokens, output_tokens, latency_ms, status_code, session_id, created_at, data_source, input_token_semantics)
                 VALUES ('cli-row', '_qoder_session', 'qoder', 'dfmodel', 100, 5, 5, 200, 's1', 1797000000, 'qoder_session', 2)",
                [],
            )
            .unwrap();
        }

        let cursors = load_sync_cursors(&db).unwrap();
        let result = sync_database(&db, &cursors, QoderEdition::Global, &path).unwrap();
        assert_eq!(result.imported, 1);
        let conn = db.conn.lock().unwrap();
        let imported_sessions: Vec<String> = conn
            .prepare(
                "SELECT session_id FROM proxy_request_logs WHERE data_source = 'qoder_ide_session'",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(imported_sessions, vec!["s2".to_string()]);
    }

    #[test]
    fn missing_schema_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.sqlite");
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE unrelated (id INTEGER);")
            .unwrap();
        let db = Database::memory().unwrap();
        let cursors = load_sync_cursors(&db).unwrap();
        let result = sync_database(&db, &cursors, QoderEdition::Global, &path).unwrap();
        assert_eq!(result.imported, 0);
        assert!(result.errors.is_empty());
    }

    #[test]
    #[serial]
    fn qoder_cli_sync_also_imports_ide_database() {
        let home = crate::test_support::TestHome::new();
        let path = database_path_for(home.path(), QoderEdition::Global, std::env::consts::OS);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        fixture_db(&path);

        let db = Database::memory().unwrap();
        let cursors = load_sync_cursors(&db).unwrap();
        let result = crate::services::session_usage_qoder::sync_qoder_usage(&db, &cursors).unwrap();
        assert_eq!(result.imported, 2);
        assert!(result.errors.is_empty());
    }
}
