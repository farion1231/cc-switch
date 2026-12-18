//! New Qoder desktop (0.6.11). Its history lives in SQLite, independently of
//! Qoder CLI's JSONL projects. Never write the desktop's runtime or search state.
use super::{blocks::assign_turn_ids, utils::ScanStatus};
use crate::session_manager::{model::SessionBlock, SessionMessage, SessionMeta};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::path::PathBuf;

pub fn database_path() -> Result<PathBuf, String> {
    let data = match crate::config::test_home_override() {
        Some(home) => Some(home.join("app-data")),
        None => dirs::config_dir(),
    };
    data.map(|dir| dir.join("com.qoder.app.stable/main.sqlite"))
        .ok_or_else(|| "Cannot locate New Qoder data".into())
}

fn open() -> Result<Connection, String> {
    Connection::open_with_flags(database_path()?, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())
}

pub fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    if database_path().is_ok_and(|p| !p.exists()) {
        return vec![];
    }
    open()
        .and_then(|db| scan(&db).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            status.incomplete = true;
            log::warn!("Cannot read New Qoder sessions: {e}");
            vec![]
        })
}

fn scan(db: &Connection) -> rusqlite::Result<Vec<SessionMeta>> {
    let mut stmt = db.prepare(
        "SELECT session_id,title,cwd,
        CASE WHEN typeof(created_at)='text' THEN unixepoch(created_at)*1000 ELSE created_at END,
        CASE WHEN typeof(updated_at)='text' THEN unixepoch(updated_at)*1000 ELSE updated_at END
        FROM chat_sessions
        WHERE deleted_at IS NULL AND session_kind='standard'",
    )?;
    let rows = stmt.query_map([], |row| {
        let session_id: String = row.get(0)?;
        Ok(SessionMeta {
            provider_id: "newqoder".into(),
            source_path: Some(format!("newqoder:{session_id}")),
            session_id,
            title: row.get(1)?,
            project_dir: row.get(2)?,
            created_at: row.get(3)?,
            last_active_at: row.get(4)?,
            summary: None,
            resume_command: None,
        })
    })?;
    rows.collect()
}

pub fn load_messages(source: &str) -> Result<Vec<SessionMessage>, String> {
    let id = source
        .strip_prefix("newqoder:")
        .ok_or("Invalid New Qoder source")?;
    read_messages(&open()?, id).map_err(|e| e.to_string())
}

fn read_messages(db: &Connection, id: &str) -> rusqlite::Result<Vec<SessionMessage>> {
    let mut stmt = db.prepare(
        "SELECT m.message_id, m.role, m.payload_json, m.created_at
        FROM chat_session_messages m JOIN chat_sessions s USING(session_id)
        WHERE m.session_id=?1 AND s.deleted_at IS NULL AND s.session_kind='standard'
          AND m.status='completed' ORDER BY m.sequence",
    )?;
    let mut rows = stmt.query([id])?;
    let mut messages = Vec::new();
    while let Some(row) = rows.next()? {
        let payload: String = row.get(2)?;
        let Ok(value) = serde_json::from_str::<Value>(&payload) else {
            continue;
        };
        let Some(role) = row
            .get::<_, Option<String>>(1)?
            .or_else(|| value["role"].as_str().map(str::to_owned))
        else {
            continue;
        };
        if !matches!(role.as_str(), "user" | "assistant") {
            continue;
        }
        // v2 keeps the role in the envelope and visible text in ordered parts.
        let content = match value["parts"].as_array() {
            Some(parts) if !parts.is_empty() => parts
                .iter()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => value["text"].as_str().unwrap_or_default().to_owned(),
        };
        if content.trim().is_empty() {
            continue;
        }
        messages.push(SessionMessage {
            role,
            id: row.get(0)?,
            ts: row.get(3)?,
            blocks: vec![SessionBlock::text(&content)],
            content,
            ..Default::default()
        });
    }
    assign_turn_ids(&mut messages);
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_desktop_envelopes_in_sequence_without_tools_or_deleted_sessions() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(r#"CREATE TABLE chat_sessions(session_id,title,cwd,created_at,updated_at,session_kind,deleted_at);
        CREATE TABLE chat_session_messages(session_id,message_id,role,payload_json,created_at,status,sequence);
        INSERT INTO chat_sessions VALUES ('s','Title','/work',1,2,'standard',NULL),('d','Deleted','/work',1,2,'standard',3);
        INSERT INTO chat_session_messages VALUES
        ('s','a','assistant','{"parts":[{"type":"tool","text":"private"},{"type":"text","text":"answer"}]}',2,'completed',2),
        ('s','u',NULL,'{"role":"user","text":"question"}',1,'completed',1),
        ('s','t','assistant','{"text":"unfinished"}',3,'streaming',3);"#).unwrap();
        let sessions = scan(&db).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].source_path.as_deref(), Some("newqoder:s"));
        let messages = read_messages(&db, "s").unwrap();
        assert_eq!(
            messages
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            ["question", "answer"]
        );
    }
}
