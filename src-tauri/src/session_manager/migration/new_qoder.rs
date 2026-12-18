//! New Qoder 0.6.11 stores the visible history in SQLite and a second,
//! linked transcript in the local project. Only write the verified layout.
use super::{project_directory, Conversation, Receiver, Turn};
use crate::{
    qoder_config::{data_dir, QoderEdition},
    session_manager::providers::new_qoder::database_path,
};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::PathBuf, time::Duration};
use uuid::Uuid;

#[derive(PartialEq)]
pub(super) struct Workspace {
    db_path: PathBuf,
    directory: PathBuf,
    workspace_id: String,
    target_id: String,
}

pub(super) fn discover(cwd: &str, turns: &[Turn]) -> Option<Workspace> {
    let path = database_path().ok()?;
    if !path.is_file() || path.is_symlink() || path.metadata().ok()?.permissions().readonly() {
        return None;
    }
    // The desktop uses a single assistant message per user turn. Do not
    // publish a partial or reordered conversation if this cannot be represented.
    if turns.is_empty()
        || !turns.chunks(2).all(|pair| {
            matches!(
                pair,
                [
                    Turn { role: "user", .. },
                    Turn {
                        role: "assistant",
                        ..
                    }
                ]
            )
        })
    {
        return None;
    }
    let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    db.busy_timeout(Duration::from_millis(250)).ok()?;
    Workspace::lookup(&db, cwd).ok()
}

impl Workspace {
    fn lookup(db: &Connection, cwd: &str) -> Result<Self> {
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(version == 85, "Unsupported New Qoder database version");
        let root = data_dir(QoderEdition::Global).canonicalize()?;
        let directory = root.join(project_directory(cwd));
        ensure!(
            directory.canonicalize()? == directory
                && !directory.metadata()?.permissions().readonly(),
            "Invalid New Qoder project directory"
        );
        let mut stmt = db.prepare(
            "SELECT s.session_id, s.workspace_id, s.execution_target_json, w.root_paths_json
             FROM chat_sessions s JOIN workspaces w USING(workspace_id)
             WHERE s.cwd=?1 AND s.session_kind='standard' AND s.execution_kind='local'
               AND s.deleted_at IS NULL AND s.archived=0 AND s.message_envelope_version=1
               AND w.deleted_at IS NULL AND w.archived=0 AND w.workspace_source='local'
               AND w.product_mode='coding' AND s.product_mode='coding'
             ORDER BY s.updated_at DESC",
        )?;
        let mut rows = stmt.query([cwd])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if Uuid::parse_str(&id).is_err()
                || !directory
                    .join(format!("{id}.jsonl"))
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file())
            {
                continue;
            }
            let target: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
            let roots: Vec<String> = serde_json::from_str(&row.get::<_, String>(3)?)?;
            if target["mode"] != "local"
                || target["host"]["kind"] != "local"
                || target["workspace"]["path"] != cwd
                || !roots.iter().any(|root| root == cwd)
            {
                continue;
            }
            let target_id = target["workspace"]["id"]
                .as_str()
                .filter(|id| id.starts_with("ws_"))
                .context("Invalid New Qoder workspace")?;
            return Ok(Self {
                db_path: database_path()
                    .map_err(anyhow::Error::msg)?
                    .canonicalize()?,
                directory,
                workspace_id: row.get(1)?,
                target_id: target_id.to_owned(),
            });
        }
        anyhow::bail!("No matching local New Qoder workspace")
    }
}

