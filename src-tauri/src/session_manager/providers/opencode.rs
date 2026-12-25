use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use crate::session_manager::{SessionMessage, SessionMeta};

use super::blocks::assign_turn_ids;
use super::opencode_blocks::{message_from_parts, PartLocator};
use super::utils::{parse_timestamp_to_ms, path_basename, truncate_summary, ScanStatus};

const PROVIDER_ID: &str = "opencode";

/// Validate that a legacy OpenCode JSON ID is a single normal path component
/// with no separators, traversal segments, or NUL bytes.
fn is_safe_path_component(id: &str) -> bool {
    if id.is_empty() || id.contains(['/', '\\', '\0']) {
        return false;
    }
    let mut components = Path::new(id).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    )
}

/// Resolve `base_dir.join(id)` while verifying that `id` is a single safe path
/// component, the target is not a symlink, and any existing target canonicalizes
/// strictly inside `base_dir`. Non-existent targets are allowed so deletion of
/// sessions without part directories still succeeds.
fn resolve_confined_child(base_dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_safe_path_component(id) {
        return Err(format!("Invalid OpenCode storage path component: {id:?}"));
    }

    let candidate = base_dir.join(id);
    match std::fs::symlink_metadata(&candidate) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Refusing to access symlinked OpenCode storage path: {}",
                    candidate.display()
                ));
            }
            let canonical_base = base_dir.canonicalize().map_err(|e| {
                format!(
                    "Failed to canonicalize OpenCode base directory {}: {e}",
                    base_dir.display()
                )
            })?;
            let canonical_target = candidate.canonicalize().map_err(|e| {
                format!(
                    "Failed to canonicalize OpenCode storage path {}: {e}",
                    candidate.display()
                )
            })?;
            if !canonical_target.starts_with(&canonical_base) || canonical_target == canonical_base
            {
                return Err(format!(
                    "OpenCode storage path escapes base directory: {}",
                    candidate.display()
                ));
            }
            Ok(candidate)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(candidate),
        Err(err) => Err(format!(
            "Failed to inspect OpenCode storage path {}: {err}",
            candidate.display()
        )),
    }
}

/// Return the OpenCode base directory (`$XDG_DATA_HOME/opencode`).
///
/// Respects `XDG_DATA_HOME` on all platforms; falls back to
/// `~/.local/share/opencode/`.
pub(crate) fn get_opencode_base_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("opencode");
        }
    }
    crate::config::get_home_dir().join(".local/share/opencode")
}

/// Return the OpenCode JSON storage directory (legacy flat-file layout).
pub(crate) fn get_opencode_data_dir() -> PathBuf {
    get_opencode_base_dir().join("storage")
}

fn get_opencode_db_path() -> PathBuf {
    crate::opencode_config::get_opencode_db_path()
}

/// OpenCode SQLite schema layout.
///
/// V1 uses `session` / `message` / `part` tables; V2 (OpenCode 2.x) migrates
/// sessions into `session_v2` / `session_message` and stops writing V1 tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenCodeSchema {
    V1,
    V2,
}

fn detect_schema(conn: &Connection) -> OpenCodeSchema {
    if sqlite_table_exists(conn, "session_v2") && sqlite_table_exists(conn, "session_message") {
        OpenCodeSchema::V2
    } else {
        OpenCodeSchema::V1
    }
}

fn sqlite_table_exists(conn: &Connection, table: &str) -> bool {
    sqlite_table_exists_with_status(conn, table, &mut ScanStatus::default())
}

fn sqlite_table_exists_with_status(
    conn: &Connection,
    table: &str,
    status: &mut ScanStatus,
) -> bool {
    status
        .record(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get(0),
        ))
        .unwrap_or(false)
}

/// Read the V1→V2 migration cutoff timestamp (`migration.v1-v2`) from the `kv` table.
///
/// If migration completed (`phase == "completed"`), returns the marker timestamp
/// so pre-migration sessions that were subsequently deleted in 2.x remain hidden.
/// If migration was interrupted (phase is not "completed") or absent, returns 0 so
/// unmigrated V1 sessions are not hidden.
fn get_v2_migration_cutoff_ts_with_status(conn: &Connection, status: &mut ScanStatus) -> i64 {
    if !sqlite_table_exists_with_status(conn, "kv", status) {
        return 0;
    }
    let row = status
        .record(
            conn.query_row(
                "SELECT value, max(coalesce(time_created, 0), coalesce(time_updated, 0)) \
         FROM kv WHERE key = 'migration.v1-v2'",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional(),
        )
        .flatten();
    match row {
        Some((value, ts)) => {
            let is_completed = serde_json::from_str::<Value>(&value)
                .ok()
                .and_then(|v| {
                    v.get("phase")
                        .and_then(Value::as_str)
                        .map(|p| p == "completed")
                })
                .unwrap_or(false);
            if is_completed {
                ts
            } else {
                0
            }
        }
        None => 0,
    }
}

/// Scan sessions from both the legacy JSON files and the newer SQLite database,
/// merging results with SQLite taking precedence on ID conflicts.
pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let json_sessions = scan_sessions_json(status);
    let sqlite_sessions = scan_sessions_sqlite_with_status(status);

    if sqlite_sessions.is_empty() {
        return json_sessions;
    }
    if json_sessions.is_empty() {
        return sqlite_sessions;
    }

    // Deduplicate: keep SQLite version when the same session_id exists in both
    let sqlite_ids: std::collections::HashSet<String> = sqlite_sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect();

    let mut merged = sqlite_sessions;
    for s in json_sessions {
        if !sqlite_ids.contains(&s.session_id) {
            merged.push(s);
        }
    }
    merged
}

fn scan_sessions_json(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let storage = get_opencode_data_dir();
    let session_dir = storage.join("session");

    let mut json_files = Vec::new();
    collect_json_files_with_status(&session_dir, &mut json_files, status);

    let mut sessions = Vec::new();
    for path in json_files {
        if let Some(meta) = parse_session_with_status(&storage, &path, status) {
            sessions.push(meta);
        }
    }
    sessions
}

/// Parse a SQLite source reference in the format `sqlite:<db_path>:<session_id>`.
///
/// Uses `rfind(":ses_")` to split the path from the session ID because the
/// db path itself may contain colons (e.g. `C:\Users\...` on Windows).
/// This relies on the OpenCode convention that session IDs start with `ses_`.
pub(crate) fn parse_sqlite_source(source: &str) -> Option<(PathBuf, String)> {
    let rest = source.strip_prefix("sqlite:")?;
    let sep = rest.rfind(":ses_")?;
    let db_path = PathBuf::from(&rest[..sep]);
    let session_id = rest[sep + 1..].to_string();
    Some((db_path, session_id))
}

#[cfg(test)]
fn scan_sessions_sqlite() -> Vec<SessionMeta> {
    scan_sessions_sqlite_with_status(&mut ScanStatus::default())
}

fn scan_sessions_sqlite_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let db_path = get_opencode_db_path();
    if status.metadata(&db_path).is_none() {
        return Vec::new();
    }

    let conn = match Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(error) => {
            status.record::<(), _>(Err(error));
            return Vec::new();
        }
    };

    let schema = if sqlite_table_exists_with_status(&conn, "session_v2", status)
        && sqlite_table_exists_with_status(&conn, "session_message", status)
    {
        OpenCodeSchema::V2
    } else {
        OpenCodeSchema::V1
    };
    let db_display = db_path.display().to_string();

    match schema {
        OpenCodeSchema::V1 => scan_sessions_sqlite_v1(&conn, &db_display, status),
        OpenCodeSchema::V2 => scan_sessions_sqlite_v2(&conn, &db_display, status),
    }
}

fn parse_sqlite_session_row(
    row: &rusqlite::Row<'_>,
    db_display: &str,
) -> rusqlite::Result<SessionMeta> {
    let session_id: String = row.get(0)?;
    let title: String = row.get(1)?;
    let directory: String = row.get(2)?;
    let created: i64 = row.get(3)?;
    let updated: i64 = row.get(4)?;

    let display_title = if title.trim().is_empty() {
        path_basename(&directory)
    } else {
        Some(title)
    };
    Ok(SessionMeta {
        provider_id: PROVIDER_ID.to_string(),
        session_id: session_id.clone(),
        title: display_title.clone(),
        summary: display_title,
        project_dir: if directory.is_empty() {
            None
        } else {
            Some(directory)
        },
        created_at: Some(created),
        last_active_at: Some(updated),
        source_path: Some(format!("sqlite:{db_display}:{session_id}")),
        resume_command: Some(format!("opencode -s {session_id}")),
    })
}

fn scan_sessions_sqlite_v1(
    conn: &Connection,
    db_display: &str,
    status: &mut ScanStatus,
) -> Vec<SessionMeta> {
    let sql = "SELECT id, COALESCE(title, ''), directory, time_created, time_updated \
               FROM session ORDER BY time_updated DESC";

    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(error) => {
            status.record::<(), _>(Err(error));
            return Vec::new();
        }
    };

    let iter = match stmt.query_map([], |row| parse_sqlite_session_row(row, db_display)) {
        Ok(rows) => rows,
        Err(error) => {
            status.record::<(), _>(Err(error));
            return Vec::new();
        }
    };

    iter.filter_map(|row| status.record(row)).collect()
}

