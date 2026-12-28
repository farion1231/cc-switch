//! Native JSONL capture and non-destructive restore, adapted from Fluid's
//! MIT-licensed session portability design (https://github.com/JasperRoc/fluid).
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::session_manager::content::{resolve_content_ref, SourceLocation, ValidatedSource};
use crate::session_manager::model::{project_content, ContentRef, SessionBlock};
use crate::session_manager::providers::{
    claude, codex,
    utils::{parse_timestamp_to_ms, LineSpans},
};
use crate::session_manager::SessionMeta;

use super::{RemoteSession, MAX_ARCHIVE_BYTES};

const MAX_FILES: usize = 256;
const MAX_SIDECAR_BYTES: u64 = 32 * 1024 * 1024;
const CHANGING: &str = "Session is changing. Wait for the current turn to finish and retry";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SessionArchive {
    version: u32,
    provider_id: String,
    session_id: String,
    title: Option<String>,
    project_dir: String,
    created_at: i64,
    records: Vec<Value>,
    agents: BTreeMap<String, Vec<Value>>,
}

impl SessionArchive {
    pub(super) fn meta(&self, revision: String) -> RemoteSession {
        RemoteSession {
            revision,
            provider_id: self.provider_id.clone(),
            session_id: self.session_id.clone(),
            title: self.title.clone(),
            project_dir: self.project_dir.clone(),
            created_at: self.created_at,
            device_id: String::new(),
            modified_at: 0,
            size: 0,
            conflict: false,
            parent: None,
        }
    }

    pub(super) fn reidentify(&mut self, provider: &str, logical_id: &str) -> Result<(), String> {
        if self.provider_id != provider || uuid::Uuid::parse_str(logical_id).is_err() {
            return Err("Invalid restored session origin".into());
        }
        if self.session_id == logical_id {
            return self.validate();
        }
        rewrite_records(&mut self.records, &self.session_id, logical_id, None, None);
        for records in self.agents.values_mut() {
            rewrite_records(records, &self.session_id, logical_id, None, None);
        }
        self.session_id = logical_id.into();
        self.validate()
    }

    pub(super) fn preview(&self) -> Result<Vec<super::RemoteMessage>, String> {
        let file = tempfile::NamedTempFile::with_suffix(".jsonl").map_err(|e| e.to_string())?;
        write_records(file.as_file(), &self.records)?;
        let mut messages = match self.provider_id.as_str() {
            "codex" => codex::load_messages(file.path()),
            _ => claude::load_messages(file.path()),
        }?;
        let source = ValidatedSource {
            provider_id: self.provider_id.clone(),
            raw: file.path().to_string_lossy().into_owned(),
            location: SourceLocation::Path {
                path: file.path().to_path_buf(),
                root: file.path().parent().unwrap().to_path_buf(),
            },
        };
        for message in &mut messages {
            let mut expanded = false;
            for block in &mut message.blocks {
                if let SessionBlock::Text {
                    text,
                    full: Some(reference @ ContentRef::Jsonl { .. }),
                } = block
                {
                    *text = resolve_content_ref(&source, reference)?;
                    expanded = true;
                }
            }
            if expanded {
                message.content = project_content(&message.blocks);
            }
        }
        Ok(messages
            .into_iter()
            .map(|message| super::RemoteMessage {
                role: message.role,
                content: message.content,
            })
            .collect())
    }

    fn validate(&self) -> Result<(), String> {
        if self.version != 1
            || !matches!(self.provider_id.as_str(), "claude" | "codex")
            || uuid::Uuid::parse_str(&self.session_id).is_err()
            || self.project_dir.is_empty()
            || self.agents.len() > MAX_FILES
        {
            return Err("Invalid session archive metadata".into());
        }
        let matches_id = match self.provider_id.as_str() {
            "codex" => {
                self.agents.is_empty()
                    && self.records.first().is_some_and(|r| {
                        r["type"] == "session_meta" && r["payload"]["id"] == self.session_id
                    })
            }
            _ => self
                .records
                .iter()
                .any(|r| r["sessionId"] == self.session_id),
        };
        if !matches_id {
            return Err("Native session metadata does not match the archive".into());
        }
        for name in self.agents.keys() {
            if !name.starts_with("agent-")
                || !name.ends_with(".jsonl")
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
                || name.contains("..")
            {
                return Err("Invalid Claude subagent filename".into());
            }
        }
        Ok(())
    }
}

