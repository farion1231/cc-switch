use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::openclaw_config::get_openclaw_dir;
use crate::{
    config::write_json_file,
    session_manager::{SessionMessage, SessionMeta},
};

use super::pi_blocks::PiTranscript;
use super::utils::for_each_jsonl_value;
use super::utils::{
    extract_text, parse_timestamp_to_ms, path_basename, read_head_tail_lines, truncate_summary,
    JsonlSpan, ScanStatus, TITLE_MAX_CHARS,
};

const PROVIDER_ID: &str = "openclaw";
const SQLITE_SOURCE_PREFIX: &str = "openclaw-sqlite:";

/// Strip trailing `\n[message_id: ...]` metadata injected by OpenClaw gateway.
fn strip_message_id_suffix(text: &str) -> &str {
    if let Some(pos) = text.rfind("\n[message_id:") {
        text[..pos].trim_end()
    } else {
        text
    }
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let agents_dir = get_openclaw_dir().join("agents");

    let mut sqlite_sessions = Vec::new();
    let mut jsonl_sessions = Vec::new();

    // Traverse each agent directory
    for agent_entry in status.entries(&agents_dir) {
        let agent_path = agent_entry.path();
        if !status.is_dir(&agent_path) {
            continue;
        }

        // OpenClaw 2026.12+ stores live sessions in per-agent SQLite.
        let db_path = agent_path.join("agent").join("openclaw-agent.sqlite");
        if status.metadata(&db_path).is_some() {
            match Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .and_then(|conn| scan_sqlite(&conn))
            {
                Ok(mut db_sessions) => {
                    for meta in &mut db_sessions {
                        meta.source_path = Some(format!(
                            "{SQLITE_SOURCE_PREFIX}{}:{}",
                            db_path.display(),
                            meta.session_id
                        ));
                    }
                    sqlite_sessions.extend(db_sessions);
                }
                Err(error) => {
                    status.incomplete = true;
                    log::warn!(
                        "Cannot read OpenClaw sessions from {}: {error}",
                        db_path.display()
                    );
                }
            }
        }

        let sessions_dir = agent_path.join("sessions");
        if !status.is_dir(&sessions_dir) {
            continue;
        }

        let session_entries = status.entries(&sessions_dir);

        let display_names = load_display_names(&sessions_dir);

        for entry in session_entries {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(".jsonl.deleted."))
            {
                continue;
            }

            if let Some(meta) = parse_session_with_status(&path, Some(&display_names), status) {
                jsonl_sessions.push(meta);
            }
        }
    }

    // Merge SQLite and legacy JSONL results deduped by session_id; SQLite wins.
    let mut seen_ids: HashSet<String> = sqlite_sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect();
    let mut sessions = sqlite_sessions;
    for meta in jsonl_sessions {
        if seen_ids.insert(meta.session_id.clone()) {
            sessions.push(meta);
        }
    }
    sessions
}

fn scan_sqlite(conn: &Connection) -> rusqlite::Result<Vec<SessionMeta>> {
    let mut query = conn.prepare(
        "SELECT w.session_id,
                COALESCE(NULLIF(n.display_name, ''), NULLIF(w.display_name, ''), NULLIF(n.label, '')) AS title,
                n.last_activity_at, n.created_at, w.created_at, w.updated_at,
                w.channel, w.started_at
         FROM session_windows w
         LEFT JOIN session_nodes n ON n.session_key = w.session_key
         ORDER BY COALESCE(n.last_activity_at, w.updated_at, w.created_at) DESC",
    )?;
    let rows = query.query_map([], |row| {
        let session_id: String = row.get(0)?;
        let title: Option<String> = row.get(1)?;
        let node_last_activity_at: Option<i64> = row.get(2)?;
        let node_created_at: Option<i64> = row.get(3)?;
        let window_created_at: Option<i64> = row.get(4)?;
        let window_updated_at: Option<i64> = row.get(5)?;
        Ok(SessionMeta {
            provider_id: PROVIDER_ID.to_string(),
            session_id,
            title,
            summary: None,
            project_dir: None,
            created_at: node_created_at.or(window_created_at),
            last_active_at: node_last_activity_at
                .or(window_updated_at)
                .or(window_created_at),
            source_path: None,
            resume_command: None, // OpenClaw sessions are gateway-managed, no CLI resume
        })
    })?;
    rows.collect()
}

