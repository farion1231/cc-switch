//! Local, copy-only session migration. Readers already normalize each app's
//! records to SessionMessage. Receivers only know the portable text format.
mod new_qoder;

use super::{content, load_transcript, model::SessionBlock, SessionMessage};
use crate::{codex_config, config};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::json;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

struct Turn<'a> {
    role: &'a str,
    text: String,
    ts: Option<i64>,
}

fn from_message(message: &SessionMessage) -> Option<Turn<'_>> {
    if message.injected || !matches!(message.role.as_str(), "user" | "assistant") {
        return None;
    }
    // Never project tools, thoughts, system prompts or truncated previews into chat.
    let text = message
        .blocks
        .iter()
        .filter_map(|block| match block {
            SessionBlock::Text { text, full: None } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(Turn {
        role: &message.role,
        text,
        ts: message.ts,
    })
}

struct Conversation<'a> {
    id: Uuid,
    cwd: &'a str,
    created: DateTime<Utc>,
    turns: Vec<Turn<'a>>,
}

trait Receiver {
    fn app(&self) -> &'static str;
    fn save(&self, conversation: &Conversation) -> anyhow::Result<()>;
}

struct FileReceiver {
    app: &'static str,
    home: PathBuf,
    path: fn(&Conversation) -> PathBuf,
    write: fn(&mut dyn Write, &Conversation) -> io::Result<()>,
}

fn file_receivers() -> Vec<FileReceiver> {
    vec![
        FileReceiver {
            app: "claude",
            home: config::get_claude_config_dir(),
            path: project_path,
            write: to_claude_format,
        },
        FileReceiver {
            app: "codex",
            home: codex_config::get_codex_config_dir(),
            path: rollout_path,
            write: to_codex,
        },
    ]
}

fn supports_source(source: &str) -> bool {
    matches!(source, "claude" | "codex" | "newqoder")
}

fn available(source: &str, cwd: &str, turns: &[Turn]) -> Vec<Box<dyn Receiver>> {
    if !supports_source(source)
        || !Path::new(cwd).is_absolute()
        || Path::new(cwd).parent().is_none()
        || !Path::new(cwd).is_dir()
        || !turns.iter().any(|turn| turn.role == "user")
    {
        return vec![];
    }
    let mut targets: Vec<Box<dyn Receiver>> = file_receivers()
        .into_iter()
        .filter(|r| r.home.is_dir())
        .map(|r| Box::new(r) as Box<dyn Receiver>)
        .collect();
    if source != "newqoder" {
        if let Some(workspace) = new_qoder::discover(cwd, turns) {
            targets.push(Box::new(workspace));
        }
    }
    targets.retain(|r| r.app() != source);
    targets
}

pub fn targets(source: &str, path: &str, cwd: &str) -> Result<Vec<&'static str>, String> {
    if !supports_source(source) {
        return Ok(vec![]);
    }
    let loaded = load_transcript(source, path)?;
    let turns: Vec<_> = loaded
        .transcript
        .messages
        .iter()
        .filter_map(from_message)
        .collect();
    Ok(available(source, cwd, &turns)
        .into_iter()
        .map(|r| r.app())
        .collect())
}

pub fn migrate(source: &str, path: &str, cwd: &str, target: &str) -> Result<String, String> {
    if !supports_source(source) {
        return Err("Unsupported migration source".into());
    }
    // A renderer may select a conversation, but cannot redirect it to another project.
    let validated = content::validate_source(source, path)?;
    let project = content::project_dir_for(&validated).ok_or("Missing session project")?;
    if Path::new(cwd).canonicalize().map_err(|e| e.to_string())? != project {
        return Err("Session project changed".into());
    }
    let loaded = load_transcript(source, path)?;
    let turns: Vec<_> = loaded
        .transcript
        .messages
        .iter()
        .filter_map(from_message)
        .collect();
    let receiver = available(source, cwd, &turns)
        .into_iter()
        .find(|r| r.app() == target)
        .ok_or("Session migration unavailable")?;
    let conversation = Conversation {
        id: Uuid::new_v4(),
        created: Utc::now(),
        cwd,
        turns,
    };
    receiver.save(&conversation).map_err(|e| e.to_string())?;
    Ok(conversation.id.to_string())
}

impl Receiver for FileReceiver {
    fn app(&self) -> &'static str {
        self.app
    }

    fn save(&self, conversation: &Conversation) -> anyhow::Result<()> {
        let path = self.home.join((self.path)(conversation));
        let dir = path.parent().unwrap();
        let root = self.home.canonicalize()?;
        let mut current = root.clone();
        for component in dir.strip_prefix(&self.home).unwrap().components() {
            current.push(component);
            match fs::create_dir(&current) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.into()),
            }
            if !current.canonicalize()?.starts_with(&root) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Invalid session directory",
                )
                .into());
            }
        }
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        (self.write)(temp.as_file_mut(), conversation)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path)?;
        Ok(())
    }
}