pub(super) fn decode(bytes: &[u8], revision: &str) -> Result<SessionArchive, String> {
    if bytes.len() > MAX_ARCHIVE_BYTES
        || crate::services::sync_protocol::sha256_hex(bytes) != revision
    {
        return Err("Session archive failed its integrity check".into());
    }
    let archive: SessionArchive =
        serde_json::from_slice(bytes).map_err(|_| "Invalid session archive")?;
    archive.validate()?;
    Ok(archive)
}

pub(super) fn capture(
    provider: &str,
    id: &str,
    path: &Path,
    root: &Path,
) -> Result<SessionArchive, String> {
    if !matches!(provider, "claude" | "codex") || uuid::Uuid::parse_str(id).is_err() {
        return Err("Session sync currently supports Claude Code and Codex UUID sessions".into());
    }
    // Metadata and transcript must describe the same version, including a Claude /cd.
    let before = file_stamp(path)?;
    if before.0 > MAX_ARCHIVE_BYTES as u64 {
        return Err("Session transcript exceeds the transfer limit".into());
    }
    let meta = match provider {
        "claude"
            if path.parent().and_then(Path::parent) == Some(root)
                && path.ends_with(format!("{id}.jsonl")) =>
        {
            claude::scan_session_file(path)
        }
        "codex" if crate::codex_rollout_file::is_rollout_file(path) => {
            codex::scan_session_file(path)
        }
        _ => return Err("Select a native session transcript".into()),
    }
    .map_err(|e| e.to_string())?
    .filter(|session| session.session_id == id)
    .ok_or("Selected session no longer exists. Refresh the session list")?;
    let archive = capture_file(&meta, path)?;
    if file_stamp(path)? != before {
        return Err(CHANGING.into());
    }
    Ok(archive)
}

pub(super) type SourceStamp = Vec<(PathBuf, u64, u128)>;

fn file_stamp(path: &Path) -> Result<(u64, u128), String> {
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Session transcripts must be regular files".into());
    }
    let modified = meta
        .modified()
        .map_err(|e| e.to_string())?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    Ok((meta.len(), modified.as_nanos()))
}

pub(super) fn source_stamp(provider: &str, source: &Path) -> Result<SourceStamp, String> {
    let (len, modified) = file_stamp(source)?;
    let mut files = vec![(source.to_path_buf(), len, modified)];
    if provider == "claude" {
        files.extend(agent_stamps(source)?);
        files.sort_unstable();
    }
    Ok(files)
}

fn agent_stamps(source: &Path) -> Result<SourceStamp, String> {
    let directory = source.with_extension("").join("subagents");
    if !directory.try_exists().map_err(|e| e.to_string())? {
        return Ok(Vec::new());
    }
    // Callers supply the canonical main path. Reject redirected sidecars.
    if directory.canonicalize().map_err(|e| e.to_string())? != directory {
        return Err("Claude subagent directory does not belong to this session".into());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("agent-") || !name.ends_with(".jsonl") {
            continue;
        }
        if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
            return Err("Claude subagent transcripts must be regular files".into());
        }
        if files.len() >= MAX_FILES {
            return Err("Session has too many subagent transcripts".into());
        }
        let path = entry.path();
        let (len, modified) = file_stamp(&path)?;
        files.push((path, len, modified));
    }
    files.sort_unstable();
    Ok(files)
}