/// Parse a SQLite source reference in the format `openclaw-sqlite:<db_path>:<session_id>`.
///
/// Splits on the last `:` because the database path may contain colons (e.g. Windows drive letters).
fn parse_sqlite_source(source: &str) -> Option<(PathBuf, String)> {
    let rest = source.strip_prefix(SQLITE_SOURCE_PREFIX)?;
    let sep = rest.rfind(':')?;
    let db_path = &rest[..sep];
    let session_id = &rest[sep + 1..];
    if db_path.is_empty() || session_id.is_empty() {
        return None;
    }
    Some((PathBuf::from(db_path), session_id.to_string()))
}

pub fn load_messages_sqlite(source: &str) -> Result<Vec<SessionMessage>, String> {
    let (db_path, session_id) = parse_sqlite_source(source)
        .ok_or_else(|| format!("Invalid OpenClaw SQLite session source: {source}"))?;
    let conn =
        Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| {
            format!(
                "Failed to open OpenClaw SQLite store {}: {e}",
                db_path.display()
            )
        })?;
    let events = read_transcript_events(&conn, &session_id)
        .map_err(|e| format!("Failed to read OpenClaw transcript events for {session_id}: {e}"))?;

    let mut transcript = PiTranscript::new();
    let span = JsonlSpan { offset: 0, len: 0 };
    for value in events {
        let id = value.get("id").and_then(Value::as_str).map(str::to_string);
        transcript.push_entry(&value, span, id);
    }
    Ok(transcript.finish())
}

fn read_transcript_events(conn: &Connection, session_id: &str) -> rusqlite::Result<Vec<Value>> {
    const ACTIVE_SQL: &str = "SELECT e.event_json, e.event_zstd
        FROM session_transcript_active_events a
        JOIN transcript_events e ON e.session_id = a.session_id AND e.seq = a.event_seq
        WHERE a.session_id = ?1
        ORDER BY a.active_position ASC";
    const FALLBACK_SQL: &str = "SELECT event_json, event_zstd
        FROM transcript_events
        WHERE session_id = ?1
        ORDER BY seq ASC";

    query_transcript_events(conn, ACTIVE_SQL, session_id)
        .or_else(|_| query_transcript_events(conn, FALLBACK_SQL, session_id))
}

fn query_transcript_events(
    conn: &Connection,
    sql: &str,
    session_id: &str,
) -> rusqlite::Result<Vec<Value>> {
    let mut query = conn.prepare(sql)?;
    let rows = query.query_map([session_id], |row| {
        let event_json: Option<String> = row.get(0)?;
        let event_zstd: Option<Vec<u8>> = row.get(1)?;
        Ok((event_json, event_zstd))
    })?;

    let mut events = Vec::new();
    for row in rows {
        let (event_json, event_zstd) = row?;
        let value = if let Some(json_str) = event_json {
            serde_json::from_str::<Value>(&json_str).ok()
        } else if let Some(blob) = event_zstd {
            zstd::stream::decode_all(blob.as_slice())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        } else {
            None
        };
        if let Some(value) = value {
            events.push(value);
        }
    }
    Ok(events)
}

/// OpenClaw 与 Pi 同构，复用 Pi 的 block 映射；没有树形分支，按文件顺序全取。
pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    let mut transcript = PiTranscript::new();
    for_each_jsonl_value(path, |span, value| {
        let id = value.get("id").and_then(Value::as_str).map(str::to_string);
        transcript.push_entry(&value, span, id);
        Ok(())
    })?;
    Ok(transcript.finish())
}