fn scan_sessions_sqlite_v2(
    conn: &Connection,
    db_display: &str,
    status: &mut ScanStatus,
) -> Vec<SessionMeta> {
    let sql = "SELECT s.id, \
                      COALESCE(s.title, ''), \
                      s.directory, \
                      s.time_created, \
                      MAX(s.time_updated, COALESCE(MAX(m.time_updated), s.time_updated)) AS last_active_at \
               FROM session_v2 s \
               LEFT JOIN session_message m ON m.session_id = s.id \
               GROUP BY s.id \
               ORDER BY last_active_at DESC";

    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(error) => {
            status.record::<(), _>(Err(error));
            return Vec::new();
        }
    };

    let iter = match stmt.query_map([], |row| parse_sqlite_session_row(row, db_display)) {
        Ok(rows) => rows,
        Err(error) => {
            status.record::<(), _>(Err(error));
            return Vec::new();
        }
    };

    let mut sessions: Vec<SessionMeta> = iter.filter_map(|row| status.record(row)).collect();

    // Include V1 sessions for mixed V1/V2 databases (e.g. user tested 2.x beta then continued on 1.x,
    // or migration was interrupted).
    if sqlite_table_exists_with_status(conn, "session", status) {
        let cutoff_ts = get_v2_migration_cutoff_ts_with_status(conn, status);
        let v1_sql = "SELECT id, COALESCE(title, ''), directory, time_created, time_updated \
                      FROM session \
                      WHERE time_updated > ?1 \
                      ORDER BY time_updated DESC";
        if let Some(mut v1_stmt) = status.record(conn.prepare(v1_sql)) {
            if let Some(rows) = status.record(
                v1_stmt.query_map([cutoff_ts], |row| parse_sqlite_session_row(row, db_display)),
            ) {
                let mut session_index_by_id: HashMap<String, usize> = sessions
                    .iter()
                    .enumerate()
                    .map(|(i, s)| (s.session_id.clone(), i))
                    .collect();

                for v1_meta in rows.filter_map(|row| status.record(row)) {
                    if let Some(&idx) = session_index_by_id.get(&v1_meta.session_id) {
                        if v1_meta.last_active_at > sessions[idx].last_active_at {
                            let v2_title = sessions[idx].title.take();
                            let v2_summary = sessions[idx].summary.take();
                            let mut meta = v1_meta;
                            if (meta.title.is_none()
                                || meta.title
                                    == path_basename(meta.project_dir.as_deref().unwrap_or("")))
                                && v2_title.is_some()
                            {
                                meta.title = v2_title;
                                meta.summary = v2_summary;
                            }
                            sessions[idx] = meta;
                        }
                    } else {
                        session_index_by_id.insert(v1_meta.session_id.clone(), sessions.len());
                        sessions.push(v1_meta);
                    }
                }
                sessions.sort_by_key(|s| std::cmp::Reverse(s.last_active_at));
            }
        }
    }

    sessions
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    // `path` is the message directory: storage/message/{sessionID}/
    if !path.is_dir() {
        return Err(format!("Message directory not found: {}", path.display()));
    }

    let storage = path
        .parent()
        .and_then(|p| p.parent())
        .ok_or_else(|| "Cannot determine storage root from message path".to_string())?;

    let mut msg_files = Vec::new();
    collect_json_files(path, &mut msg_files);

    // (created_ts, message_id, message)
    let mut entries: Vec<(i64, String, SessionMessage)> = Vec::new();

    for msg_path in &msg_files {
        let Some(value) = read_json(msg_path) else {
            continue;
        };
        let Some(msg_id) = value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| is_safe_path_component(id))
        else {
            continue;
        };
        let role = value
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let created_ts = value
            .get("time")
            .and_then(|t| t.get("created"))
            .and_then(parse_timestamp_to_ms)
            .unwrap_or(0);

        // storage/part/{messageID}/ 下的 part 文件；part id 按时间递增，按文件名排序即生成顺序
        let mut part_files = Vec::new();
        if let Ok(part_dir) = resolve_confined_child(&storage.join("part"), msg_id) {
            collect_json_files(&part_dir, &mut part_files);
        }
        part_files.sort();
        let parts: Vec<(PartLocator, Value)> = part_files
            .iter()
            .filter_map(|part_path| {
                let part = read_json(part_path)?;
                let rel_path = part_path
                    .strip_prefix(storage)
                    .ok()?
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                Some((PartLocator::File { rel_path }, part))
            })
            .collect();

        let ts = (created_ts > 0).then_some(created_ts);
        let message = message_from_parts(role, Some(msg_id.to_string()), ts, &value, &parts);
        if message.is_empty() {
            continue;
        }
        entries.push((created_ts, msg_id.to_string(), message));
    }

    // Sort by created timestamp, then by (time-ordered) message id
    entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));

    let mut messages: Vec<SessionMessage> = entries.into_iter().map(|(_, _, m)| m).collect();
    assign_turn_ids(&mut messages);
    Ok(messages)
}

fn read_json(path: &Path) -> Option<Value> {
    let data = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&data).ok()
}

/// Load messages from the OpenCode SQLite database for a given source reference.
///
/// Supports both V1 (`message` + `part` tables) and V2 (`session_message` table).
pub fn load_messages_sqlite(source: &str) -> Result<Vec<SessionMessage>, String> {
    let (db_path, session_id) = parse_sqlite_source(source)
        .ok_or_else(|| format!("Invalid SQLite source reference: {source}"))?;

    let conn = Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("Failed to open OpenCode database: {e}"))?;

    let schema = detect_schema(&conn);

    match schema {
        OpenCodeSchema::V1 => load_messages_sqlite_v1(&conn, &session_id),
        OpenCodeSchema::V2 => {
            // In a mixed V1/V2 database, load messages from whichever table is newer
            // or actually contains the session.
            let in_session_v2 = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM session_v2 WHERE id = ?1)",
                    [&session_id],
                    |row| row.get(0),
                )
                .unwrap_or(false);

            if in_session_v2 {
                let prefer_v1 = if sqlite_table_exists(&conn, "message") {
                    let v1_msg_ts: Option<i64> = if sqlite_table_exists(&conn, "part") {
                        conn.query_row(
                            "SELECT MAX(ts) FROM ( \
                                 SELECT MAX(time_created) AS ts FROM message WHERE session_id = ?1 \
                                 UNION ALL \
                                 SELECT MAX(time_created) AS ts FROM part WHERE session_id = ?1 \
                             )",
                            [&session_id],
                            |row| row.get(0),
                        )
                        .ok()
                        .flatten()
                    } else {
                        conn.query_row(
                            "SELECT MAX(time_created) FROM message WHERE session_id = ?1",
                            [&session_id],
                            |row| row.get(0),
                        )
                        .ok()
                        .flatten()
                    };

                    let v2_msg_ts: Option<i64> = if sqlite_table_exists(&conn, "session_message") {
                        conn.query_row(
                            "SELECT MAX(ts) FROM ( \
                                 SELECT MAX(time_updated) AS ts FROM session_message WHERE session_id = ?1 \
                                 UNION ALL \
                                 SELECT MAX(time_created) AS ts FROM session_message WHERE session_id = ?1 \
                             )",
                            [&session_id],
                            |row| row.get(0),
                        )
                        .ok()
                        .flatten()
                    } else {
                        None
                    };

                    match (v1_msg_ts, v2_msg_ts) {
                        (Some(v1), Some(v2)) => v1 > v2,
                        (Some(_), None) => true,
                        _ => false,
                    }
                } else {
                    false
                };

                if prefer_v1 {
                    load_messages_sqlite_v1(&conn, &session_id)
                } else {
                    load_messages_sqlite_v2(&conn, &session_id)
                }
            } else if sqlite_table_exists(&conn, "message") {
                load_messages_sqlite_v1(&conn, &session_id)
            } else {
                load_messages_sqlite_v2(&conn, &session_id)
            }
        }
    }
}

