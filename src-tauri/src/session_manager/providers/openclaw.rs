use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;

use crate::openclaw_config::get_openclaw_dir;
use crate::{
    config::write_json_file,
    session_manager::{content::MAX_TEXT_BYTES, model::EventKind, SessionMessage, SessionMeta},
};

use super::pi_blocks::{EntryRef, PiTranscript};
use super::utils::for_each_jsonl_value;
use super::utils::{
    extract_text, parse_timestamp_to_ms, path_basename, read_head_tail_lines, truncate_summary,
    ScanStatus, TITLE_MAX_CHARS,
};

const PROVIDER_ID: &str = "openclaw";
const SQLITE_SOURCE_PREFIX: &str = "openclaw-sqlite:";
const STORE_FILE: &str = "openclaw-agent.sqlite";
/// How many leading records are read for the title, summary and working directory.
const HEAD_RECORDS: usize = 10;

/// Strip trailing `\n[message_id: ...]` metadata injected by OpenClaw gateway.
fn strip_message_id_suffix(text: &str) -> &str {
    if let Some(pos) = text.rfind("\n[message_id:") {
        text[..pos].trim_end()
    } else {
        text
    }
}

/// Generated names flatten the same metadata onto one line and may cut it short.
fn strip_message_id_from_name(name: &str) -> &str {
    name.rfind(" [message_id:")
        .map_or(name, |pos| name[..pos].trim_end())
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let agents_dir = get_openclaw_dir().join("agents");

    let mut sessions = Vec::new();

    // Traverse each agent directory
    for agent_entry in status.entries(&agents_dir) {
        let agent_path = agent_entry.path();
        if !status.is_dir(&agent_path) {
            continue;
        }

        // Current OpenClaw keeps live sessions in one SQLite store per agent;
        // JSONL transcripts only remain on older installs.
        let db_path = agent_path.join("agent").join(STORE_FILE);
        let mut store_ids = HashSet::new();
        if status.metadata(&db_path).is_some() {
            match open_store(&db_path).and_then(|conn| scan_sqlite(&conn, &db_path)) {
                Ok(stored) => {
                    store_ids.extend(stored.iter().map(|meta| meta.session_id.clone()));
                    sessions.extend(stored);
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
                // The store is the live copy of a session present in both.
                if !store_ids.contains(&meta.session_id) {
                    sessions.push(meta);
                }
            }
        }
    }

    sessions
}

fn open_store(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

fn scan_sqlite(conn: &Connection, db_path: &Path) -> rusqlite::Result<Vec<SessionMeta>> {
    // A session key keeps its earlier windows after a reset. The node's names and
    // activity describe the current window only, so earlier ones use their own.
    let mut query = conn.prepare(
        "SELECT w.session_id,
                CASE WHEN n.current_session_id = w.session_id
                     THEN COALESCE(NULLIF(TRIM(n.label), ''), NULLIF(TRIM(n.display_name), ''))
                END,
                NULLIF(TRIM(w.display_name), ''),
                CASE WHEN n.current_session_id = w.session_id THEN n.last_activity_at END,
                w.created_at, w.updated_at
         FROM session_windows w
         LEFT JOIN session_nodes n ON n.session_key = w.session_key
         WHERE EXISTS (SELECT 1 FROM transcript_events e WHERE e.session_id = w.session_id)",
    )?;
    let mut head_query = conn.prepare(
        "SELECT event_json, event_zstd FROM transcript_events
         WHERE session_id = ?1 ORDER BY seq LIMIT ?2",
    )?;

    let mut sessions = Vec::new();
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let node_name: Option<String> = row.get(1)?;
        let window_name: Option<String> = row.get(2)?;
        let last_activity_at: Option<i64> = row.get(3)?;
        let window_created_at: Option<i64> = row.get(4)?;
        let window_updated_at: Option<i64> = row.get(5)?;

        let mut head = SessionHead::default();
        let mut events = head_query.query(rusqlite::params![session_id, HEAD_RECORDS as i64])?;
        while let Some(event) = events.next()? {
            if let StoredEvent::Record(value) = StoredEvent::decode(event.get(0)?, event.get(1)?) {
                head.push(&value);
            }
        }

        let name = node_name.or(window_name);
        let source_path = format!("{SQLITE_SOURCE_PREFIX}{}:{session_id}", db_path.display());
        sessions.push(SessionMeta {
            provider_id: PROVIDER_ID.to_string(),
            title: head.title(name.as_deref()),
            summary: head.summary(),
            created_at: head.created_at.or(window_created_at),
            last_active_at: last_activity_at.or(window_updated_at).or(window_created_at),
            project_dir: head.cwd,
            source_path: Some(source_path),
            resume_command: None, // OpenClaw sessions are gateway-managed, no CLI resume
            session_id,
        });
    }
    Ok(sessions)
}

pub(crate) fn is_sqlite_source(source: &str) -> bool {
    source.starts_with(SQLITE_SOURCE_PREFIX)
}

/// Whether `db` is `<agents_root>/<agent>/agent/openclaw-agent.sqlite`; both canonicalized.
pub(crate) fn is_agent_store(agents_root: &Path, db: &Path) -> bool {
    let Ok(relative) = db.strip_prefix(agents_root) else {
        return false;
    };
    let parts: Vec<_> = relative.iter().collect();
    parts.len() == 3 && parts[1] == "agent" && parts[2] == STORE_FILE
}

/// Parse a SQLite source reference in the format `openclaw-sqlite:<db_path>:<session_id>`.
///
/// Splits on the last `:` because the database path may contain colons (e.g. Windows drive letters).
pub(crate) fn parse_sqlite_source(source: &str) -> Option<(PathBuf, String)> {
    let (db_path, session_id) = source
        .strip_prefix(SQLITE_SOURCE_PREFIX)?
        .rsplit_once(':')?;
    if db_path.is_empty() || session_id.is_empty() {
        return None;
    }
    Some((PathBuf::from(db_path), session_id.to_string()))
}

/// One `transcript_events` row.
enum StoredEvent {
    Record(Value),
    /// Cold storage moved the payload to an archive file and left an index row behind.
    Archived,
    Unreadable,
}

impl StoredEvent {
    fn decode(json: Option<String>, zstd: Option<Vec<u8>>) -> Self {
        if json.is_none() && zstd.is_none() {
            return Self::Archived;
        }
        event_text(json, zstd)
            .and_then(|text| serde_json::from_str(&text).ok())
            .map_or(Self::Unreadable, Self::Record)
    }
}

/// OpenClaw stores an event either as plain JSON or zstd-compressed.
fn event_text(json: Option<String>, zstd: Option<Vec<u8>>) -> Option<String> {
    if json.is_some() {
        return json;
    }
    let mut text = String::new();
    zstd::stream::read::Decoder::new(zstd?.as_slice())
        .ok()?
        .take(MAX_TEXT_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// The JSON text of one event, for on-demand content references.
pub(crate) fn read_event_json(conn: &Connection, session_id: &str, seq: &str) -> Option<String> {
    let seq: i64 = seq.parse().ok()?;
    let (json, zstd) = conn
        .query_row(
            "SELECT event_json, event_zstd FROM transcript_events
             WHERE session_id = ?1 AND seq = ?2",
            rusqlite::params![session_id, seq],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()?;
    event_text(json, zstd)
}

pub fn load_messages_sqlite(source: &str) -> Result<Vec<SessionMessage>, String> {
    let (db_path, session_id) = parse_sqlite_source(source)
        .ok_or_else(|| format!("Invalid OpenClaw SQLite session source: {source}"))?;
    let conn = open_store(&db_path).map_err(|e| {
        format!(
            "Failed to open OpenClaw SQLite store {}: {e}",
            db_path.display()
        )
    })?;
    transcript_from_store(&conn, &session_id)
        .map_err(|e| format!("Failed to read OpenClaw transcript events for {session_id}: {e}"))
}

fn transcript_from_store(
    conn: &Connection,
    session_id: &str,
) -> rusqlite::Result<Vec<SessionMessage>> {
    // The active index leaves out rewound branches. Stores without one keep every event.
    let sql = if has_active_index(conn, session_id)? {
        "SELECT e.seq, e.event_json, e.event_zstd
         FROM session_transcript_active_events a
         JOIN transcript_events e ON e.session_id = a.session_id AND e.seq = a.event_seq
         WHERE a.session_id = ?1
         ORDER BY a.active_position"
    } else {
        "SELECT seq, event_json, event_zstd
         FROM transcript_events
         WHERE session_id = ?1
         ORDER BY seq"
    };
    let mut query = conn.prepare(sql)?;
    let mut rows = query.query([session_id])?;

    let mut transcript = PiTranscript::new();
    let mut archived = false;
    while let Some(row) = rows.next()? {
        match StoredEvent::decode(row.get(1)?, row.get(2)?) {
            StoredEvent::Record(value) => {
                let id = value.get("id").and_then(Value::as_str).map(str::to_string);
                transcript.push_entry(&value, EntryRef::OpenClawEvent(row.get(0)?), id);
            }
            StoredEvent::Archived if !archived => {
                archived = true;
                transcript.push_event(EventKind::ColdStorage);
            }
            StoredEvent::Archived | StoredEvent::Unreadable => {}
        }
    }
    Ok(transcript.finish())
}

fn has_active_index(conn: &Connection, session_id: &str) -> rusqlite::Result<bool> {
    let table = conn
        .query_row(
            "SELECT 1 FROM sqlite_master
             WHERE type = 'table' AND name = 'session_transcript_active_events'",
            [],
            |_| Ok(()),
        )
        .optional()?;
    if table.is_none() {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM session_transcript_active_events WHERE session_id = ?1)",
        [session_id],
        |row| row.get(0),
    )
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

/// Metadata taken from the first records of a transcript, whichever store they come from.
#[derive(Default)]
struct SessionHead {
    session_id: Option<String>,
    cwd: Option<String>,
    created_at: Option<i64>,
    first_message: Option<String>,
    first_user_message: Option<String>,
}

impl SessionHead {
    fn push(&mut self, value: &Value) {
        if self.created_at.is_none() {
            self.created_at = value.get("timestamp").and_then(parse_timestamp_to_ms);
        }

        match value.get("type").and_then(Value::as_str) {
            Some("session") => {
                let text = |key| value.get(key).and_then(Value::as_str).map(str::to_string);
                if self.session_id.is_none() {
                    self.session_id = text("id");
                }
                if self.cwd.is_none() {
                    self.cwd = text("cwd");
                }
            }
            Some("message") => {
                let Some(message) = value.get("message") else {
                    return;
                };
                let text = message.get("content").map(extract_text).unwrap_or_default();
                let cleaned = strip_message_id_suffix(&text).trim();
                if cleaned.is_empty() {
                    return;
                }
                if self.first_user_message.is_none()
                    && message.get("role").and_then(Value::as_str) == Some("user")
                {
                    self.first_user_message = Some(cleaned.to_string());
                }
                if self.first_message.is_none() {
                    self.first_message = Some(cleaned.to_string());
                }
            }
            _ => {}
        }
    }

    /// Name given by OpenClaw > first user message > directory name
    fn title(&self, name: Option<&str>) -> Option<String> {
        name.map(strip_message_id_from_name)
            .filter(|name| !name.is_empty())
            .or(self.first_user_message.as_deref())
            .map(|text| truncate_summary(text, TITLE_MAX_CHARS))
            .or_else(|| self.cwd.as_deref().and_then(path_basename))
    }

    fn summary(&self) -> Option<String> {
        self.first_message
            .as_deref()
            .map(|text| truncate_summary(text, 160))
    }
}

fn parse_session_with_status(
    path: &Path,
    display_names: Option<&HashMap<String, String>>,
    status: &mut ScanStatus,
) -> Option<SessionMeta> {
    let (lines, tail) = status.record(read_head_tail_lines(path, HEAD_RECORDS, 30))?;

    let mut head = SessionHead::default();
    for line in &lines {
        if let Ok(value) = serde_json::from_str(line) {
            head.push(&value);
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
    let session_id = head.session_id.clone().or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
    })?;
    let display_name = display_names
        .and_then(|names| names.get(&session_id))
        .map(String::as_str);

    Some(SessionMeta {
        provider_id: PROVIDER_ID.to_string(),
        title: head.title(display_name),
        summary: head.summary(),
        project_dir: head.cwd,
        created_at: head.created_at,
        last_active_at,
        source_path: Some(path.to_string_lossy().to_string()),
        resume_command: None, // OpenClaw sessions are gateway-managed, no CLI resume
        session_id,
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
    use crate::session_manager::model::{ContentRef, SessionBlock};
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
    fn title_drops_message_id_from_generated_names() {
        let head = SessionHead {
            first_user_message: Some("fallback".to_string()),
            ..Default::default()
        };
        for (name, title) in [
            (
                "在吗 [message_id: 90e8166c-c029-4f61-8cb8-1d266c610332]",
                "在吗",
            ),
            // OpenClaw cuts names at 60 characters, sometimes inside the metadata.
            ("晚上好啊 April [message_id:…", "晚上好啊 April"),
            ("explain message_id: in logs", "explain message_id: in logs"),
        ] {
            assert_eq!(head.title(Some(name)).as_deref(), Some(title));
        }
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

    // The columns read here, with the payload rule of OpenClaw's own schema: an event is
    // plain, compressed, or (cold storage) neither.
    const OPENCLAW_TEST_SCHEMA: &str = "
        CREATE TABLE session_nodes (
            session_key TEXT NOT NULL PRIMARY KEY,
            current_session_id TEXT NOT NULL,
            label TEXT,
            display_name TEXT,
            created_at INTEGER,
            last_activity_at INTEGER
        );
        CREATE TABLE session_windows (
            session_id TEXT NOT NULL PRIMARY KEY,
            session_key TEXT NOT NULL,
            display_name TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE transcript_events (
            session_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            event_json TEXT,
            event_zstd BLOB,
            navigation_json TEXT,
            PRIMARY KEY (session_id, seq),
            CHECK (event_json IS NULL OR event_zstd IS NULL),
            CHECK (event_json IS NOT NULL OR navigation_json IS NOT NULL)
        );
        CREATE TABLE session_transcript_active_events (
            session_id TEXT NOT NULL,
            active_position INTEGER NOT NULL,
            event_seq INTEGER NOT NULL,
            PRIMARY KEY (session_id, active_position)
        );
    ";

    /// A home with one `main` agent whose store has the schema above.
    fn agent_store(home: &Path) -> (PathBuf, Connection) {
        let dir = home.join(".openclaw/agents/main/agent");
        std::fs::create_dir_all(&dir).expect("create agent dir");
        let path = dir.join(STORE_FILE);
        let conn = Connection::open(&path).expect("open store");
        conn.execute_batch(OPENCLAW_TEST_SCHEMA).expect("schema");
        (path, conn)
    }

    fn insert_window(conn: &Connection, id: &str, key: &str, name: Option<&str>, updated: i64) {
        conn.execute(
            "INSERT INTO session_windows VALUES (?1, ?2, ?3, 500, ?4)",
            rusqlite::params![id, key, name, updated],
        )
        .expect("insert window");
    }

    fn message(role: &str, text: &str) -> Value {
        serde_json::json!({
            "type": "message",
            "message": { "role": role, "content": [{ "type": "text", "text": text }] },
        })
    }

    fn insert_event(conn: &Connection, id: &str, seq: i64, event: &Value) {
        conn.execute(
            "INSERT INTO transcript_events VALUES (?1, ?2, ?3, NULL, NULL)",
            rusqlite::params![id, seq, event.to_string()],
        )
        .expect("insert event");
    }

    fn insert_compressed_event(conn: &Connection, id: &str, seq: i64, event: &Value) {
        let bytes = zstd::stream::encode_all(event.to_string().as_bytes(), 3).expect("encode");
        conn.execute(
            "INSERT INTO transcript_events VALUES (?1, ?2, NULL, ?3, '{}')",
            rusqlite::params![id, seq, bytes],
        )
        .expect("insert compressed event");
    }

    fn insert_archived_event(conn: &Connection, id: &str, seq: i64) {
        conn.execute(
            "INSERT INTO transcript_events VALUES (?1, ?2, NULL, NULL, '{}')",
            rusqlite::params![id, seq],
        )
        .expect("insert archived event");
    }

    fn texts(messages: &[SessionMessage]) -> Vec<&str> {
        messages.iter().map(|m| m.content.as_str()).collect()
    }

    #[test]
    #[serial_test::serial]
    fn sqlite_sessions_are_listed_without_a_sessions_directory() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());
        let (db_path, conn) = agent_store(temp.path());
        conn.execute_batch(
            "INSERT INTO session_nodes VALUES
                ('named', 'current', 'My label', 'Derived name', 400, 9000),
                ('unnamed', 'unnamed', NULL, NULL, 400, 8000);",
        )
        .expect("insert nodes");
        insert_window(&conn, "current", "named", Some("Derived name"), 7000);
        insert_window(&conn, "earlier", "named", None, 3000);
        insert_window(&conn, "unnamed", "unnamed", None, 6000);
        insert_window(&conn, "no-transcript", "named", None, 9999);
        insert_event(&conn, "current", 0, &message("user", "hello"));
        insert_event(&conn, "earlier", 0, &message("user", "an older question"));
        insert_event(
            &conn,
            "unnamed",
            0,
            &serde_json::json!({
                "type": "session", "id": "unnamed", "cwd": "/tmp/work",
                "timestamp": "2026-03-06T10:00:00Z",
            }),
        );
        insert_compressed_event(
            &conn,
            "unnamed",
            1,
            &message("user", "fix my build\n[message_id: 42]"),
        );
        drop(conn);

        let mut status = ScanStatus::default();
        let sessions = scan_sessions_with_status(&mut status);
        assert!(!status.incomplete);
        let find = |id: &str| sessions.iter().find(|s| s.session_id == id);
        assert_eq!(
            sessions.len(),
            3,
            "a window without a transcript is not listed"
        );

        let current = find("current").expect("current");
        assert_eq!(current.title.as_deref(), Some("My label"));
        assert_eq!(current.last_active_at, Some(9000));
        assert_eq!(
            current.source_path.as_deref(),
            Some(format!("openclaw-sqlite:{}:current", db_path.display()).as_str())
        );

        // The label and the activity belong to the current window
        let earlier = find("earlier").expect("earlier");
        assert_eq!(earlier.title.as_deref(), Some("an older question"));
        assert_eq!(earlier.last_active_at, Some(3000));

        let unnamed = find("unnamed").expect("unnamed");
        assert_eq!(unnamed.title.as_deref(), Some("fix my build"));
        assert_eq!(unnamed.summary.as_deref(), Some("fix my build"));
        assert_eq!(unnamed.project_dir.as_deref(), Some("/tmp/work"));
        assert_eq!(unnamed.created_at, Some(1_772_791_200_000));
    }

    #[test]
    #[serial_test::serial]
    fn store_wins_over_jsonl_of_the_same_agent_only() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());
        let (_, conn) = agent_store(temp.path());
        insert_window(&conn, "same-id", "key", Some("From store"), 3000);
        insert_event(&conn, "same-id", 0, &message("user", "hi"));
        drop(conn);
        for agent in ["main", "other"] {
            let dir = temp
                .path()
                .join(".openclaw/agents")
                .join(agent)
                .join("sessions");
            std::fs::create_dir_all(&dir).expect("create sessions dir");
            std::fs::write(
                dir.join("same-id.jsonl"),
                format!("{}\n", message("user", "From JSONL")),
            )
            .expect("write jsonl");
        }

        let mut titles: Vec<_> = scan_sessions()
            .into_iter()
            .filter_map(|session| session.title)
            .collect();
        titles.sort();
        assert_eq!(titles, ["From JSONL", "From store"]);
    }

    #[test]
    #[serial_test::serial]
    fn an_unreadable_store_marks_the_scan_incomplete() {
        let temp = tempdir().expect("tempdir");
        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());
        let dir = temp.path().join(".openclaw/agents/main/agent");
        std::fs::create_dir_all(&dir).expect("create agent dir");
        std::fs::write(dir.join(STORE_FILE), "not a database").expect("write store");

        let mut status = ScanStatus::default();
        assert!(scan_sessions_with_status(&mut status).is_empty());
        assert!(status.incomplete);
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

    /// Goes through the same entry points as the sessions page.
    #[test]
    #[serial_test::serial]
    fn a_listed_sqlite_session_opens_and_its_large_content_expands() {
        use crate::session_manager::{content, load_transcript, search_revision};

        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());
        let (_, conn) = agent_store(temp.path());
        insert_window(&conn, "sid", "key", None, 3000);
        insert_event(&conn, "sid", 0, &message("user", "run it"));
        let output = "line\n".repeat(50_000);
        let result = |text: &str| {
            serde_json::json!({
                "type": "message",
                "message": {
                    "role": "toolResult", "toolCallId": "c", "toolName": "exec",
                    "content": [
                        { "type": "text", "text": text },
                        { "type": "image", "data": "aGVsbG8=", "mimeType": "image/png" },
                    ],
                },
            })
        };
        insert_event(&conn, "sid", 1, &result(&output));
        insert_compressed_event(&conn, "sid", 2, &result(&output));

        let source_path = scan_sessions()[0].source_path.clone().expect("source path");
        let loaded = load_transcript("openclaw", &source_path).expect("load transcript");
        let messages = &loaded.transcript.messages;
        assert_eq!(messages.len(), 3);

        let source = content::validate_source("openclaw", &source_path).expect("validate");
        for message in &messages[1..] {
            let SessionBlock::ToolResult { full, images, .. } = &message.blocks[0] else {
                panic!("expected a tool result");
            };
            let full = full.as_ref().expect("reference to the full output");
            assert_eq!(content::resolve_content_ref(&source, full).unwrap(), output);
            assert_eq!(content::load_image(&source, &images[0]).unwrap(), b"hello");
        }
        // A reference only reaches events of its own session
        insert_event(&conn, "other", 7, &message("user", "private"));
        let foreign = ContentRef::Sqlite {
            table: "transcript_events".into(),
            id: "7".into(),
            column: "event_json".into(),
            pointer: String::new(),
        };
        assert!(content::resolve_content_ref(&source, &foreign).is_err());

        assert!(search_revision::SqliteRevisions::default()
            .fingerprint(&source)
            .is_ok());
        let error = crate::session_manager::delete_session("openclaw", "sid", &source_path)
            .expect_err("deleting belongs to OpenClaw");
        assert!(error.contains("in OpenClaw"), "{error}");
    }

    #[test]
    #[serial_test::serial]
    fn a_source_must_be_an_agent_store() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());
        let (db_path, _conn) = agent_store(temp.path());
        let agent = temp.path().join(".openclaw/agents/main");
        let misplaced = agent.join(STORE_FILE);
        let outside = temp.path().join(STORE_FILE);
        std::fs::copy(&db_path, &misplaced).expect("copy");
        std::fs::copy(&db_path, &outside).expect("copy");

        let validate = |path: &Path| {
            crate::session_manager::content::validate_source(
                "openclaw",
                &format!("openclaw-sqlite:{}:sid", path.display()),
            )
        };
        assert!(validate(&db_path).is_ok());
        assert!(validate(&misplaced).is_err());
        assert!(validate(&outside).is_err());
    }

    #[test]
    fn sqlite_source_keeps_colons_in_the_database_path() {
        assert_eq!(
            parse_sqlite_source(r"openclaw-sqlite:C:\Users\u\openclaw-agent.sqlite:sid"),
            Some((
                PathBuf::from(r"C:\Users\u\openclaw-agent.sqlite"),
                "sid".to_string()
            ))
        );
        assert_eq!(parse_sqlite_source("openclaw-sqlite::sid"), None);
        assert_eq!(parse_sqlite_source("openclaw-sqlite:/x.sqlite:"), None);
    }

    #[test]
    fn transcript_follows_the_active_index_and_falls_back_without_one() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(OPENCLAW_TEST_SCHEMA).expect("schema");
        insert_event(&conn, "s", 0, &message("user", "A"));
        insert_event(&conn, "s", 1, &message("assistant", "rewound"));
        insert_compressed_event(&conn, "s", 2, &message("assistant", "Z"));
        conn.execute(
            "INSERT INTO transcript_events VALUES ('s', 3, '{not-json', NULL, NULL)",
            [],
        )
        .expect("insert malformed event");

        let load = || transcript_from_store(&conn, "s").expect("load");
        assert_eq!(
            texts(&load()),
            ["A", "rewound", "Z"],
            "index has no rows yet"
        );

        // Positions deliberately differ from seq order
        conn.execute_batch(
            "INSERT INTO session_transcript_active_events VALUES
                ('s', 0, 2), ('s', 1, 0), ('s', 2, 3);",
        )
        .expect("insert active events");
        assert_eq!(texts(&load()), ["Z", "A"]);

        conn.execute_batch("DROP TABLE session_transcript_active_events")
            .expect("drop index");
        assert_eq!(texts(&load()), ["A", "rewound", "Z"]);
    }

    #[test]
    fn archived_events_are_reported_once() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(OPENCLAW_TEST_SCHEMA).expect("schema");
        insert_archived_event(&conn, "s", 0);
        insert_archived_event(&conn, "s", 1);
        insert_event(&conn, "s", 2, &message("user", "still here"));

        let messages = transcript_from_store(&conn, "s").expect("load");
        assert_eq!(messages.len(), 2);
        assert!(matches!(
            messages[0].blocks[..],
            [SessionBlock::Event {
                kind: EventKind::ColdStorage,
                ..
            }]
        ));
        assert_eq!(messages[1].content, "still here");
    }
}