fn capture_file(meta: &SessionMeta, source: &Path) -> Result<SessionArchive, String> {
    let project_dir = meta
        .project_dir
        .clone()
        .filter(|p| !p.is_empty())
        .ok_or("This session has no project directory")?;
    let mut size = 0;
    let records = read_records(source, MAX_ARCHIVE_BYTES as u64, &mut size)?;
    ensure_idle(&meta.provider_id, &records)?;
    let mut agents = BTreeMap::new();
    if meta.provider_id == "claude" {
        let before = agent_stamps(source)?;
        for (path, _, _) in &before {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("Invalid Claude subagent filename")?;
            let records = read_records(path, MAX_SIDECAR_BYTES, &mut size)?;
            if claude_busy(&records) {
                return Err("A Claude subagent is still running. Retry after it finishes".into());
            }
            agents.insert(name.to_owned(), records);
        }
        if before != agent_stamps(source)? {
            return Err(CHANGING.into());
        }
    }
    // A compressed Codex listing uses mtime. Use the transcript timestamp for
    // both forms so compression alone does not change the content hash.
    let last_active = if meta.provider_id == "codex" {
        records
            .iter()
            .rev()
            .find_map(|r| parse_timestamp_to_ms(&r["timestamp"]))
    } else {
        meta.last_active_at
    };
    let created_at = match last_active.or(meta.created_at) {
        Some(time) => time,
        None => (file_stamp(source)?.1 / 1_000_000) as i64,
    };
    let archive = SessionArchive {
        version: 1,
        provider_id: meta.provider_id.clone(),
        session_id: meta.session_id.clone(),
        title: meta.title.clone(),
        project_dir,
        created_at,
        records,
        agents,
    };
    archive.validate()?;
    Ok(archive)
}

fn ensure_idle(provider: &str, records: &[Value]) -> Result<(), String> {
    let busy = if provider == "codex" {
        records
            .iter()
            .rev()
            .filter(|r| r["type"] == "event_msg")
            .find_map(|r| match r["payload"]["type"].as_str()? {
                "task_started" => Some(true),
                "task_complete" | "turn_aborted" | "task_failed" => Some(false),
                _ => None,
            })
            .unwrap_or(false)
    } else {
        // Inline sidechains are history. In an agent file they are the conversation itself.
        claude_busy(
            records
                .iter()
                .filter(|r| r["isSidechain"].as_bool() != Some(true)),
        )
    };
    if busy {
        return Err("This turn is still running. Wait for it to finish before uploading".into());
    }
    Ok(())
}

fn claude_busy<'a>(records: impl IntoIterator<Item = &'a Value>) -> bool {
    let mut pending_tools = BTreeSet::new();
    let mut waiting_for_reply = false;
    for record in records {
        let message = &record["message"];
        let content = &message["content"];
        match (record["type"].as_str(), record["subtype"].as_str()) {
            (Some("system"), Some("compact_boundary" | "turn_duration")) => {
                pending_tools.clear();
                if record["subtype"] == "turn_duration" {
                    waiting_for_reply = false;
                }
                continue;
            }
            (Some("user"), _) => {
                let text = content
                    .as_str()
                    .or_else(|| content[0]["text"].as_str())
                    .unwrap_or_default()
                    .trim_start();
                // A background task notification neither starts nor finishes the receiving turn.
                if text.starts_with("<task-notification>") {
                    continue;
                }
                if text.starts_with("[Request interrupted by user") {
                    pending_tools.clear();
                    waiting_for_reply = false;
                    continue;
                }
                // Claude writes completed local commands (including /cd) as user messages.
                waiting_for_reply = !text.starts_with("<local-command-stdout>")
                    && !text.starts_with("<local-command-stderr>");
            }
            (Some("assistant"), _) => {
                // Claude streams separate blocks with an explicit null stop reason.
                // Older transcripts can omit the field even for a finished reply.
                waiting_for_reply = message.get("stop_reason").is_some_and(|reason| {
                    reason.is_null() || reason == "tool_use" || reason == "pause_turn"
                });
            }
            _ => continue,
        }
        for item in content.as_array().into_iter().flatten() {
            match item["type"].as_str() {
                Some("tool_use") => {
                    if let Some(id) = item["id"].as_str() {
                        pending_tools.insert(id);
                    }
                }
                Some("tool_result") => {
                    if let Some(id) = item["tool_use_id"].as_str() {
                        pending_tools.remove(id);
                    }
                }
                _ => {}
            }
        }
    }
    waiting_for_reply || !pending_tools.is_empty()
}