fn load_messages_sqlite_v1(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionMessage>, String> {
    let mut msg_stmt = conn
        .prepare(
            "SELECT id, time_created, data FROM message WHERE session_id = ?1 \
             ORDER BY time_created ASC, id ASC",
        )
        .map_err(|e| format!("Failed to prepare message query: {e}"))?;

    let msg_rows = msg_stmt
        .query_map([session_id], |row| {
            let id: String = row.get(0)?;
            let ts: i64 = row.get(1)?;
            let data: String = row.get(2)?;
            Ok((id, ts, data))
        })
        .map_err(|e| format!("Failed to query messages: {e}"))?;

    let mut part_stmt = conn
        .prepare(
            "SELECT id, message_id, data FROM part WHERE session_id = ?1 \
             ORDER BY time_created ASC, id ASC",
        )
        .map_err(|e| format!("Failed to prepare part query: {e}"))?;

    let part_rows = part_stmt
        .query_map([session_id], |row| {
            let part_id: String = row.get(0)?;
            let message_id: String = row.get(1)?;
            let data: String = row.get(2)?;
            Ok((part_id, message_id, data))
        })
        .map_err(|e| format!("Failed to query parts: {e}"))?;

    let mut parts_map: HashMap<String, Vec<(PartLocator, Value)>> = HashMap::new();
    for (part_id, message_id, data) in part_rows.flatten() {
        let Ok(part) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let locator = PartLocator::Sqlite {
            table: "part",
            id: part_id,
            base: String::new(),
        };
        parts_map
            .entry(message_id)
            .or_default()
            .push((locator, part));
    }

    let mut messages = Vec::new();
    for (msg_id, ts, data) in msg_rows.flatten() {
        let Ok(msg_value) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let role = msg_value
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let parts = parts_map.remove(&msg_id).unwrap_or_default();
        let message = message_from_parts(role, Some(msg_id), Some(ts), &msg_value, &parts);
        if !message.is_empty() {
            messages.push(message);
        }
    }

    assign_turn_ids(&mut messages);
    Ok(messages)
}

fn load_messages_sqlite_v2(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionMessage>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, type, time_created, data \
             FROM session_message \
             WHERE session_id = ?1 \
             ORDER BY seq ASC, rowid ASC",
        )
        .map_err(|e| format!("Failed to prepare V2 message query: {e}"))?;

    let rows = stmt
        .query_map([session_id], |row| {
            let id: String = row.get(0)?;
            let msg_type: String = row.get(1)?;
            let ts: i64 = row.get(2)?;
            let data: String = row.get(3)?;
            Ok((id, msg_type, ts, data))
        })
        .map_err(|e| format!("Failed to query V2 messages: {e}"))?;

    let mut split_parts = load_session_parts(conn, session_id);
    let mut messages = Vec::new();
    for (row_id, msg_type, ts, data) in rows.flatten() {
        let Ok(msg_value) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        if !matches!(msg_type.as_str(), "user" | "assistant" | "system") {
            continue;
        }

        // user 优先取 `text`；其余取 `content[]`（结构同 v1 parts），最后退回 `text`
        let text_part = |text: &str| {
            (
                PartLocator::Sqlite {
                    table: "session_message",
                    id: row_id.clone(),
                    base: String::new(),
                },
                serde_json::json!({ "type": "text", "text": text }),
            )
        };
        let mut parts: Vec<(PartLocator, Value)> = match (
            msg_type.as_str(),
            msg_value.get("text").and_then(Value::as_str),
            msg_value.get("content"),
        ) {
            ("user" | "system", Some(text), _) => vec![text_part(text)],
            (_, _, Some(Value::Array(items))) if msg_type != "system" => items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    (
                        PartLocator::Sqlite {
                            table: "session_message",
                            id: row_id.clone(),
                            base: format!("/content/{i}"),
                        },
                        item.clone(),
                    )
                })
                .collect(),
            (_, _, Some(Value::String(text))) if msg_type == "user" => vec![text_part(text)],
            (_, Some(text), _) => vec![text_part(text)],
            _ => Vec::new(),
        };
        // 2.4+ 的 assistant 行只剩空 `content: []`，parts 在 `session_part`；与 OpenCode
        // 读取时一致：先放拆出的 parts，再接旧版本写回的内联 content
        if msg_type == "assistant" {
            if let Some(mut split) = split_parts.remove(&row_id) {
                if matches!(msg_value.get("content"), Some(Value::Array(_))) {
                    split.append(&mut parts);
                }
                parts = split;
            }
        }

        let message = message_from_parts(
            &msg_type,
            Some(row_id.clone()),
            Some(ts),
            &msg_value,
            &parts,
        );
        if !message.is_empty() {
            messages.push(message);
        }
    }

    assign_turn_ids(&mut messages);
    Ok(messages)
}

/// OpenCode 2.4+（迁移 `20261029002625_session_part`）把 assistant 的每个 part 拆成
/// `session_part` 一行，主键 `(message_id, ordinal)`。旧库没有这张表时返回空表。
/// 读取失败时同样退回空表：仍能显示内联 content，不让整段会话加载失败。
fn load_session_parts(
    conn: &Connection,
    session_id: &str,
) -> HashMap<String, Vec<(PartLocator, Value)>> {
    let mut map: HashMap<String, Vec<(PartLocator, Value)>> = HashMap::new();
    if !sqlite_table_exists(conn, "session_part") {
        return map;
    }
    let Ok(mut stmt) = conn.prepare(
        "SELECT message_id, ordinal, type, data FROM session_part \
         WHERE session_id = ?1 ORDER BY message_id ASC, ordinal ASC",
    ) else {
        return map;
    };
    let Ok(rows) = stmt.query_map([session_id], |row| {
        let message_id: String = row.get(0)?;
        let ordinal: i64 = row.get(1)?;
        let part_type: String = row.get(2)?;
        let data: String = row.get(3)?;
        Ok((message_id, ordinal, part_type, data))
    }) else {
        return map;
    };
    for (message_id, ordinal, part_type, data) in rows.flatten() {
        let Ok(mut part) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        // OpenCode 解码时以 `type` 列为准
        if let Value::Object(obj) = &mut part {
            obj.insert("type".to_string(), Value::String(part_type));
        }
        let locator = PartLocator::Sqlite {
            table: "session_part",
            id: format!("{message_id}:{ordinal}"),
            base: String::new(),
        };
        map.entry(message_id).or_default().push((locator, part));
    }
    map
}

pub fn delete_session(storage: &Path, path: &Path, session_id: &str) -> Result<bool, String> {
    if !is_safe_path_component(session_id) {
        return Err(format!("Invalid OpenCode session ID: {session_id:?}"));
    }

    if path.file_name().and_then(|name| name.to_str()) != Some(session_id) {
        return Err(format!(
            "OpenCode session path does not match session ID: expected {session_id}, found {}",
            path.display()
        ));
    }

    let message_root = storage.join("message");
    let expected_message_dir = resolve_confined_child(&message_root, session_id)?;
    let path_matches = match (
        path.canonicalize().ok(),
        expected_message_dir.canonicalize().ok(),
    ) {
        (Some(actual), Some(expected)) => actual == expected,
        _ => path == expected_message_dir,
    };
    if !path_matches {
        return Err(format!(
            "OpenCode session path escapes message storage root: {}",
            path.display()
        ));
    }

    let mut message_files = Vec::new();
    collect_json_files(path, &mut message_files);

    let mut message_ids = Vec::new();
    for message_path in &message_files {
        let data = match std::fs::read_to_string(message_path) {
            Ok(data) => data,
            Err(_) => continue,
        };
        let value: Value = match serde_json::from_str(&data) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if let Some(message_id) = value.get("id").and_then(Value::as_str) {
            message_ids.push(message_id.to_string());
        }
    }

    let part_root = storage.join("part");
    let mut confined_part_dirs = Vec::with_capacity(message_ids.len());
    for message_id in &message_ids {
        confined_part_dirs.push(resolve_confined_child(&part_root, message_id)?);
    }

    let session_diff_path =
        resolve_confined_child(&storage.join("session_diff"), &format!("{session_id}.json"))?;

    for part_dir in &confined_part_dirs {
        remove_dir_all_if_exists(part_dir).map_err(|e| {
            format!(
                "Failed to delete OpenCode part directory {}: {e}",
                part_dir.display()
            )
        })?;
    }

    remove_file_if_exists(&session_diff_path).map_err(|e| {
        format!(
            "Failed to delete OpenCode session diff {}: {e}",
            session_diff_path.display()
        )
    })?;

    remove_dir_all_if_exists(path).map_err(|e| {
        format!(
            "Failed to delete OpenCode message directory {}: {e}",
            path.display()
        )
    })?;

    if let Some(session_file) = find_session_file(storage, session_id) {
        remove_file_if_exists(&session_file).map_err(|e| {
            format!(
                "Failed to delete OpenCode session file {}: {e}",
                session_file.display()
            )
        })?;
    }

    Ok(true)
}