impl Receiver for Workspace {
    fn app(&self) -> &'static str {
        "newqoder"
    }

    fn save(&self, c: &Conversation) -> Result<()> {
        let id = c.id.to_string();
        let path = self.directory.join(format!("{id}.jsonl"));
        let mut temp = tempfile::NamedTempFile::new_in(&self.directory)?;
        let mut db = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            Self::lookup(&tx, c.cwd)? == *self,
            "New Qoder workspace changed"
        );
        let target = json!({"mode":"local","host":{"id":"local","kind":"local","label":"Local"},
            "workspace":{"id":self.target_id,"path":c.cwd}});
        let title: String = c.turns[0]
            .text
            .trim()
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(60)
            .collect();
        let now = c.created.timestamp_millis();
        tx.execute(
            "INSERT INTO chat_sessions
            (session_id,title,cwd,execution_kind,workspace_id,model,permission_mode,extra_json,
             created_at,updated_at,execution_target_json,message_envelope_version)
            VALUES (?1,?2,?3,'local',?4,'auto','default',?5,?6,?6,?7,1)",
            params![
                id,
                title,
                c.cwd,
                self.workspace_id,
                r#"{"source":"workspace"}"#,
                now,
                target.to_string()
            ],
        )?;
        write_history(&tx, temp.as_file_mut(), c)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&path)?;
        if let Err(e) = tx.commit() {
            fs::remove_file(&path).context("Failed to remove uncommitted New Qoder transcript")?;
            return Err(e.into());
        }
        Ok(())
    }
}