fn project_path(c: &Conversation) -> PathBuf {
    project_directory(c.cwd).join(format!("{}.jsonl", c.id))
}

fn project_directory(cwd: &str) -> PathBuf {
    let slug: String = cwd
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    Path::new("projects").join(slug)
}

fn rollout_path(c: &Conversation) -> PathBuf {
    Path::new("sessions")
        .join(c.created.format("%Y/%m/%d").to_string())
        .join(format!(
            "rollout-{}-{}.jsonl",
            c.created.format("%Y-%m-%dT%H-%M-%S"),
            c.id
        ))
}

fn timestamp(turn: &Turn, c: &Conversation) -> String {
    turn.ts
        .and_then(DateTime::from_timestamp_millis)
        .unwrap_or(c.created)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn to_claude_format(out: &mut dyn Write, c: &Conversation) -> io::Result<()> {
    let mut parent: Option<Uuid> = None;
    // Claude Code selects the last record by timestamp when resuming. Ties
    // can silently discard the rest of a turn, even with a valid parentUuid.
    let mut previous = i64::MIN;
    for turn in &c.turns {
        let millis = turn
            .ts
            .unwrap_or(c.created.timestamp_millis())
            .max(previous + 1);
        let time = DateTime::<Utc>::from_timestamp_millis(millis)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid message time"))?;
        previous = millis;
        let uuid = Uuid::new_v4();
        let message = if turn.role == "user" {
            json!({"role":"user","content":turn.text})
        } else {
            json!({"role":"assistant","type":"message","id":format!("msg_{uuid}"),
                "model":"<synthetic>","stop_reason":"end_turn","content":[{"type":"text","text":turn.text}]})
        };
        writeln!(
            out,
            "{}",
            json!({"type":turn.role,"sessionId":c.id.to_string(),"cwd":c.cwd,
            "uuid":uuid.to_string(),"parentUuid":parent.map(|id|id.to_string()),"isSidechain":false,
            "userType":"external","timestamp":time.to_rfc3339_opts(SecondsFormat::Millis,true),"message":message})
        )?;
        parent = Some(uuid);
    }
    Ok(())
}

fn to_codex(out: &mut dyn Write, c: &Conversation) -> io::Result<()> {
    let provider = codex_config::read_codex_config_text()
        .ok()
        .and_then(|s| s.parse::<toml::Table>().ok())
        .and_then(|t| t.get("model_provider")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| "openai".into());
    // Classify the copy as a user conversation in the Codex index.
    let created = c.created.to_rfc3339_opts(SecondsFormat::Millis, true);
    writeln!(
        out,
        "{}",
        json!({"timestamp":created,"type":"session_meta","payload":{
        "id":c.id.to_string(),"timestamp":created,"cwd":c.cwd,"originator":"cc-switch",
        "cli_version":"0.0.0","source":"cli","thread_source":"user","model_provider":provider}})
    )?;
    for turn in &c.turns {
        let ts = timestamp(turn, c);
        let (kind, event) = if turn.role == "user" {
            ("input_text", "user_message")
        } else {
            ("output_text", "agent_message")
        };
        // Codex uses response items for model history and events for the UI.
        writeln!(
            out,
            "{}",
            json!({"timestamp":ts,"type":"response_item","payload":{
            "type":"message","role":turn.role,"content":[{"type":kind,"text":turn.text}]}})
        )?;
        writeln!(
            out,
            "{}",
            json!({"timestamp":ts,"type":"event_msg","payload":{
            "type":event,"message":turn.text}})
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_manager::providers::{claude, codex};

    #[test]
    fn receivers_round_trip_text_without_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let messages = [
            ("user", "sample question"),
            ("assistant", "sample answer"),
            ("user", "follow up"),
            ("assistant", "second answer"),
        ]
        .map(|(role, text)| SessionMessage {
            role: role.into(),
            blocks: vec![SessionBlock::text(text)],
            ..Default::default()
        });
        let conversation = Conversation {
            id: Uuid::new_v4(),
            created: Utc::now(),
            cwd: temp.path().to_str().unwrap(),
            turns: messages.iter().filter_map(from_message).collect(),
        };
        for mut receiver in file_receivers() {
            receiver.home = temp.path().join(receiver.app);
            fs::create_dir(&receiver.home).unwrap();
            receiver.save(&conversation).unwrap();
            let output = receiver.home.join((receiver.path)(&conversation));
            let before = fs::read(&output).unwrap();
            assert!(receiver.save(&conversation).is_err());
            assert_eq!(fs::read(&output).unwrap(), before);
            if receiver.app == "codex" {
                let meta: serde_json::Value =
                    serde_json::from_slice(before.split(|b| *b == b'\n').next().unwrap()).unwrap();
                assert_eq!(meta["payload"]["thread_source"], "user");
            }
            if receiver.app == "claude" {
                let records: Vec<serde_json::Value> = std::str::from_utf8(&before)
                    .unwrap()
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect();
                for pair in records.windows(2) {
                    assert_eq!(pair[0]["uuid"], pair[1]["parentUuid"]);
                    assert!(
                        pair[0]["timestamp"].as_str().unwrap()
                            < pair[1]["timestamp"].as_str().unwrap()
                    );
                }
            }
            let restored = match receiver.app {
                "claude" => claude::load_messages(&output),
                "codex" => codex::load_messages(&output),
                _ => unreachable!(),
            }
            .unwrap();
            assert_eq!(
                restored
                    .iter()
                    .filter_map(from_message)
                    .map(|t| t.text)
                    .collect::<Vec<_>>(),
                [
                    "sample question",
                    "sample answer",
                    "follow up",
                    "second answer"
                ],
                "{}",
                receiver.app
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn desktop_to_claude_to_codex_is_discoverable_and_rechecks_targets() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let home = crate::test_support::TestHome::new();
        let db_path = crate::session_manager::providers::new_qoder::database_path().unwrap();
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let db = rusqlite::Connection::open(db_path).unwrap();
        let cwd = home.path().to_str().unwrap();
        db.execute_batch(r#"CREATE TABLE chat_sessions(session_id,title,cwd,created_at,updated_at,session_kind,deleted_at);
            CREATE TABLE chat_session_messages(session_id,message_id,role,payload_json,created_at,status,sequence);
            INSERT INTO chat_session_messages VALUES
            ('desk','u','user','{"parts":[{"type":"text","text":"test prompt"}]}',1700000000000,'completed',1),
            ('desk','a','assistant','{"parts":[{"type":"text","text":"reply"}]}',1700000000001,'completed',2);"#).unwrap();
        db.execute("INSERT INTO chat_sessions VALUES ('desk','demo',?1,1700000000000,1700000000001,'standard',NULL)",[cwd]).unwrap();
        drop(db);
        fs::create_dir_all(home.path().join(".claude")).unwrap();
        let source = "newqoder:desk";
        assert_eq!(targets("newqoder", source, cwd).unwrap(), ["claude"]);
        assert!(migrate("newqoder", source, cwd, "codex").is_err());
        assert!(migrate("newqoder", source, cwd, "unknown").is_err());
        let id = migrate("newqoder", source, cwd, "claude").unwrap();
        let copy = claude::scan_sessions()
            .into_iter()
            .find(|m| m.session_id == id)
            .unwrap();
        let path = copy.source_path.unwrap();
        fs::create_dir_all(home.path().join(".codex")).unwrap();
        assert_eq!(targets("claude", &path, cwd).unwrap(), ["codex"]);
        assert!(migrate("claude", &path, cwd, "claude").is_err());
        let original = fs::read(&path).unwrap();
        let id = migrate("claude", &path, cwd, "codex").unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        let copy = codex::scan_sessions()
            .into_iter()
            .find(|m| m.session_id == id)
            .unwrap();
        let path = copy.source_path.unwrap();
        assert_eq!(targets("codex", &path, cwd).unwrap(), ["claude"]);
        let messages = load_transcript("codex", &path).unwrap().transcript;
        assert_eq!(messages.messages[0].content, "test prompt");
        assert_eq!(messages.messages[1].content, "reply");
    }

    #[test]
    fn ignores_non_dialogue_and_missing_user_text() {
        for role in ["system", "tool", "developer"] {
            let m = SessionMessage {
                role: role.into(),
                blocks: vec![SessionBlock::text("private")],
                ..Default::default()
            };
            assert!(from_message(&m).is_none());
        }
        let mut m = SessionMessage {
            role: "user".into(),
            injected: true,
            blocks: vec![SessionBlock::text("instructions")],
            ..Default::default()
        };
        assert!(from_message(&m).is_none());
        m.injected = false;
        m.blocks = vec![SessionBlock::Thinking {
            text: "secret".into(),
            summary: None,
            redacted: false,
            duration_ms: None,
            full: None,
        }];
        assert!(from_message(&m).is_none());
        assert!(from_message(&m).is_none());
        assert!(available("claude", std::env::temp_dir().to_str().unwrap(), &[]).is_empty());
        assert!(targets("agy", "unreadable", "").unwrap().is_empty());
        assert!(!supports_source("qoder"));
        assert!(supports_source("newqoder"));
    }
}