/// Delete a session from the OpenCode SQLite database.
pub fn delete_session_sqlite(session_id: &str, source: &str) -> Result<bool, String> {
    let (db_path, ref_session_id) = parse_sqlite_source(source)
        .ok_or_else(|| format!("Invalid SQLite source reference: {source}"))?;
    let db_path = db_path
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize SQLite database path: {e}"))?;
    let expected_db_path = get_opencode_db_path()
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize expected OpenCode database path: {e}"))?;

    if ref_session_id != session_id {
        return Err(format!(
            "OpenCode SQLite session ID mismatch: expected {session_id}, found {ref_session_id}"
        ));
    }
    if db_path != expected_db_path {
        return Err("SQLite path does not match expected OpenCode database".to_string());
    }

    let conn =
        Connection::open(&db_path).map_err(|e| format!("Failed to open OpenCode database: {e}"))?;

    let schema = detect_schema(&conn);

    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("Failed to begin transaction: {e}"))?;

    let deleted = match schema {
        OpenCodeSchema::V2 => {
            tx.execute(
                "DELETE FROM session_message WHERE session_id = ?1",
                [session_id],
            )
            .map_err(|e| format!("Failed to delete OpenCode V2 messages: {e}"))?;

            // Best-effort cleanup of auxiliary V2 tables whose schema may evolve
            for child in [
                "session_part",
                "session_pending",
                "session_inbox",
                "instruction_entry",
                "instruction_state",
            ] {
                if sqlite_table_exists(&tx, child) {
                    let _ = tx.execute(
                        &format!("DELETE FROM {child} WHERE session_id = ?1"),
                        [session_id],
                    );
                }
            }
            if sqlite_table_exists(&tx, "event_sequence") {
                let _ = tx.execute(
                    "DELETE FROM event_sequence WHERE aggregate_id = ?1",
                    [session_id],
                );
            }
            let mut deleted_count = tx
                .execute("DELETE FROM session_v2 WHERE id = ?1", [session_id])
                .map_err(|e| format!("Failed to delete OpenCode V2 session: {e}"))?;

            // Also clean up legacy V1 tables if present (for mixed databases or migrated sessions)
            if sqlite_table_exists(&tx, "session") {
                if sqlite_table_exists(&tx, "part") {
                    tx.execute("DELETE FROM part WHERE session_id = ?1", [session_id])
                        .map_err(|e| format!("Failed to delete OpenCode parts: {e}"))?;
                }
                if sqlite_table_exists(&tx, "message") {
                    tx.execute("DELETE FROM message WHERE session_id = ?1", [session_id])
                        .map_err(|e| format!("Failed to delete OpenCode messages: {e}"))?;
                }
                let v1_deleted = tx
                    .execute("DELETE FROM session WHERE id = ?1", [session_id])
                    .map_err(|e| format!("Failed to delete OpenCode legacy session: {e}"))?;
                deleted_count += v1_deleted;
            }

            deleted_count
        }
        OpenCodeSchema::V1 => {
            if sqlite_table_exists(&tx, "part") {
                tx.execute("DELETE FROM part WHERE session_id = ?1", [session_id])
                    .map_err(|e| format!("Failed to delete OpenCode parts: {e}"))?;
            }
            if sqlite_table_exists(&tx, "message") {
                tx.execute("DELETE FROM message WHERE session_id = ?1", [session_id])
                    .map_err(|e| format!("Failed to delete OpenCode messages: {e}"))?;
            }
            tx.execute("DELETE FROM session WHERE id = ?1", [session_id])
                .map_err(|e| format!("Failed to delete OpenCode session: {e}"))?
        }
    };

    tx.commit()
        .map_err(|e| format!("Failed to commit session deletion: {e}"))?;

    Ok(deleted > 0)
}

fn parse_session_with_status(
    storage: &Path,
    path: &Path,
    status: &mut ScanStatus,
) -> Option<SessionMeta> {
    let data = status.record(std::fs::read_to_string(path))?;
    let value: Value = serde_json::from_str(&data).ok()?;

    let session_id = value.get("id").and_then(Value::as_str)?.to_string();
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let directory = value
        .get("directory")
        .and_then(Value::as_str)
        .map(|s| s.to_string());

    let created_at = value
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(parse_timestamp_to_ms);
    let updated_at = value
        .get("time")
        .and_then(|t| t.get("updated"))
        .and_then(parse_timestamp_to_ms);

    // Derive title from directory basename if no explicit title
    let has_title = title.is_some();
    let display_title = title.or_else(|| {
        directory
            .as_deref()
            .and_then(path_basename)
            .map(|s| s.to_string())
    });

    // Build source_path = message directory for this session only if session_id
    // is a safe single path component (never join untrusted traversal IDs).
    let source_path = if is_safe_path_component(&session_id) {
        Some(
            storage
                .join("message")
                .join(&session_id)
                .to_string_lossy()
                .to_string(),
        )
    } else {
        None
    };

    // Skip expensive I/O if title already available from session JSON
    let summary = if has_title {
        display_title.clone()
    } else if is_safe_path_component(&session_id) {
        get_first_user_summary(storage, &session_id)
    } else {
        None
    };

    Some(SessionMeta {
        provider_id: PROVIDER_ID.to_string(),
        session_id: session_id.clone(),
        title: display_title,
        summary,
        project_dir: directory,
        created_at,
        last_active_at: updated_at.or(created_at),
        source_path,
        resume_command: Some(format!("opencode -s {session_id}")),
    })
}

/// Read the first user message's first text part to use as summary.
fn get_first_user_summary(storage: &Path, session_id: &str) -> Option<String> {
    let msg_dir = resolve_confined_child(&storage.join("message"), session_id).ok()?;
    if !msg_dir.is_dir() {
        return None;
    }

    let mut msg_files = Vec::new();
    collect_json_files(&msg_dir, &mut msg_files);

    // Collect user messages with timestamps for ordering
    let mut user_msgs: Vec<(i64, String)> = Vec::new();
    for msg_path in &msg_files {
        let data = match std::fs::read_to_string(msg_path) {
            Ok(d) => d,
            Err(_) => continue,
        };
        let value: Value = match serde_json::from_str(&data) {
            Ok(v) => v,
            Err(_) => continue,
        };

        if value.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }

        let msg_id = match value.get("id").and_then(Value::as_str) {
            Some(id) if is_safe_path_component(id) => id.to_string(),
            _ => continue,
        };

        let ts = value
            .get("time")
            .and_then(|t| t.get("created"))
            .and_then(parse_timestamp_to_ms)
            .unwrap_or(0);

        user_msgs.push((ts, msg_id));
    }

    user_msgs.sort_by_key(|(ts, _)| *ts);

    // Take first user message and get its parts
    let (_, first_id) = user_msgs.first()?;
    let part_dir = resolve_confined_child(&storage.join("part"), first_id).ok()?;
    let text = collect_parts_text(&part_dir);
    if text.trim().is_empty() {
        return None;
    }
    Some(truncate_summary(&text, 160))
}