fn write_history(db: &Connection, out: &mut dyn Write, c: &Conversation) -> Result<()> {
    let id = c.id.to_string();
    writeln!(
        out,
        "{}",
        json!({"type":"workspace-directories","sessionId":id,"directories":[c.cwd]})
    )?;
    writeln!(
        out,
        "{}",
        json!({"type":"runtime-config","sessionId":id,"model":"auto",
        "reasoningEffort":null,"contextWindow":null,"timestamp":c.created.timestamp_millis()})
    )?;
    let mut insert = db.prepare("INSERT INTO chat_session_messages
        (session_id,message_id,turn_id,sequence,payload_json,status,source,created_at,updated_at,
         role,turn_started_at,is_compaction_boundary,has_visible_content,payload_bytes,payload_hash,payload_schema_version)
        VALUES (?1,?2,?3,?4,?5,'completed','cli-import',?6,?6,?7,?8,0,1,?9,?10,2)")?;
    let mut parent: Option<String> = None;
    let mut turn_id = String::new();
    let mut started = 0;
    for (i, turn) in c.turns.iter().enumerate() {
        let time = turn
            .ts
            .and_then(DateTime::<Utc>::from_timestamp_millis)
            .unwrap_or(c.created);
        let ts = time.to_rfc3339_opts(SecondsFormat::Millis, true);
        let uuid = Uuid::new_v4();
        let key = uuid.to_string();
        let assistant = turn.role == "assistant";
        let mut message = json!({"role":turn.role,"content":[{"type":"text","text":turn.text}]});
        let mut payload = json!({"parts":[{"id":format!("{key}:text:0"),"type":"text","text":turn.text,"parentToolUseId":null}]});
        let message_id = if assistant {
            let provider_id = format!("msg_{}", uuid.simple());
            message["id"] = json!(provider_id);
            message["type"] = json!("message");
            message["model"] = json!("auto");
            message["stop_reason"] = json!("end_turn");
            message["stop_sequence"] = Value::Null;
            payload["forkBoundaryProviderId"] = json!(provider_id);
            payload["completedAt"] = json!(ts);
            format!("assistant:{turn_id}")
        } else {
            turn_id = key.clone();
            started = time.timestamp_millis();
            key.clone()
        };
        let body = payload.to_string();
        let hash = format!("{:x}", Sha256::digest(body.as_bytes()));
        insert.execute(params![
            id,
            message_id,
            turn_id,
            i + 1,
            body,
            time.timestamp_millis(),
            turn.role,
            assistant.then_some(started),
            body.len(),
            hash
        ])?;
        let mut record = json!({"type":turn.role,"uuid":key,"timestamp":ts,"parentUuid":parent,
            "message":message,"sessionId":id,"cwd":c.cwd,"userType":"external","entrypoint":"cli","isSidechain":false});
        if !assistant {
            record["permissionMode"] = json!("default");
        }
        writeln!(out, "{record}")?;
        parent = Some(key);
    }
    writeln!(
        out,
        "{}",
        json!({"type":"active-leaf","leafUuid":parent,"explicit":false,"sessionId":id})
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{from_message, SessionMessage};
    use super::*;
    use crate::session_manager::{model::SessionBlock, providers::new_qoder::load_messages};

    #[test]
    #[serial_test::serial]
    fn desktop_requires_matching_workspace_and_rolls_back_on_file_collision() -> Result<()> {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return Ok(());
        }
        let home = crate::test_support::TestHome::new();
        let root = home.path().join(".qoder");
        let _env = crate::test_support::EnvVars::new().set("QODER_CONFIG_DIR", &root);
        let cwd = home.path().to_str().unwrap();
        let dir = root.join(project_directory(cwd));
        fs::create_dir_all(&dir)?;
        let path = database_path().unwrap();
        fs::create_dir_all(path.parent().unwrap())?;
        let db = Connection::open(path)?;
        db.execute_batch(
            "CREATE TABLE workspaces(workspace_id,workspace_source,root_paths_json,archived,deleted_at,product_mode);
             CREATE TABLE chat_sessions(session_id PRIMARY KEY,title,cwd,created_at,updated_at,
             session_kind DEFAULT 'standard',deleted_at,execution_kind,workspace_id,model,
             permission_mode,extra_json,execution_target_json,message_envelope_version,archived DEFAULT 0,
             product_mode DEFAULT 'coding');
             CREATE TABLE chat_session_messages(session_id,message_id,turn_id,sequence,payload_json,
             status,source,created_at,updated_at,role,turn_started_at,is_compaction_boundary,has_visible_content,
             payload_bytes,payload_hash,payload_schema_version,PRIMARY KEY(session_id,message_id));")?;
        let seed = Uuid::new_v4().to_string();
        let target =
            json!({"mode":"local","host":{"kind":"local"},"workspace":{"id":"ws_test","path":cwd}});
        db.execute(
            "INSERT INTO workspaces VALUES ('w','local',?1,0,NULL,'coding')",
            [json!([cwd]).to_string()],
        )?;
        db.execute("INSERT INTO chat_sessions(session_id,cwd,workspace_id,execution_kind,execution_target_json,message_envelope_version)
            VALUES (?1,?2,'w','local',?3,1)",params![seed,cwd,target.to_string()])?;
        let messages = [
            ("user", "一"),
            ("assistant", "two"),
            ("user", "三"),
            ("assistant", "four"),
        ]
        .map(|(role, text)| SessionMessage {
            role: role.into(),
            blocks: vec![SessionBlock::text(text)],
            ..Default::default()
        });
        let turns: Vec<_> = messages.iter().filter_map(from_message).collect();
        assert!(discover(cwd, &turns).is_none());
        db.pragma_update(None, "user_version", 85)?;
        assert!(discover(cwd, &turns).is_none());
        let reference = dir.join(format!("{seed}.jsonl"));
        fs::write(&reference, "original")?;
        assert!(discover(cwd, &turns[..3]).is_none());
        assert!(discover(cwd, &turns[1..]).is_none());
        let receiver = discover(cwd, &turns).unwrap();
        let c = Conversation {
            id: Uuid::new_v4(),
            created: Utc::now(),
            cwd,
            turns,
        };
        let file = dir.join(format!("{}.jsonl", c.id));
        fs::write(&file, "reserved")?;
        assert!(receiver.save(&c).is_err());
        assert_eq!(fs::read_to_string(&file)?, "reserved");
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM chat_sessions", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM chat_session_messages", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        fs::remove_file(&file)?;
        db.pragma_update(None, "user_version", 86)?;
        assert!(discover(cwd, &c.turns).is_none());
        assert!(receiver.save(&c).is_err());
        assert!(!file.exists());
        db.pragma_update(None, "user_version", 85)?;
        receiver.save(&c)?;
        let restored = load_messages(&format!("newqoder:{}", c.id)).unwrap();
        assert_eq!(
            restored
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            ["一", "two", "三", "four"]
        );
        let records: Vec<Value> = fs::read_to_string(&file)?
            .lines()
            .map(serde_json::from_str)
            .collect::<serde_json::Result<_>>()?;
        assert_eq!(records.len(), 7);
        for (index, message) in restored.iter().enumerate() {
            let record = &records[index + 2];
            assert_eq!(record["message"]["content"][0]["text"], message.content);
            assert_eq!(record["type"], message.role);
            assert_eq!(record["parentUuid"], records[index + 1]["uuid"]);
        }
        assert_eq!(records[6]["leafUuid"], records[5]["uuid"]);
        assert_eq!(fs::read_to_string(&reference)?, "original");
        Ok(())
    }
}