pub fn delete_session(_root: &Path, path: &Path, session_id: &str) -> Result<bool, String> {
    if path.to_string_lossy().starts_with(SQLITE_SOURCE_PREFIX) {
        return Err(
            "OpenClaw SQLite sessions are managed by the OpenClaw gateway and cannot be deleted here"
                .to_string(),
        );
    }
    let meta = parse_session(path, None).ok_or_else(|| {
        format!(
            "Failed to parse OpenClaw session metadata: {}",
            path.display()
        )
    })?;

    if meta.session_id != session_id {
        return Err(format!(
            "OpenClaw session ID mismatch: expected {session_id}, found {}",
            meta.session_id
        ));
    }

    let index_path = path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join("sessions.json");
    prune_sessions_index(&index_path, session_id, path)?;

    std::fs::remove_file(path).map_err(|e| {
        format!(
            "Failed to delete OpenClaw session file {}: {e}",
            path.display()
        )
    })?;

    Ok(true)
}

/// Read `sessions.json` index and build a sessionId → displayName lookup map.
/// Returns an empty map if the file does not exist or cannot be parsed.
fn load_display_names(sessions_dir: &Path) -> HashMap<String, String> {
    let index_path = sessions_dir.join("sessions.json");
    let content = match std::fs::read_to_string(&index_path) {
        Ok(c) => c,
        Err(_) => return HashMap::new(),
    };
    let index: serde_json::Map<String, Value> = match serde_json::from_str(&content) {
        Ok(m) => m,
        Err(_) => return HashMap::new(),
    };

    let mut map = HashMap::new();
    for (_key, entry) in &index {
        if let (Some(id), Some(name)) = (
            entry.get("sessionId").and_then(Value::as_str),
            entry.get("displayName").and_then(Value::as_str),
        ) {
            if !name.is_empty() {
                map.insert(id.to_string(), name.to_string());
            }
        }
    }
    map
}

fn parse_session(
    path: &Path,
    display_names: Option<&HashMap<String, String>>,
) -> Option<SessionMeta> {
    parse_session_with_status(path, display_names, &mut ScanStatus::default())
}

fn parse_session_with_status(
    path: &Path,
    display_names: Option<&HashMap<String, String>>,
    status: &mut ScanStatus,
) -> Option<SessionMeta> {
    let (head, tail) = status.record(read_head_tail_lines(path, 10, 30))?;

    let mut session_id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut created_at: Option<i64> = None;
    let mut summary: Option<String> = None;
    let mut first_user_message: Option<String> = None;

    // Extract metadata, summary, and first user message from head lines
    for line in &head {
        let value: Value = match serde_json::from_str(line) {
            Ok(parsed) => parsed,
            Err(_) => continue,
        };

        if created_at.is_none() {
            created_at = value.get("timestamp").and_then(parse_timestamp_to_ms);
        }

        let event_type = value.get("type").and_then(Value::as_str).unwrap_or("");

        if event_type == "session" {
            if session_id.is_none() {
                session_id = value
                    .get("id")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
            }
            if cwd.is_none() {
                cwd = value
                    .get("cwd")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
            }
            if let Some(ts) = value.get("timestamp").and_then(parse_timestamp_to_ms) {
                created_at.get_or_insert(ts);
            }
            continue;
        }

        if event_type == "message" {
            if let Some(message) = value.get("message") {
                let text = message.get("content").map(extract_text).unwrap_or_default();
                let cleaned = strip_message_id_suffix(&text);
                if !cleaned.trim().is_empty() {
                    if first_user_message.is_none()
                        && message.get("role").and_then(Value::as_str) == Some("user")
                    {
                        first_user_message = Some(cleaned.trim().to_string());
                    }
                    if summary.is_none() {
                        summary = Some(cleaned.trim().to_string());
                    }
                }
            }
        }

        if session_id.is_some()
            && cwd.is_some()
            && created_at.is_some()
            && summary.is_some()
            && first_user_message.is_some()
        {
            break;
        }
    }

    // Extract last_active_at from tail lines (reverse order)
    let mut last_active_at: Option<i64> = None;
    for line in tail.iter().rev() {
        let value: Value = match serde_json::from_str(line) {
            Ok(parsed) => parsed,
            Err(_) => continue,
        };
        if let Some(ts) = value.get("timestamp").and_then(parse_timestamp_to_ms) {
            last_active_at = Some(ts);
            break;
        }
    }

    // Fall back to filename as session ID
    let session_id = session_id.or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
    });
    let session_id = session_id?;

    // Title priority: displayName (from sessions.json) > first user message > dir basename
    let title = display_names
        .and_then(|m| m.get(&session_id))
        .filter(|s| !s.is_empty())
        .map(|t| truncate_summary(t, TITLE_MAX_CHARS))
        .or_else(|| first_user_message.map(|t| truncate_summary(&t, TITLE_MAX_CHARS)))
        .or_else(|| {
            cwd.as_deref()
                .and_then(path_basename)
                .map(|s| s.to_string())
        });

    let summary = summary.map(|text| truncate_summary(&text, 160));

    Some(SessionMeta {
        provider_id: PROVIDER_ID.to_string(),
        session_id: session_id.clone(),
        title,
        summary,
        project_dir: cwd,
        created_at,
        last_active_at,
        source_path: Some(path.to_string_lossy().to_string()),
        resume_command: None, // OpenClaw sessions are gateway-managed, no CLI resume
    })
}