fn read_records(path: &Path, limit: u64, total: &mut usize) -> Result<Vec<Value>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    if len > limit {
        return Err("Session transcript exceeds the transfer limit".into());
    }
    let limit = limit.min(MAX_ARCHIVE_BYTES.saturating_sub(*total) as u64);
    let reader = crate::codex_rollout_file::reader_from_file(path, file)
        .map_err(|e| e.to_string())?
        .take(limit + 1);
    let mut lines = LineSpans::new(reader);
    let mut records = Vec::new();
    let mut read = 0;
    while let Some(line) = lines.next_line().map_err(|e| e.to_string())? {
        read += u64::from(line.span.len);
        if read > limit {
            return Err("Session archive exceeds 128 MiB".into());
        }
        // LineSpans includes the newline in the span but strips it from the bytes.
        if line.span.len as usize == line.bytes.len() {
            return Err(CHANGING.into());
        }
        if !line.bytes.trim_ascii().is_empty() {
            records.push(
                serde_json::from_slice(line.bytes)
                    .map_err(|_| "Session contains incomplete JSONL records")?,
            );
        }
    }
    if read == 0 || (!crate::codex_rollout_file::is_compressed(path) && read != len) {
        return Err(CHANGING.into());
    }
    *total += read as usize;
    Ok(records)
}

pub(super) fn restore(archive: SessionArchive, project: &Path) -> Result<String, String> {
    let home = match archive.provider_id.as_str() {
        "claude" => crate::config::get_claude_config_dir(),
        _ => crate::codex_config::get_codex_config_dir(),
    };
    let provider = if archive.provider_id == "codex" {
        Some(
            crate::codex_history_migration::codex_live_history_bucket()
                .ok_or("Unable to read the destination Codex provider configuration")?,
        )
    } else {
        None
    };
    restore_into(archive, project, &home, provider.as_deref())
}