/// Collect text content from all parts in a part directory.
fn extract_part_text(part_value: &Value) -> Option<String> {
    match part_value.get("type").and_then(Value::as_str) {
        Some("text") => part_value
            .get("text")
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty())
            .map(|t| t.to_string()),
        Some("tool") => {
            let tool = part_value
                .get("name")
                .or_else(|| part_value.get("tool"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            Some(format!("[Tool: {tool}]"))
        }
        _ => None,
    }
}

fn collect_parts_text(part_dir: &Path) -> String {
    if !part_dir.is_dir() {
        return String::new();
    }

    let mut parts = Vec::new();
    collect_json_files(part_dir, &mut parts);

    let mut texts = Vec::new();
    for part_path in &parts {
        let data = match std::fs::read_to_string(part_path) {
            Ok(d) => d,
            Err(_) => continue,
        };
        let value: Value = match serde_json::from_str(&data) {
            Ok(v) => v,
            Err(_) => continue,
        };

        if let Some(text) = extract_part_text(&value) {
            texts.push(text);
        }
    }

    texts.join("\n")
}

fn collect_json_files(root: &Path, files: &mut Vec<PathBuf>) {
    collect_json_files_with_status(root, files, &mut ScanStatus::default());
}

fn collect_json_files_with_status(root: &Path, files: &mut Vec<PathBuf>, status: &mut ScanStatus) {
    for entry in status.entries(root) {
        let path = entry.path();
        if status.is_dir(&path) {
            collect_json_files_with_status(&path, files, status);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            files.push(path);
        }
    }
}

fn find_session_file(storage: &Path, session_id: &str) -> Option<PathBuf> {
    let session_root = storage.join("session");
    let mut files = Vec::new();
    collect_json_files(&session_root, &mut files);
    let expected = format!("{session_id}.json");

    files
        .into_iter()
        .find(|path| path.file_name().and_then(|name| name.to_str()) == Some(expected.as_str()))
}

fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn remove_dir_all_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_manager::model::SessionBlock;
    use rusqlite::Connection;
    use std::sync::{Mutex, OnceLock};
    use tempfile::tempdir;

    fn opencode_env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn create_sqlite_schema(conn: &Connection) {
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            CREATE TABLE session (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                directory TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );
            CREATE TABLE message (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                data TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES session(id) ON DELETE CASCADE
            );
            CREATE TABLE part (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                message_id TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                data TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES session(id) ON DELETE CASCADE,
                FOREIGN KEY(message_id) REFERENCES message(id) ON DELETE CASCADE
            );
            ",
        )
        .expect("create sqlite schema");
    }

    #[test]
    fn delete_session_removes_session_diff_messages_and_parts() {
        let temp = tempdir().expect("tempdir");
        let storage = temp.path();
        let project_id = "project-123";
        let session_id = "ses_123";
        let session_dir = storage.join("session").join(project_id);
        let message_dir = storage.join("message").join(session_id);
        let session_diff = storage
            .join("session_diff")
            .join(format!("{session_id}.json"));
        let part_dir = storage.join("part").join("msg_1");
        let session_file = session_dir.join(format!("{session_id}.json"));

        std::fs::create_dir_all(&session_dir).expect("create session dir");
        std::fs::create_dir_all(&message_dir).expect("create message dir");
        std::fs::create_dir_all(&part_dir).expect("create part dir");
        std::fs::create_dir_all(storage.join("project")).expect("create project dir");
        std::fs::create_dir_all(storage.join("session_diff")).expect("create session diff dir");

        std::fs::write(
            &session_file,
            format!(
                r#"{{
                  "id": "{session_id}",
                  "projectID": "{project_id}",
                  "directory": "/tmp/project",
                  "time": {{ "created": 1, "updated": 2 }}
                }}"#
            ),
        )
        .expect("write session file");
        std::fs::write(
            message_dir.join("msg_1.json"),
            format!(r#"{{"id":"msg_1","sessionID":"{session_id}","role":"user"}}"#),
        )
        .expect("write message file");
        std::fs::write(
            part_dir.join("prt_1.json"),
            r#"{"id":"prt_1","messageID":"msg_1"}"#,
        )
        .expect("write part file");
        std::fs::write(&session_diff, "[]").expect("write session diff");
        std::fs::write(
            storage.join("project").join(format!("{project_id}.json")),
            r#"{"id":"project-123"}"#,
        )
        .expect("write project file");

        delete_session(storage, &message_dir, session_id).expect("delete session");

        assert!(!session_file.exists());
        assert!(!message_dir.exists());
        assert!(!session_diff.exists());
        assert!(!part_dir.exists());
        assert!(storage
            .join("project")
            .join(format!("{project_id}.json"))
            .exists());
    }

    #[test]
    fn load_messages_includes_tool_parts() {
        let temp = tempdir().expect("tempdir");
        let storage = temp.path();
        let session_id = "ses_test";
        let msg_id = "msg_1";

        let msg_dir = storage.join("message").join(session_id);
        let part_dir = storage.join("part").join(msg_id);
        std::fs::create_dir_all(&msg_dir).expect("create msg dir");
        std::fs::create_dir_all(&part_dir).expect("create part dir");

        std::fs::write(
            msg_dir.join(format!("{msg_id}.json")),
            r#"{"id":"msg_1","role":"assistant","time":{"created":"2026-03-06T10:00:00Z"}}"#,
        )
        .expect("write msg");

        std::fs::write(
            part_dir.join("prt_1.json"),
            r#"{"id":"prt_1","type":"tool","tool":"bash","state":{"status":"completed","input":{"command":"ls"},"output":"file.txt"}}"#,
        )
        .expect("write tool part");

        std::fs::write(
            part_dir.join("prt_2.json"),
            r#"{"id":"prt_2","type":"text","text":"Here are the files."}"#,
        )
        .expect("write text part");

        let msgs = load_messages(&msg_dir).expect("load");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, "assistant");
        assert!(msgs[0].content.contains("[Tool: bash]"));
        assert!(msgs[0].content.contains("Here are the files."));
    }

    #[test]
    fn parse_sqlite_source_accepts_valid_references() {
        let parsed = parse_sqlite_source("sqlite:/tmp/opencode.db:ses_123").expect("valid source");

        assert_eq!(parsed.0, PathBuf::from("/tmp/opencode.db"));
        assert_eq!(parsed.1, "ses_123");
    }

    #[test]
    fn parse_sqlite_source_rejects_invalid_references() {
        assert!(parse_sqlite_source("/tmp/opencode.db:ses_123").is_none());
        assert!(parse_sqlite_source("sqlite:/tmp/opencode.db:msg_123").is_none());
        assert!(parse_sqlite_source("sqlite:/tmp/opencode.db").is_none());
    }

    #[test]
    fn scan_sessions_sqlite_reads_temp_database() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _guard = opencode_env_lock().lock().expect("lock");
        let temp = tempdir().expect("tempdir");
        let original_xdg = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", temp.path());

        let base_dir = temp.path().join("opencode");
        std::fs::create_dir_all(&base_dir).expect("create base dir");
        let db_path = base_dir.join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema(&conn);

        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_1", "", "/tmp/project-a", 1_771_061_953_033_i64, 1_771_061_954_033_i64),
        )
        .expect("insert session 1");
        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_2", "Named Session", "/tmp/project-b", 1_771_061_950_000_i64, 1_771_061_955_000_i64),
        )
        .expect("insert session 2");
        drop(conn);

        let sessions = scan_sessions_sqlite();

        if let Some(value) = original_xdg {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }

        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].session_id, "ses_2");
        assert_eq!(sessions[0].title.as_deref(), Some("Named Session"));
        assert_eq!(sessions[1].session_id, "ses_1");
        assert_eq!(sessions[1].title.as_deref(), Some("project-a"));
        assert_eq!(sessions[1].project_dir.as_deref(), Some("/tmp/project-a"));
        let expected_source = format!("sqlite:{}:ses_1", db_path.display());
        assert_eq!(
            sessions[1].source_path.as_deref(),
            Some(expected_source.as_str())
        );
        assert_eq!(
            sessions[1].resume_command.as_deref(),
            Some("opencode -s ses_1")
        );
    }

    #[test]
    fn load_messages_sqlite_reads_messages_and_parts() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let db_path = temp.path().join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema(&conn);

        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_1", "Session", "/tmp/project-a", 1000_i64, 3000_i64),
        )
        .expect("insert session");
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            ("msg_1", "ses_1", 1000_i64, r#"{"role":"user"}"#),
        )
        .expect("insert message 1");
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            ("msg_2", "ses_1", 2000_i64, r#"{"role":"assistant"}"#),
        )
        .expect("insert message 2");
        conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("prt_1", "ses_1", "msg_1", 1000_i64, r#"{"type":"text","text":"Hello"}"#),
        )
        .expect("insert part 1");
        conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                "prt_2",
                "ses_1",
                "msg_2",
                2000_i64,
                r#"{"type":"tool","tool":"bash"}"#,
            ),
        )
        .expect("insert part 2");
        conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                "prt_3",
                "ses_1",
                "msg_2",
                2001_i64,
                r#"{"type":"text","text":"Done"}"#,
            ),
        )
        .expect("insert part 3");
        drop(conn);

        let source = format!("sqlite:{}:ses_1", db_path.display());
        let messages = load_messages_sqlite(&source).expect("load sqlite messages");

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].content, "Hello");
        assert_eq!(messages[0].ts, Some(1000));
        assert_eq!(messages[1].role, "assistant");
        assert_eq!(messages[1].content, "[Tool: bash]\n\nDone");
        assert_eq!(messages[1].ts, Some(2000));
    }

    #[test]
    fn delete_session_sqlite_removes_session() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _guard = opencode_env_lock().lock().expect("lock");
        let temp = tempdir().expect("tempdir");
        let original_xdg = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", temp.path());

        let base_dir = temp.path().join("opencode");
        std::fs::create_dir_all(&base_dir).expect("create base dir");
        let db_path = base_dir.join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema(&conn);

        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_1", "Session", "/tmp/project-a", 1000_i64, 3000_i64),
        )
        .expect("insert session");
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            ("msg_1", "ses_1", 1000_i64, r#"{"role":"user"}"#),
        )
        .expect("insert message");
        conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("prt_1", "ses_1", "msg_1", 1000_i64, r#"{"type":"text","text":"Hello"}"#),
        )
        .expect("insert part");
        drop(conn);

        let source = format!("sqlite:{}:ses_1", db_path.display());
        let deleted = delete_session_sqlite("ses_1", &source).expect("delete sqlite session");
        assert!(deleted);

        let conn = Connection::open(&db_path).expect("re-open sqlite db");
        let remaining_sessions: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session WHERE id = 'ses_1'",
                [],
                |row| row.get(0),
            )
            .expect("count sessions");
        let remaining_messages: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message WHERE session_id = 'ses_1'",
                [],
                |row| row.get(0),
            )
            .expect("count messages");
        let remaining_parts: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM part WHERE session_id = 'ses_1'",
                [],
                |row| row.get(0),
            )
            .expect("count parts");

        assert_eq!(remaining_sessions, 0);
        assert_eq!(remaining_messages, 0);
        assert_eq!(remaining_parts, 0);

        if let Some(value) = original_xdg {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }
    }

    #[test]
    fn delete_session_sqlite_rejects_foreign_db_path() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _guard = opencode_env_lock().lock().expect("lock");
        let temp = tempdir().expect("tempdir");
        let original_xdg = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", temp.path());

        let expected_base_dir = temp.path().join("opencode");
        std::fs::create_dir_all(&expected_base_dir).expect("create expected base dir");
        let expected_db_path = expected_base_dir.join("opencode.db");
        Connection::open(&expected_db_path).expect("create expected sqlite db");

        let db_path = temp.path().join("foreign.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema(&conn);
        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_1", "Session", "/tmp/project", 1000_i64, 3000_i64),
        )
        .expect("insert session");
        drop(conn);

        let source = format!("sqlite:{}:ses_1", db_path.display());
        let err = delete_session_sqlite("ses_1", &source).expect_err("should reject foreign db");
        assert!(err.contains("expected OpenCode database"));

        if let Some(value) = original_xdg {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }
    }

    fn create_sqlite_schema_v2(conn: &Connection) {
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            CREATE TABLE session_v2 (
                id TEXT PRIMARY KEY,
                title TEXT,
                directory TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );
            CREATE TABLE session_message (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                type TEXT NOT NULL,
                seq INTEGER NOT NULL,
                data TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL,
                FOREIGN KEY(session_id) REFERENCES session_v2(id) ON DELETE CASCADE
            );
            ",
        )
        .expect("create v2 sqlite schema");
    }

    #[test]
    fn scan_sessions_sqlite_v2_reads_temp_database() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _guard = opencode_env_lock().lock().expect("lock");
        let temp = tempdir().expect("tempdir");
        let original_xdg = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", temp.path());

        let base_dir = temp.path().join("opencode");
        std::fs::create_dir_all(&base_dir).expect("create base dir");
        let db_path = base_dir.join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        // V1 tables also exist (empty) after migration
        create_sqlite_schema(&conn);
        create_sqlite_schema_v2(&conn);

        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_1", Option::<&str>::None, "/tmp/project-v2-a", 1_000_i64, 2_000_i64),
        )
        .expect("insert v2 session 1");
        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_2", "V2 Named Session", "/tmp/project-v2-b", 1_500_i64, 2_500_i64),
        )
        .expect("insert v2 session 2");
        // Message in ses_v2_1 has a newer time_updated (3_000) so ses_v2_1 should sort first
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_v2_1", "ses_v2_1", "user", 1_i64, r#"{"text":"hi"}"#, 1_100_i64, 3_000_i64),
        )
        .expect("insert v2 message");
        drop(conn);

        let sessions = scan_sessions_sqlite();

        if let Some(value) = original_xdg {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }

        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].session_id, "ses_v2_1");
        assert_eq!(sessions[0].title.as_deref(), Some("project-v2-a"));
        assert_eq!(sessions[0].last_active_at, Some(3_000));
        assert_eq!(sessions[1].session_id, "ses_v2_2");
        assert_eq!(sessions[1].title.as_deref(), Some("V2 Named Session"));
        assert_eq!(sessions[1].last_active_at, Some(2_500));
    }

    #[test]
    fn load_messages_sqlite_v2_reads_messages() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let db_path = temp.path().join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema_v2(&conn);

        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_1", "Session V2", "/tmp/project-a", 1000_i64, 3000_i64),
        )
        .expect("insert session_v2");
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_1", "ses_v2_1", "user", 1_i64, r#"{"text":"Hello V2"}"#, 1000_i64, 1000_i64),
        )
        .expect("insert user message");
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            (
                "msg_2",
                "ses_v2_1",
                "assistant",
                2_i64,
                r#"{"content":[{"type":"reasoning","text":"thinking"},{"type":"tool","name":"shell","id":"call_1"},{"type":"text","text":"All done in V2"}]}"#,
                2000_i64,
                2500_i64,
            ),
        )
        .expect("insert assistant message");
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_3", "ses_v2_1", "compaction", 3_i64, r#"{"status":"completed"}"#, 2600_i64, 2600_i64),
        )
        .expect("insert compaction message");
        drop(conn);

        let source = format!("sqlite:{}:ses_v2_1", db_path.display());
        let messages = load_messages_sqlite(&source).expect("load v2 sqlite messages");

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].content, "Hello V2");
        assert_eq!(messages[0].ts, Some(1000));
        assert_eq!(messages[1].role, "assistant");
        assert_eq!(messages[1].content, "[Tool: shell] shell\n\nAll done in V2");
        assert_eq!(messages[1].ts, Some(2000));
    }

    #[test]
    fn delete_session_sqlite_v2_removes_session() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _guard = opencode_env_lock().lock().expect("lock");
        let temp = tempdir().expect("tempdir");
        let original_xdg = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", temp.path());

        let base_dir = temp.path().join("opencode");
        std::fs::create_dir_all(&base_dir).expect("create base dir");
        let db_path = base_dir.join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema_v2(&conn);
        create_sqlite_schema_session_part(&conn);

        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_1", "Session V2", "/tmp/project-a", 1000_i64, 3000_i64),
        )
        .expect("insert session_v2");
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_1", "ses_v2_1", "user", 1_i64, r#"{"text":"Hello"}"#, 1000_i64, 1000_i64),
        )
        .expect("insert message");
        conn.execute(
            "INSERT INTO session_part (message_id, session_id, ordinal, type, call_id, time_created, time_updated, data) VALUES ('msg_1', 'ses_v2_1', 0, 'text', NULL, 1, 1, '{}')",
            [],
        )
        .expect("insert part");
        drop(conn);

        let source = format!("sqlite:{}:ses_v2_1", db_path.display());
        let deleted = delete_session_sqlite("ses_v2_1", &source).expect("delete v2 sqlite session");
        assert!(deleted);

        let conn = Connection::open(&db_path).expect("re-open sqlite db");
        let remaining_sessions: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_v2 WHERE id = 'ses_v2_1'",
                [],
                |row| row.get(0),
            )
            .expect("count v2 sessions");
        let remaining_messages: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_message WHERE session_id = 'ses_v2_1'",
                [],
                |row| row.get(0),
            )
            .expect("count v2 messages");
        let remaining_parts: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_part WHERE session_id = 'ses_v2_1'",
                [],
                |row| row.get(0),
            )
            .expect("count v2 parts");

        assert_eq!(remaining_sessions, 0);
        assert_eq!(remaining_messages, 0);
        assert_eq!(remaining_parts, 0);

        if let Some(value) = original_xdg {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }
    }

    /// OpenCode 2.4+ 的 `session_part` 表（迁移 20261029002625_session_part）
    fn create_sqlite_schema_session_part(conn: &Connection) {
        conn.execute_batch(
            "
            CREATE TABLE session_part (
                message_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                ordinal INTEGER NOT NULL,
                type TEXT NOT NULL,
                call_id TEXT,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL,
                data TEXT NOT NULL,
                CONSTRAINT session_part_pk PRIMARY KEY(message_id, ordinal),
                FOREIGN KEY(message_id) REFERENCES session_message(id) ON DELETE CASCADE,
                FOREIGN KEY(session_id) REFERENCES session_v2(id) ON DELETE CASCADE
            );
            ",
        )
        .expect("create session_part table");
    }

    #[test]
    fn load_messages_sqlite_v2_reads_assistant_parts_from_session_part() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let db_path = temp.path().join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema_v2(&conn);
        create_sqlite_schema_session_part(&conn);

        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_p", "Split parts", "/tmp/project-p", 1000_i64, 5000_i64),
        )
        .expect("insert session_v2");
        let insert_message = |id: &str, msg_type: &str, seq: i64, data: &str| {
            conn.execute(
                "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                (id, "ses_p", msg_type, seq, data, 1000 + seq),
            )
            .expect("insert session_message");
        };
        let insert_part = |message_id: &str, ordinal: i64, part_type: &str, data: &str| {
            conn.execute(
                "INSERT INTO session_part (message_id, session_id, ordinal, type, call_id, time_created, time_updated, data) VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?5, ?6)",
                (message_id, "ses_p", ordinal, part_type, 2000 + ordinal, data),
            )
            .expect("insert session_part");
        };
        insert_message("msg_1", "user", 1, r#"{"text":"Hello parts"}"#);
        // 2.4 写法：assistant 行只剩空 content，parts 在 session_part，插入顺序故意打乱
        insert_message("msg_2", "assistant", 2, r#"{"content":[]}"#);
        insert_part(
            "msg_2",
            1,
            "text",
            r#"{"type":"text","text":"Answer from parts"}"#,
        );
        insert_part("msg_2", 0, "reasoning", r#"{"text":"thinking first"}"#);
        // 拆分后旧版本又写回了内联 content：parts 在前，内联在后
        insert_message(
            "msg_3",
            "assistant",
            3,
            r#"{"content":[{"type":"text","text":"inline tail"}]}"#,
        );
        insert_part("msg_3", 0, "text", r#"{"type":"text","text":"split head"}"#);
        // 没有拆分的旧行照旧读内联 content
        insert_message(
            "msg_4",
            "assistant",
            4,
            r#"{"content":[{"type":"text","text":"legacy inline"}]}"#,
        );
        drop(conn);

        let source = format!("sqlite:{}:ses_p", db_path.display());
        let messages = load_messages_sqlite(&source).expect("load split-part messages");

        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0].content, "Hello parts");
        assert_eq!(messages[1].role, "assistant");
        assert_eq!(messages[1].content, "Answer from parts");
        assert!(matches!(
            messages[1].blocks.first(),
            Some(SessionBlock::Thinking { .. })
        ));
        assert_eq!(messages[2].content, "split head\n\ninline tail");
        assert_eq!(messages[3].content, "legacy inline");
    }

    #[test]
    fn load_messages_sqlite_v2_orders_by_seq_instead_of_time_created() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let db_path = temp.path().join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema_v2(&conn);

        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_seq", "Seq Order Test", "/tmp/project-a", 1000_i64, 5000_i64),
        )
        .expect("insert session_v2");

        // seq 1: initial user prompt at t=1000
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_1", "ses_v2_seq", "user", 1_i64, r#"{"text":"First question"}"#, 1000_i64, 1000_i64),
        )
        .expect("insert msg_1");

        // seq 2: assistant reply that was retried later, so time_created was rewritten to 5000
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_2", "ses_v2_seq", "assistant", 2_i64, r#"{"content":[{"type":"text","text":"Retried first answer"}]}"#, 5000_i64, 5000_i64),
        )
        .expect("insert msg_2");

        // seq 3: second user prompt at t=3000 (earlier than msg_2's rewritten time_created)
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_3", "ses_v2_seq", "user", 3_i64, r#"{"text":"Follow-up question"}"#, 3000_i64, 3000_i64),
        )
        .expect("insert msg_3");
        drop(conn);

        let source = format!("sqlite:{}:ses_v2_seq", db_path.display());
        let messages = load_messages_sqlite(&source).expect("load v2 sqlite messages");

        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].content, "First question");
        assert_eq!(messages[1].role, "assistant");
        assert_eq!(messages[1].content, "Retried first answer");
        assert_eq!(messages[2].role, "user");
        assert_eq!(messages[2].content, "Follow-up question");
    }

    #[test]
    fn mixed_v1_v2_database_scans_loads_and_deletes_post_migration_v1_sessions() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _guard = opencode_env_lock().lock().expect("lock");
        let temp = tempdir().expect("tempdir");
        let original_xdg = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", temp.path());

        let base_dir = temp.path().join("opencode");
        std::fs::create_dir_all(&base_dir).expect("create base dir");
        let db_path = base_dir.join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema(&conn);
        create_sqlite_schema_v2(&conn);

        conn.execute_batch(
            "CREATE TABLE kv (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );",
        )
        .expect("create kv table");

        // Migration marker at t = 2000
        conn.execute(
            "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?1, ?2, ?3, ?4)",
            (
                "migration.v1-v2",
                r#"{"phase":"completed"}"#,
                1900_i64,
                2000_i64,
            ),
        )
        .expect("insert migration marker");

        // 1. Pre-migration V1 session not in session_v2 (e.g. deleted in 2.x) -> should NOT be listed
        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v1_deleted_in_v2", "Old Deleted", "/tmp/old", 1000_i64, 1500_i64),
        )
        .expect("insert old v1 session");

        // 2. Migrated session present in both V1 and V2 -> should appear once (from V2)
        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_migrated", "Migrated Session", "/tmp/migrated", 1200_i64, 1800_i64),
        )
        .expect("insert migrated v1 row");
        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_migrated", "Migrated Session", "/tmp/migrated", 1200_i64, 2500_i64),
        )
        .expect("insert migrated v2 row");
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_v2_mig", "ses_migrated", "user", 1_i64, r#"{"text":"From V2 table"}"#, 1200_i64, 2500_i64),
        )
        .expect("insert v2 message");

        // 3. Post-migration V1 session (created when user switched back to 1.x after trying 2.x) -> SHOULD be listed
        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v1_post", "Post Migration 1.x", "/tmp/v1-post", 2800_i64, 3000_i64),
        )
        .expect("insert post-migration v1 session");
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            ("msg_v1_post", "ses_v1_post", 2800_i64, r#"{"role":"user"}"#),
        )
        .expect("insert v1 message");
        conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("prt_v1_post", "ses_v1_post", "msg_v1_post", 2800_i64, r#"{"type":"text","text":"Hello from 1.x after migration"}"#),
        )
        .expect("insert v1 part");
        drop(conn);

        let sessions = scan_sessions_sqlite();
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].session_id, "ses_v1_post");
        assert_eq!(sessions[0].title.as_deref(), Some("Post Migration 1.x"));
        assert_eq!(sessions[0].last_active_at, Some(3000));
        assert_eq!(sessions[1].session_id, "ses_migrated");
        assert_eq!(sessions[1].last_active_at, Some(2500));

        // Load messages for the post-migration V1 session (should read from V1 message/part tables)
        let v1_source = format!("sqlite:{}:ses_v1_post", db_path.display());
        let v1_msgs = load_messages_sqlite(&v1_source).expect("load post-migration v1 messages");
        assert_eq!(v1_msgs.len(), 1);
        assert_eq!(v1_msgs[0].role, "user");
        assert_eq!(v1_msgs[0].content, "Hello from 1.x after migration");

        // Load messages for the V2 session (should read from V2 session_message table)
        let v2_source = format!("sqlite:{}:ses_migrated", db_path.display());
        let v2_msgs = load_messages_sqlite(&v2_source).expect("load v2 messages");
        assert_eq!(v2_msgs.len(), 1);
        assert_eq!(v2_msgs[0].content, "From V2 table");

        // Delete the post-migration V1 session
        assert!(delete_session_sqlite("ses_v1_post", &v1_source).expect("delete v1_post"));
        // Delete the migrated session (should clean up both session_v2 and legacy session)
        assert!(delete_session_sqlite("ses_migrated", &v2_source).expect("delete migrated"));

        let conn = Connection::open(&db_path).expect("re-open sqlite db");
        let remaining_v2: i64 = conn
            .query_row("SELECT COUNT(*) FROM session_v2", [], |row| row.get(0))
            .expect("count v2");
        let remaining_v1_active: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session WHERE id IN ('ses_v1_post', 'ses_migrated')",
                [],
                |row| row.get(0),
            )
            .expect("count v1");
        assert_eq!(remaining_v2, 0);
        assert_eq!(remaining_v1_active, 0);

        if let Some(value) = original_xdg {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }
    }

    #[test]
    #[allow(deprecated)]
    fn session_in_both_tables_continued_in_v1_reads_newer_v1_messages_and_meta() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _guard = opencode_env_lock().lock().expect("lock");
        let temp = tempdir().expect("tempdir");
        let original_xdg = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", temp.path());

        let base_dir = temp.path().join("opencode");
        std::fs::create_dir_all(&base_dir).expect("create base dir");
        let db_path = base_dir.join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema(&conn);
        create_sqlite_schema_v2(&conn);

        conn.execute_batch(
            "CREATE TABLE kv (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );",
        )
        .expect("create kv table");

        // Migration completed at t = 2000
        conn.execute(
            "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?1, ?2, ?3, ?4)",
            (
                "migration.v1-v2",
                r#"{"phase":"completed"}"#,
                1900_i64,
                2000_i64,
            ),
        )
        .expect("insert migration marker");

        // Session exists in V2 with last activity at t = 2000
        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_both", "Session Title", "/tmp/project", 1000_i64, 2000_i64),
        )
        .expect("insert v2 session");
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_v2", "ses_both", "user", 1_i64, r#"{"text":"Old V2 message"}"#, 1000_i64, 2000_i64),
        )
        .expect("insert v2 message");

        // Same session exists in V1, but was continued in 1.x up to t = 3000
        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_both", "Session Title Updated in 1.x", "/tmp/project", 1000_i64, 3000_i64),
        )
        .expect("insert v1 session");
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            ("msg_v1", "ses_both", 3000_i64, r#"{"role":"user"}"#),
        )
        .expect("insert v1 message");
        conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("prt_v1", "ses_both", "msg_v1", 3000_i64, r#"{"type":"text","text":"Continued in V1"}"#),
        )
        .expect("insert v1 part");
        drop(conn);

        // 1. scan_sessions_sqlite must report the newer V1 last_active_at (3000) and updated title
        let sessions = scan_sessions_sqlite();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "ses_both");
        assert_eq!(sessions[0].last_active_at, Some(3000));
        assert_eq!(
            sessions[0].title.as_deref(),
            Some("Session Title Updated in 1.x")
        );

        // 2. load_messages_sqlite must load the newer V1 messages
        let source = format!("sqlite:{}:ses_both", db_path.display());
        let messages = load_messages_sqlite(&source).expect("load messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "Continued in V1");

        if let Some(value) = original_xdg {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }
    }

    #[test]
    #[allow(deprecated)]
    fn session_in_both_tables_v1_metadata_update_only_preserves_newer_v2_messages() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _guard = opencode_env_lock().lock().expect("lock");
        let temp = tempdir().expect("tempdir");
        let original_xdg = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", temp.path());

        let base_dir = temp.path().join("opencode");
        std::fs::create_dir_all(&base_dir).expect("create base dir");
        let db_path = base_dir.join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema(&conn);
        create_sqlite_schema_v2(&conn);

        conn.execute_batch(
            "CREATE TABLE kv (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );",
        )
        .expect("create kv table");

        // Migration completed at t = 2000
        conn.execute(
            "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?1, ?2, ?3, ?4)",
            (
                "migration.v1-v2",
                r#"{"phase":"completed"}"#,
                1900_i64,
                2000_i64,
            ),
        )
        .expect("insert migration marker");

        // Session created in V1 at t = 1000
        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_perm_update", "Original Session Title", "/tmp/project", 1000_i64, 1000_i64),
        )
        .expect("insert v1 session");

        // V1 has old snapshot messages stopping at t = 1000
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            ("msg_v1", "ses_perm_update", 1000_i64, r#"{"role":"user"}"#),
        )
        .expect("insert v1 message");
        conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("prt_v1", "ses_perm_update", "msg_v1", 1000_i64, r#"{"type":"text","text":"Old V1 message"}"#),
        )
        .expect("insert v1 part");

        // Migrated to V2 with newer message at t = 2000
        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_perm_update", "V2 Active Session", "/tmp/project", 1000_i64, 2000_i64),
        )
        .expect("insert v2 session");
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_v2", "ses_perm_update", "user", 1_i64, r#"{"text":"Newer V2 message"}"#, 2000_i64, 2000_i64),
        )
        .expect("insert v2 message");

        // User later updates permission in a V1 client (Session.setPermission updates permission and time_updated only)
        // V1 session time_updated becomes 3000, but message/part stay at 1000.
        conn.execute(
            "UPDATE session SET time_updated = 3000 WHERE id = 'ses_perm_update'",
            [],
        )
        .expect("update v1 session time_updated");
        drop(conn);

        // 1. scan_sessions_sqlite reports the newer metadata timestamp (3000)
        let sessions = scan_sessions_sqlite();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "ses_perm_update");
        assert_eq!(sessions[0].last_active_at, Some(3000));

        // 2. load_messages_sqlite must NOT roll back to V1 old snapshot; it must load newer V2 messages
        let source = format!("sqlite:{}:ses_perm_update", db_path.display());
        let messages = load_messages_sqlite(&source).expect("load messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "Newer V2 message");

        if let Some(value) = original_xdg {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }
    }

    #[test]
    #[allow(deprecated)]
    fn interrupted_migration_incomplete_phase_does_not_hide_unmigrated_v1_sessions() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _guard = opencode_env_lock().lock().expect("lock");
        let temp = tempdir().expect("tempdir");
        let original_xdg = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", temp.path());

        let base_dir = temp.path().join("opencode");
        std::fs::create_dir_all(&base_dir).expect("create base dir");
        let db_path = base_dir.join("opencode.db");
        let conn = Connection::open(&db_path).expect("open sqlite db");
        create_sqlite_schema(&conn);
        create_sqlite_schema_v2(&conn);

        conn.execute_batch(
            "CREATE TABLE kv (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );",
        )
        .expect("create kv table");

        // Migration marker at t = 2000, but phase is "running" (not "completed")
        conn.execute(
            "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?1, ?2, ?3, ?4)",
            (
                "migration.v1-v2",
                r#"{"phase":"running"}"#,
                1900_i64,
                2000_i64,
            ),
        )
        .expect("insert interrupted migration marker");

        // Session 1: already migrated to V2 before the interruption
        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_migrated", "Migrated", "/tmp/p1", 1000_i64, 1500_i64),
        )
        .expect("insert migrated v1");
        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_migrated", "Migrated", "/tmp/p1", 1000_i64, 1500_i64),
        )
        .expect("insert migrated v2");
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_mig", "ses_migrated", "user", 1_i64, r#"{"text":"V2 Msg"}"#, 1000_i64, 1500_i64),
        )
        .expect("insert migrated message");

        // Session 2: old V1 session that was NOT migrated before the interruption (t_updated = 1200 < marker 2000)
        conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_unmigrated", "Unmigrated Session", "/tmp/p2", 800_i64, 1200_i64),
        )
        .expect("insert unmigrated v1 session");
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            ("msg_unmig", "ses_unmigrated", 800_i64, r#"{"role":"user"}"#),
        )
        .expect("insert unmigrated message");
        conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("prt_unmig", "ses_unmigrated", "msg_unmig", 800_i64, r#"{"type":"text","text":"V1 Unmigrated"}"#),
        )
        .expect("insert unmigrated part");
        drop(conn);

        let sessions = scan_sessions_sqlite();
        // Both sessions must be listed; ses_unmigrated must not be hidden; ses_migrated must not be duplicated
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].session_id, "ses_migrated");
        assert_eq!(sessions[0].last_active_at, Some(1500));
        assert_eq!(sessions[1].session_id, "ses_unmigrated");
        assert_eq!(sessions[1].last_active_at, Some(1200));

        let unmig_source = format!("sqlite:{}:ses_unmigrated", db_path.display());
        let unmig_msgs = load_messages_sqlite(&unmig_source).expect("load unmigrated messages");
        assert_eq!(unmig_msgs.len(), 1);
        assert_eq!(unmig_msgs[0].content, "V1 Unmigrated");

        let mig_source = format!("sqlite:{}:ses_migrated", db_path.display());
        let mig_msgs = load_messages_sqlite(&mig_source).expect("load migrated messages");
        assert_eq!(mig_msgs.len(), 1);
        assert_eq!(mig_msgs[0].content, "V2 Msg");

        if let Some(value) = original_xdg {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }
    }

    #[test]
    fn opencode_rejects_path_traversal_and_absolute_ids_in_delete_load_and_parse() {
        let temp = tempdir().expect("tempdir");
        let storage = temp.path().join("storage");
        let victim_dir = temp.path().join("victim");
        std::fs::create_dir_all(&victim_dir).expect("create victim dir");
        std::fs::write(
            victim_dir.join("secret.json"),
            r#"{"type":"text","text":"victim-secret"}"#,
        )
        .expect("write victim file");

        let session_id = "ses_safe";
        let message_dir = storage.join("message").join(session_id);
        std::fs::create_dir_all(&message_dir).expect("create message dir");
        std::fs::create_dir_all(storage.join("part")).expect("create part dir");

        let traversal_ids = [
            "../../victim".to_string(),
            victim_dir.to_string_lossy().to_string(),
            "..\\..\\victim".to_string(),
            "msg\0evil".to_string(),
        ];

        for (idx, bad_id) in traversal_ids.iter().enumerate() {
            let msg_path = message_dir.join(format!("m{idx}.json"));
            std::fs::write(
                &msg_path,
                serde_json::json!({
                    "id": bad_id,
                    "role": "user",
                    "time": { "created": 1000 + idx as i64 }
                })
                .to_string(),
            )
            .expect("write malicious message json");
        }

        // load_messages must skip traversed part dirs and never read victim_dir
        let loaded = load_messages(&message_dir).expect("load_messages should succeed");
        assert!(
            loaded.is_empty(),
            "traversed part files must not be read: {loaded:?}"
        );

        // delete_session must reject malicious message IDs and leave victim_dir intact
        let del_err = delete_session(&storage, &message_dir, session_id)
            .expect_err("delete_session must reject traversal message IDs");
        assert!(
            del_err.contains("Invalid OpenCode storage path component"),
            "unexpected error: {del_err}"
        );
        assert!(
            victim_dir.join("secret.json").exists(),
            "victim directory outside storage/part must remain intact"
        );

        // parse_session with traversal session_id must not expose a traversed source_path
        let bad_session_path = storage.join("session").join("proj").join("bad.json");
        std::fs::create_dir_all(bad_session_path.parent().unwrap()).expect("mkdir");
        std::fs::write(
            &bad_session_path,
            r#"{"id":"../../victim","directory":"/tmp/project","time":{"created":1000}}"#,
        )
        .expect("write bad session");
        let mut status = ScanStatus::default();
        let parsed =
            parse_session_with_status(&storage, &bad_session_path, &mut status).expect("parse");
        assert!(
            parsed.source_path.is_none(),
            "traversal session_id must not produce a source_path"
        );
        assert!(
            parsed.summary.is_none(),
            "traversal session_id must not read summary outside storage/message"
        );
    }

    #[cfg(unix)]
    #[test]
    fn opencode_rejects_symlinked_part_directory_on_delete_and_load() {
        use std::os::unix::fs::symlink;

        let temp = tempdir().expect("tempdir");
        let storage = temp.path().join("storage");
        let victim_dir = temp.path().join("victim_symlink_target");
        std::fs::create_dir_all(&victim_dir).expect("create victim dir");
        std::fs::write(
            victim_dir.join("secret.json"),
            r#"{"type":"text","text":"symlink-secret"}"#,
        )
        .expect("write victim file");

        let session_id = "ses_symlink";
        let message_dir = storage.join("message").join(session_id);
        let part_root = storage.join("part");
        std::fs::create_dir_all(&message_dir).expect("create message dir");
        std::fs::create_dir_all(&part_root).expect("create part root");
        symlink(&victim_dir, part_root.join("msg_link")).expect("create symlink");

        std::fs::write(
            message_dir.join("m1.json"),
            r#"{"id":"msg_link","role":"user","time":{"created":1000}}"#,
        )
        .expect("write message");

        let loaded = load_messages(&message_dir).expect("load_messages");
        assert!(
            loaded.is_empty(),
            "symlinked part directory must not be read"
        );

        let del_err = delete_session(&storage, &message_dir, session_id)
            .expect_err("delete_session must reject symlinked part dir");
        assert!(
            del_err.contains("symlinked"),
            "unexpected symlink error: {del_err}"
        );
        assert!(
            victim_dir.join("secret.json").exists(),
            "symlink target must remain intact"
        );
    }
}