fn prune_sessions_index(
    index_path: &Path,
    session_id: &str,
    source_path: &Path,
) -> Result<(), String> {
    if !index_path.exists() {
        return Ok(());
    }

    let content = std::fs::read_to_string(index_path).map_err(|e| {
        format!(
            "Failed to read OpenClaw sessions index {}: {e}",
            index_path.display()
        )
    })?;
    let mut index: serde_json::Map<String, Value> =
        serde_json::from_str(&content).map_err(|e| {
            format!(
                "Failed to parse OpenClaw sessions index {}: {e}",
                index_path.display()
            )
        })?;

    let source = source_path.to_string_lossy();
    index.retain(|_, entry| {
        let same_id = entry.get("sessionId").and_then(Value::as_str) == Some(session_id);
        let same_file = entry.get("sessionFile").and_then(Value::as_str) == Some(source.as_ref());
        !(same_id || same_file)
    });

    write_json_file(index_path, &index).map_err(|e| {
        format!(
            "Failed to update OpenClaw sessions index {}: {e}",
            index_path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parse_session_uses_first_user_message_as_title() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("session-abc.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"type\":\"session\",\"id\":\"session-abc\",\"cwd\":\"/tmp/project\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"How do I deploy?\"},\"timestamp\":\"2026-03-06T10:01:00Z\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":\"Here is how...\"},\"timestamp\":\"2026-03-06T10:02:00Z\"}\n"
            ),
        )
        .expect("write");

        let meta = parse_session(&path, None).unwrap();
        assert_eq!(meta.title.as_deref(), Some("How do I deploy?"));
    }

    #[test]
    fn parse_session_display_name_overrides_user_message() {
        let temp = tempdir().expect("tempdir");
        let sessions_dir = temp.path();

        let path = sessions_dir.join("session-abc.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"type\":\"session\",\"id\":\"session-abc\",\"cwd\":\"/tmp/project\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"fix something\"},\"timestamp\":\"2026-03-06T10:01:00Z\"}\n"
            ),
        )
        .expect("write session");

        std::fs::write(
            sessions_dir.join("sessions.json"),
            r#"{
                "agent:main:main": {
                    "sessionId": "session-abc",
                    "displayName": "重构登录模块"
                }
            }"#,
        )
        .expect("write index");

        let display_names = load_display_names(sessions_dir);
        let meta = parse_session(&path, Some(&display_names)).unwrap();
        assert_eq!(meta.title.as_deref(), Some("重构登录模块"));
    }

    #[test]
    fn parse_session_falls_back_to_dir_basename() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("session-def.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"type\":\"session\",\"id\":\"session-def\",\"cwd\":\"/tmp/my-project\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":\"Hello\"},\"timestamp\":\"2026-03-06T10:01:00Z\"}\n"
            ),
        )
        .expect("write");

        let meta = parse_session(&path, None).unwrap();
        // No user message and no displayName → falls back to dir basename
        assert_eq!(meta.title.as_deref(), Some("my-project"));
    }

    #[test]
    fn parse_session_truncates_long_title() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("session-trunc.jsonl");
        let long_msg = "a".repeat(200);
        std::fs::write(
            &path,
            format!(
                "{{\"type\":\"session\",\"id\":\"session-trunc\",\"cwd\":\"/tmp/p\",\"timestamp\":\"2026-03-06T10:00:00Z\"}}\n\
                 {{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":\"{long_msg}\"}},\"timestamp\":\"2026-03-06T10:01:00Z\"}}\n",
            ),
        )
        .expect("write");

        let meta = parse_session(&path, None).unwrap();
        let title = meta.title.unwrap();
        assert!(title.len() <= TITLE_MAX_CHARS + 3); // +3 for "..."
        assert!(title.ends_with("..."));
    }

    #[test]
    fn delete_session_updates_index_and_removes_jsonl() {
        let temp = tempdir().expect("tempdir");
        let sessions_dir = temp.path().join("main").join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("create sessions dir");

        let session_path = sessions_dir.join("session-123.jsonl");
        std::fs::write(
            &session_path,
            concat!(
                "{\"type\":\"session\",\"id\":\"session-123\",\"cwd\":\"/tmp/project\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hello\"},\"timestamp\":\"2026-03-06T10:01:00Z\"}\n"
            ),
        )
        .expect("write session");
        std::fs::write(
            sessions_dir.join("sessions.json"),
            serde_json::to_string(&serde_json::json!({
                "agent:main:main": {
                    "sessionId": "session-123",
                    "sessionFile": session_path.to_string_lossy(),
                },
                "agent:main:other": {
                    "sessionId": "session-456",
                    "sessionFile": sessions_dir.join("session-456.jsonl").to_string_lossy(),
                },
            }))
            .expect("serialize index"),
        )
        .expect("write index");

        delete_session(temp.path(), &session_path, "session-123").expect("delete session");

        assert!(!session_path.exists());
        let updated: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(sessions_dir.join("sessions.json")).expect("read index"),
        )
        .expect("parse index");
        assert!(updated.get("agent:main:main").is_none());
        assert!(updated.get("agent:main:other").is_some());
    }

    const OPENCLAW_TEST_SCHEMA: &str = "
        CREATE TABLE session_windows (
            session_id TEXT NOT NULL,
            session_key TEXT NOT NULL,
            display_name TEXT,
            created_at INTEGER,
            updated_at INTEGER,
            channel TEXT,
            started_at INTEGER
        );
        CREATE TABLE session_nodes (
            session_key TEXT NOT NULL,
            display_name TEXT,
            label TEXT,
            last_activity_at INTEGER,
            created_at INTEGER
        );
        CREATE TABLE transcript_events (
            session_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            event_json TEXT,
            event_zstd BLOB
        );
        CREATE TABLE session_transcript_active_events (
            session_id TEXT NOT NULL,
            active_position INTEGER NOT NULL,
            event_seq INTEGER NOT NULL
        );
    ";

    fn seed_sqlite_sessions(conn: &Connection) {
        conn.execute_batch(OPENCLAW_TEST_SCHEMA).unwrap();
        conn.execute_batch(
            "
            INSERT INTO session_nodes (session_key, display_name, label, last_activity_at, created_at)
            VALUES ('agent:main:one', 'First SQLite Session', 'ignored-label', 2000, 1000);
            INSERT INTO session_windows (session_id, session_key, display_name, created_at, updated_at, channel, started_at)
            VALUES
                ('sid-1', 'agent:main:one', 'window-name', 900, 1500, 'web', 950),
                ('sid-2', 'agent:main:two', '', 500, 1200, NULL, NULL);
            ",
        )
        .unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn sqlite_store_sessions_appear_in_scan() {
        // Pure in-memory scan helper check
        let mem = Connection::open_in_memory().unwrap();
        seed_sqlite_sessions(&mem);
        let direct = scan_sqlite(&mem).expect("scan_sqlite");
        assert_eq!(direct.len(), 2);
        assert_eq!(direct[0].session_id, "sid-1");
        assert_eq!(direct[0].title.as_deref(), Some("First SQLite Session"));
        assert_eq!(direct[0].last_active_at, Some(2000));
        assert_eq!(direct[0].created_at, Some(1000));
        assert_eq!(direct[0].project_dir, None);
        assert_eq!(direct[0].summary, None);
        assert_eq!(direct[0].resume_command, None);
        assert_eq!(direct[0].provider_id, PROVIDER_ID);
        assert_eq!(direct[1].session_id, "sid-2");
        assert_eq!(direct[1].title, None);
        assert_eq!(direct[1].last_active_at, Some(1200));
        assert_eq!(direct[1].created_at, Some(500));

        // Full-path scan_sessions_with_status check (no legacy sessions/ directory)
        let temp = tempdir().expect("tempdir");
        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());
        let agent_dir = temp
            .path()
            .join(".openclaw")
            .join("agents")
            .join("main")
            .join("agent");
        std::fs::create_dir_all(&agent_dir).expect("create agent dir");
        let db_path = agent_dir.join("openclaw-agent.sqlite");
        let file_conn = Connection::open(&db_path).expect("open db");
        seed_sqlite_sessions(&file_conn);
        drop(file_conn);

        let mut status = ScanStatus::default();
        let sessions = scan_sessions_with_status(&mut status);
        assert!(!status.incomplete);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].session_id, "sid-1");
        assert_eq!(
            sessions[0].source_path.as_deref(),
            Some(format!("openclaw-sqlite:{}:sid-1", db_path.display()).as_str())
        );
        assert_eq!(sessions[1].session_id, "sid-2");
        assert_eq!(
            sessions[1].source_path.as_deref(),
            Some(format!("openclaw-sqlite:{}:sid-2", db_path.display()).as_str())
        );
    }

    #[test]
    #[serial_test::serial]
    fn sqlite_sessions_take_precedence_over_jsonl_with_same_id() {
        let temp = tempdir().expect("tempdir");
        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());
        let main_dir = temp.path().join(".openclaw").join("agents").join("main");
        let sessions_dir = main_dir.join("sessions");
        let agent_dir = main_dir.join("agent");
        std::fs::create_dir_all(&sessions_dir).expect("create sessions dir");
        std::fs::create_dir_all(&agent_dir).expect("create agent dir");

        std::fs::write(
            sessions_dir.join("sid-dup.jsonl"),
            concat!(
                "{\"type\":\"session\",\"id\":\"sid-dup\",\"cwd\":\"/tmp/legacy\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"legacy msg\"},\"timestamp\":\"2026-03-06T10:01:00Z\"}\n"
            ),
        )
        .expect("write legacy jsonl");

        let db_path = agent_dir.join("openclaw-agent.sqlite");
        let conn = Connection::open(&db_path).expect("open db");
        conn.execute_batch(OPENCLAW_TEST_SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO session_windows (session_id, session_key, display_name, created_at, updated_at, channel, started_at)
             VALUES ('sid-dup', 'agent:main:dup', 'SQLite Live Title', 1000, 3000, 'web', 1000)",
            [],
        )
        .unwrap();
        drop(conn);

        let mut status = ScanStatus::default();
        let sessions = scan_sessions_with_status(&mut status);
        assert!(!status.incomplete);
        let matching: Vec<_> = sessions
            .iter()
            .filter(|s| s.session_id == "sid-dup")
            .collect();
        assert_eq!(matching.len(), 1);
        assert_eq!(
            matching[0].source_path.as_deref(),
            Some(format!("openclaw-sqlite:{}:sid-dup", db_path.display()).as_str())
        );
        assert_eq!(matching[0].title.as_deref(), Some("SQLite Live Title"));
    }

    #[test]
    #[serial_test::serial]
    fn jsonl_deleted_artifacts_are_skipped() {
        let temp = tempdir().expect("tempdir");
        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());
        let sessions_dir = temp
            .path()
            .join(".openclaw")
            .join("agents")
            .join("main")
            .join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("create sessions dir");

        let content = concat!(
            "{\"type\":\"session\",\"id\":\"session-deleted\",\"cwd\":\"/tmp/p\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
            "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"should be skipped\"},\"timestamp\":\"2026-03-06T10:01:00Z\"}\n"
        );
        std::fs::write(
            sessions_dir.join("session-x.jsonl.deleted.20261220T000000Z.abc.zst"),
            content,
        )
        .expect("write deleted zst");
        std::fs::write(
            sessions_dir.join("session-y.jsonl.deleted.20261220T000000Z.abc.jsonl"),
            content,
        )
        .expect("write deleted jsonl");

        let mut status = ScanStatus::default();
        let sessions = scan_sessions_with_status(&mut status);
        assert!(!status.incomplete);
        assert!(sessions.is_empty());
    }

    #[test]
    fn load_messages_sqlite_reads_active_events() {
        let temp = tempdir().expect("tempdir");
        let db_path = temp.path().join("openclaw-agent.sqlite");
        let conn = Connection::open(&db_path).expect("open db");
        conn.execute_batch(OPENCLAW_TEST_SCHEMA).unwrap();

        // Natural seq order is A, B, Z; the active window deliberately plays Z, A, B
        // so ordering by active_position is observable in the returned messages.
        let ev0 = r#"{"type":"message","id":"e0","message":{"role":"user","content":"A"},"timestamp":1000}"#;
        let ev1 = r#"{"type":"message","id":"e1","message":{"role":"assistant","content":"B"},"timestamp":2000}"#;
        let ev2_zstd = zstd::stream::encode_all(
            br#"{"type":"message","id":"e2","message":{"role":"assistant","content":"Z"},"timestamp":3000}"#.as_slice(),
            3,
        )
        .expect("zstd encode");

        conn.execute(
            "INSERT INTO transcript_events (session_id, seq, event_json, event_zstd) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["s-active", 0, ev0, Option::<Vec<u8>>::None],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transcript_events (session_id, seq, event_json, event_zstd) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["s-active", 1, ev1, Option::<Vec<u8>>::None],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transcript_events (session_id, seq, event_json, event_zstd) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["s-active", 2, Option::<String>::None, ev2_zstd],
        )
        .unwrap();
        // Malformed row should be skipped without failing the whole load.
        conn.execute(
            "INSERT INTO transcript_events (session_id, seq, event_json, event_zstd) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["s-active", 3, "{not-json", Option::<Vec<u8>>::None],
        )
        .unwrap();

        conn.execute_batch(
            "
            INSERT INTO session_transcript_active_events (session_id, active_position, event_seq)
            VALUES
                ('s-active', 0, 2),
                ('s-active', 1, 0),
                ('s-active', 2, 1),
                ('s-active', 3, 3);
            ",
        )
        .unwrap();
        drop(conn);

        let source = format!("openclaw-sqlite:{}:s-active", db_path.display());
        let messages = load_messages_sqlite(&source).expect("load_messages_sqlite");
        let contents: Vec<&str> = messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(contents, vec!["Z", "A", "B"]);
    }

    #[test]
    fn delete_session_rejects_sqlite_source() {
        let temp = tempdir().expect("tempdir");
        let err = delete_session(
            temp.path(),
            Path::new("openclaw-sqlite:/x/y.sqlite:sid"),
            "sid",
        )
        .expect_err("sqlite delete should be rejected");
        assert!(err.contains("gateway"), "unexpected error: {err}");
    }
}