pub(super) fn restore_into(
    mut archive: SessionArchive,
    project: &Path,
    home: &Path,
    provider: Option<&str>,
) -> Result<String, String> {
    archive.validate()?;
    let id = uuid::Uuid::new_v4().to_string();
    let cwd = project.to_str().ok_or("Project path must be Unicode")?;
    let mapping = Some((archive.project_dir.as_str(), cwd));
    let (directory, filename) = if archive.provider_id == "claude" {
        // The last /cd overrides the initial cwd, even for archives created before
        // the session scanner started using relocatedCwd as the project directory.
        if let Some(record) = archive.records.iter_mut().rev().find(|r| {
            r["type"] == "relocated"
                && r["relocatedCwd"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
        }) {
            record["relocatedCwd"] = cwd.into();
        }
        let key = claude_project_key(cwd);
        (home.join("projects").join(key), format!("{id}.jsonl"))
    } else {
        let date = chrono::Utc::now();
        (
            home.join("sessions")
                .join(date.format("%Y").to_string())
                .join(date.format("%m").to_string())
                .join(date.format("%d").to_string()),
            format!("rollout-{}-{id}.jsonl", date.format("%Y-%m-%dT%H-%M-%S")),
        )
    };
    // No existing session or index is rewritten. Each restore is a resumable fork.
    let mut files = BTreeMap::new();
    for (name, mut records) in archive.agents {
        rewrite_records(&mut records, &archive.session_id, &id, mapping, None);
        files.insert(format!("{id}/subagents/{name}"), records);
    }
    rewrite_records(
        &mut archive.records,
        &archive.session_id,
        &id,
        mapping,
        provider,
    );
    files.insert(filename.clone(), archive.records);
    write_new_files(home, &directory, files)?;
    Ok(directory.join(filename).to_string_lossy().into_owned())
}

fn rewrite_records(
    records: &mut [Value],
    old_id: &str,
    id: &str,
    mapping: Option<(&str, &str)>,
    provider: Option<&str>,
) {
    for record in records {
        let kind = record["type"].as_str();
        let is_meta = kind == Some("session_meta");
        let workspace = matches!(kind, Some("session_meta" | "turn_context" | "event_msg"));
        let codex_payload = workspace || kind == Some("token_usage_record");
        // Forks can include events and usage owned by other threads.
        let payload = &record["payload"];
        let owner = if is_meta {
            payload.get("id")
        } else {
            payload.get("thread_id").or_else(|| payload.get("threadId"))
        };
        if codex_payload && owner.and_then(Value::as_str).is_some_and(|s| s != old_id) {
            continue;
        }
        if let Some((from, to)) = mapping {
            rewrite_paths(record, from, to, workspace && provider.is_some());
        }
        if !codex_payload {
            for field in ["sessionId", "parentSessionId"] {
                if record[field] == old_id {
                    record[field] = id.into();
                }
            }
            continue;
        }
        let Some(payload) = record.get_mut("payload").filter(|p| p.is_object()) else {
            continue;
        };
        for field in ["thread_id", "threadId", "session_id"] {
            if payload[field] == old_id {
                payload[field] = id.into();
            }
        }
        if is_meta && payload["id"] == old_id {
            payload["id"] = id.into();
            if let Some(provider) = provider {
                payload["model_provider"] = provider.into();
                if payload.get("model_provider_id").is_some() {
                    payload["model_provider_id"] = provider.into();
                }
            }
        } else if payload["type"] == "thread_settings_applied" {
            let Some(provider) = provider else {
                continue;
            };
            if payload["thread_id"].is_null() && payload["threadId"].is_null() {
                payload["thread_id"] = id.into();
            }
            if payload["thread_settings"].is_object() {
                payload["thread_settings"]["model_provider_id"] = provider.into();
            }
        } else if payload["type"] == "thread_goal_updated" && payload["goal"]["threadId"] == old_id
        {
            payload["goal"]["threadId"] = id.into();
        }
    }
}

fn rewrite_paths(value: &mut Value, from: &str, to: &str, workspace: bool) -> bool {
    let mut changed = false;
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                match (key.as_str(), field) {
                    // Only the explicitly selected project is a restored runtime workspace.
                    ("runtime_workspace_roots" | "runtimeWorkspaceRoots", roots) if workspace => {
                        *roots = serde_json::json!([to]);
                        changed = true;
                    }
                    (
                        "cwd" | "workdir" | "path" | "file_path" | "filePath",
                        Value::String(text),
                    ) => {
                        if let Some(path) = relocated_path(text, from, to) {
                            *text = path;
                            changed = true;
                        }
                    }
                    // Keep the original argument string unless a structured path changed.
                    ("arguments", Value::String(text)) => {
                        if let Ok(mut args) = serde_json::from_str::<Value>(text) {
                            if rewrite_paths(&mut args, from, to, false) {
                                *text = args.to_string();
                                changed = true;
                            }
                        }
                    }
                    ("output" | "toolUseResult", _) => {}
                    (_, child) => changed |= rewrite_paths(child, from, to, workspace),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                changed |= rewrite_paths(item, from, to, workspace);
            }
        }
        _ => {}
    }
    changed
}

fn relocated_path(text: &str, from: &str, to: &str) -> Option<String> {
    if from == to {
        return None;
    }
    let from = from.strip_prefix(r"\\?\").unwrap_or(from);
    let path = text.strip_prefix(r"\\?\").unwrap_or(text);
    // Codex CommandExecution and ImageView can use file URLs. Encode the roots
    // only, so an already escaped filename in the suffix stays byte-for-byte intact.
    let (source, target);
    let (from, to) = if text.starts_with("file:///") {
        let mut url = url::Url::parse("file:///").ok()?;
        url.path_segments_mut()
            .ok()?
            .clear()
            .extend(from.split(['/', '\\']).filter(|s| !s.is_empty()));
        source = url;
        target = url::Url::from_file_path(to).ok()?;
        (source.as_str(), target.as_str())
    } else {
        (from, to)
    };
    let from = from.trim_end_matches(['/', '\\']);
    let tail = path.strip_prefix(from).or_else(|| {
        // A Windows rollout can spell the same drive path differently in tool arguments.
        let prefix = path.get(..from.len())?;
        if from.as_bytes().get(1) != Some(&b':') {
            return None;
        }
        prefix
            .replace('\\', "/")
            .eq_ignore_ascii_case(&from.replace('\\', "/"))
            .then(|| &path[from.len()..])
    })?;
    let path = match tail {
        "" | "/" | "\\" => to.to_owned(),
        _ if tail.starts_with(['/', '\\']) => {
            let root = to.trim_end_matches(['/', '\\']);
            format!("{root}{}", tail.replace('\\', "/"))
        }
        _ => return None,
    };
    (path != text).then_some(path)
}

fn claude_project_key(cwd: &str) -> String {
    // Claude normalizes macOS filesystem paths before deriving its directory key.
    let normalized;
    let cwd = if cfg!(target_os = "macos") {
        normalized = cwd.nfc().collect::<String>();
        normalized.as_str()
    } else {
        cwd
    };
    let encoded: String = cwd
        .encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(c) if c.is_ascii_alphanumeric() => char::from(c),
            _ => '-',
        })
        .collect();
    if encoded.len() <= 200 {
        return encoded;
    }
    let hash = cwd.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    });
    let mut number = i64::from(hash).unsigned_abs();
    let mut suffix = Vec::new();
    loop {
        suffix.push(char::from_digit((number % 36) as u32, 36).unwrap());
        number /= 36;
        if number == 0 {
            break;
        }
    }
    format!(
        "{}-{}",
        &encoded[..200],
        suffix.into_iter().rev().collect::<String>()
    )
}

fn write_records(file: &File, records: &[Value]) -> Result<(), String> {
    let mut writer = BufWriter::new(file);
    for record in records {
        serde_json::to_writer(&mut writer, record).map_err(|e| e.to_string())?;
        writer.write_all(b"\n").map_err(|e| e.to_string())?;
    }
    writer.flush().map_err(|e| e.to_string())
}

fn write_new_files(
    home: &Path,
    directory: &Path,
    files: BTreeMap<String, Vec<Value>>,
) -> Result<(), String> {
    fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let relative = directory
        .strip_prefix(home)
        .map_err(|_| "Session destination is outside its client directory")?;
    let mut parent = home.canonicalize().map_err(|e| e.to_string())?;
    for part in relative.components() {
        if !matches!(part, std::path::Component::Normal(_)) {
            return Err("Invalid session destination".into());
        }
        parent.push(part);
        if parent
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return Err("Session destination crosses a symbolic link".into());
        }
        fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    }
    let mut written: Vec<PathBuf> = Vec::new();
    let result = (|| {
        for (name, records) in files {
            let target = parent.join(name);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let file = options.open(&target).map_err(|e| e.to_string())?;
            written.push(target);
            write_records(&file, &records)?;
            file.sync_all().map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    if result.is_err() {
        for path in written {
            let _ = fs::remove_file(path);
        }
    }
    result
}

#[cfg(test)]
mod tests;
