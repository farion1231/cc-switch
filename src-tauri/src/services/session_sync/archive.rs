//! Native JSONL capture and non-destructive restore, adapted from Fluid's
//! MIT-licensed session portability design (https://github.com/JasperRoc/fluid).
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::session_manager::content::{validate_source, SourceLocation};
use crate::session_manager::SessionMeta;

use super::{RemoteSession, MAX_ARCHIVE_BYTES};

const MAX_FILES: usize = 256;
const MAX_SIDECAR_BYTES: u64 = 32 * 1024 * 1024;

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
        rewrite_records(&mut self.records, &self.session_id, logical_id, &[], None);
        for records in self.agents.values_mut() {
            rewrite_records(records, &self.session_id, logical_id, &[], None);
        }
        self.session_id = logical_id.into();
        self.validate()
    }

    pub(super) fn preview(&self) -> Result<Vec<super::RemoteMessage>, String> {
        let file = tempfile::NamedTempFile::with_suffix(".jsonl").map_err(|e| e.to_string())?;
        let mut writer = std::io::BufWriter::new(file.as_file());
        for record in &self.records {
            serde_json::to_writer(&mut writer, record).map_err(|e| e.to_string())?;
            writer.write_all(b"\n").map_err(|e| e.to_string())?;
        }
        writer.flush().map_err(|e| e.to_string())?;
        let mut messages = match self.provider_id.as_str() {
            "codex" => crate::session_manager::providers::codex::load_messages(file.path()),
            _ => crate::session_manager::providers::claude::load_messages(file.path()),
        }?;
        let source = crate::session_manager::content::ValidatedSource {
            provider_id: self.provider_id.clone(),
            raw: file.path().to_string_lossy().into_owned(),
            location: SourceLocation::Path {
                path: file.path().to_path_buf(),
                root: file.path().parent().unwrap().to_path_buf(),
            },
        };
        for message in &mut messages {
            for block in &mut message.blocks {
                if let crate::session_manager::model::SessionBlock::Text { text, full } = block {
                    if let Some(
                        reference @ crate::session_manager::model::ContentRef::Jsonl { .. },
                    ) = full.take()
                    {
                        *text = crate::session_manager::content::resolve_content_ref(
                            &source, &reference,
                        )?;
                    }
                }
            }
            message.content = crate::session_manager::model::project_content(&message.blocks);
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
        match self.provider_id.as_str() {
            "codex"
                if self
                    .records
                    .first()
                    .and_then(|r| r.get("type"))
                    .and_then(Value::as_str)
                    == Some("session_meta")
                    && self.records[0]
                        .pointer("/payload/id")
                        .and_then(Value::as_str)
                        == Some(&self.session_id)
                    && self.agents.is_empty() => {}
            "claude"
                if self.records.iter().any(|r| {
                    r.get("sessionId").and_then(Value::as_str) == Some(&self.session_id)
                }) => {}
            _ => return Err("Native session metadata does not match the archive".into()),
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

pub(super) fn capture(provider: &str, id: &str, source: &str) -> Result<SessionArchive, String> {
    if !matches!(provider, "claude" | "codex") || uuid::Uuid::parse_str(id).is_err() {
        return Err("Session sync currently supports Claude Code and Codex UUID sessions".into());
    }
    let validated = validate_source(provider, source)?;
    let SourceLocation::Path { path, root } = validated.location else {
        return Err("Session must be a native JSONL file".into());
    };
    let meta = match provider {
        "claude" => crate::session_manager::providers::claude::scan_session_file(&path),
        _ => crate::session_manager::providers::codex::scan_session_file(&path),
    }
    .map_err(|e| e.to_string())?
    .filter(|session| session.session_id == id)
    .ok_or("Selected session no longer exists. Refresh the session list")?;
    capture_file(&meta, &path, &root)
}

pub(super) type SourceStamp = Vec<(PathBuf, u64, u128)>;

pub(super) fn source_stamp(provider: &str, source: &Path) -> Result<SourceStamp, String> {
    let mut files = vec![source.to_path_buf()];
    if provider == "claude" {
        let directory = source.with_extension("").join("subagents");
        if directory.is_dir() {
            for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("agent-") && name.ends_with(".jsonl") {
                    files.push(entry.path());
                }
            }
        }
    }
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let meta = fs::metadata(&path).map_err(|e| e.to_string())?;
            let modified = meta
                .modified()
                .map_err(|e| e.to_string())?
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos();
            Ok((path, meta.len(), modified))
        })
        .collect()
}

fn capture_file(meta: &SessionMeta, source: &Path, root: &Path) -> Result<SessionArchive, String> {
    let project_dir = meta
        .project_dir
        .clone()
        .filter(|p| !p.is_empty())
        .ok_or("This session has no project directory")?;
    let mut size = 0;
    let records = read_records(source, MAX_ARCHIVE_BYTES as u64, &mut size)?;
    let mut agents = BTreeMap::new();
    if meta.provider_id == "claude" {
        let directory = source.with_extension("").join("subagents");
        if directory.exists() {
            let directory = directory.canonicalize().map_err(|e| e.to_string())?;
            if !directory.starts_with(root) {
                return Err("Claude subagent directory is outside its session root".into());
            }
            for entry in fs::read_dir(&directory).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with("agent-") || !name.ends_with(".jsonl") {
                    continue;
                }
                if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
                    return Err("Claude subagent transcripts must be regular files".into());
                }
                if agents.len() >= MAX_FILES {
                    return Err("Session has too many subagent transcripts".into());
                }
                agents.insert(
                    name,
                    read_records(&entry.path(), MAX_SIDECAR_BYTES, &mut size)?,
                );
            }
        }
    }
    ensure_idle(&meta.provider_id, &records)?;
    let archive = SessionArchive {
        version: 1,
        provider_id: meta.provider_id.clone(),
        session_id: meta.session_id.clone(),
        title: meta.title.clone(),
        project_dir,
        created_at: meta
            .last_active_at
            .or(meta.created_at)
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis()),
        records,
        agents,
    };
    archive.validate()?;
    Ok(archive)
}

fn ensure_idle(provider: &str, records: &[Value]) -> Result<(), String> {
    let busy = if provider == "codex" {
        let mut active = false;
        for record in records {
            if record.get("type").and_then(Value::as_str) == Some("event_msg") {
                match record.pointer("/payload/type").and_then(Value::as_str) {
                    Some("task_started") => active = true,
                    Some("task_complete" | "turn_aborted" | "task_failed") => active = false,
                    _ => {}
                }
            }
        }
        active
    } else {
        let mut pending_tools = BTreeSet::new();
        let mut last_message = None;
        for record in records {
            if record.get("type").and_then(Value::as_str) == Some("system")
                && record.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
            {
                pending_tools.clear();
            }
            if record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let kind = record.get("type").and_then(Value::as_str);
            if matches!(kind, Some("user" | "assistant")) {
                last_message = kind;
            }
            if let Some(content) = record.pointer("/message/content").and_then(Value::as_array) {
                for item in content {
                    match item.get("type").and_then(Value::as_str) {
                        Some("tool_use") => {
                            if let Some(id) = item.get("id").and_then(Value::as_str) {
                                pending_tools.insert(id);
                            }
                        }
                        Some("tool_result") => {
                            if let Some(id) = item.get("tool_use_id").and_then(Value::as_str) {
                                pending_tools.remove(id);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        last_message == Some("user") || !pending_tools.is_empty()
    };
    if busy {
        return Err("This turn is still running. Wait for it to finish before uploading".into());
    }
    Ok(())
}

fn read_records(path: &Path, limit: u64, total: &mut usize) -> Result<Vec<Value>, String> {
    let before = fs::metadata(path).map_err(|e| e.to_string())?;
    if before.len() > limit {
        return Err("Session transcript exceeds the transfer limit".into());
    }
    let reader: Box<dyn Read> = if crate::codex_rollout_file::is_compressed(path) {
        Box::new(crate::codex_rollout_file::open_reader(path).map_err(|e| e.to_string())?)
    } else {
        Box::new(File::open(path).map_err(|e| e.to_string())?)
    };
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    *total = total.saturating_add(bytes.len());
    if bytes.len() as u64 > limit || *total > MAX_ARCHIVE_BYTES {
        return Err("Session archive exceeds 128 MiB".into());
    }
    let after = fs::metadata(path).map_err(|e| e.to_string())?;
    if before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
        || !bytes.ends_with(b"\n")
    {
        return Err("Session is changing. Wait for the current turn to finish and retry".into());
    }
    bytes
        .split(|c| *c == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
        .map(|line| {
            serde_json::from_slice(line)
                .map_err(|_| "Session contains incomplete JSONL records".into())
        })
        .collect()
}

pub(super) fn restore(archive: SessionArchive, project_dir: &str) -> Result<String, String> {
    archive.validate()?;
    let project = dunce::canonicalize(project_dir)
        .map_err(|_| "Choose an existing local project directory")?;
    if !project.is_dir() {
        return Err("Choose an existing local project directory".into());
    }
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
    restore_into(archive, &project, &home, provider.as_deref())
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
    let mappings = vec![(archive.project_dir.clone(), cwd.to_string())];
    let (directory, filename) = if archive.provider_id == "claude" {
        let key = claude_project_key(cwd);
        (home.join("projects").join(key), format!("{id}.jsonl"))
    } else {
        let date = chrono::Utc::now();
        (
            home.join("sessions")
                .join(date.format("%Y/%m/%d").to_string()),
            format!("rollout-{}-{id}.jsonl", date.format("%Y-%m-%dT%H-%M-%S")),
        )
    };
    // No existing session or index is rewritten. Each restore is a resumable fork.
    let mut files: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for (name, records) in &mut archive.agents {
        rewrite_records(records, &archive.session_id, &id, &mappings, None);
        files.insert(format!("{id}/subagents/{name}"), std::mem::take(records));
    }
    rewrite_records(
        &mut archive.records,
        &archive.session_id,
        &id,
        &mappings,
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
    mappings: &[(String, String)],
    provider: Option<&str>,
) {
    for record in records {
        if !mappings.is_empty() {
            rewrite_paths(record, mappings);
        }
        for field in ["sessionId", "parentSessionId"] {
            if record.get(field).and_then(Value::as_str) == Some(old_id) {
                record[field] = id.into();
            }
        }
        if let (Some(_), Some((_, cwd))) = (provider, mappings.first()) {
            if matches!(
                record["type"].as_str(),
                Some("session_meta" | "turn_context" | "event_msg")
            ) {
                if let Some(payload) = record.get_mut("payload") {
                    relocate_workspace_roots(payload, cwd);
                }
            }
        }
        if record.get("type").and_then(Value::as_str) == Some("event_msg")
            && record.pointer("/payload/type").and_then(Value::as_str)
                == Some("thread_settings_applied")
        {
            if let Some(payload) = record.get_mut("payload").and_then(Value::as_object_mut) {
                if payload
                    .get("thread_id")
                    .and_then(Value::as_str)
                    .is_none_or(|v| v == old_id)
                {
                    payload.insert("thread_id".into(), id.into());
                    if let (Some(provider), Some(settings)) = (
                        provider,
                        payload
                            .get_mut("thread_settings")
                            .and_then(Value::as_object_mut),
                    ) {
                        settings.insert("model_provider_id".into(), provider.into());
                    }
                }
            }
        }
        if record.get("type").and_then(Value::as_str) == Some("session_meta") {
            if let Some(payload) = record.get_mut("payload").and_then(Value::as_object_mut) {
                payload.insert("id".into(), id.into());
                if let Some(provider) = provider {
                    payload.insert("model_provider".into(), provider.into());
                    if payload.contains_key("model_provider_id") {
                        payload.insert("model_provider_id".into(), provider.into());
                    }
                }
            }
        }
    }
}

// Only the explicitly selected local project is a restored runtime workspace.
fn relocate_workspace_roots(value: &mut Value, cwd: &str) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if matches!(
                    key.as_str(),
                    "runtime_workspace_roots" | "runtimeWorkspaceRoots"
                ) {
                    *value = serde_json::json!([cwd]);
                } else {
                    relocate_workspace_roots(value, cwd);
                }
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|v| relocate_workspace_roots(v, cwd)),
        _ => {}
    }
}

fn rewrite_paths(value: &mut Value, mappings: &[(String, String)]) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                match (key.as_str(), field) {
                    (
                        "cwd" | "workdir" | "path" | "file_path" | "filePath",
                        Value::String(text),
                    ) => {
                        for (from, to) in mappings {
                            if let Some(tail) = text.strip_prefix(from.as_str()) {
                                if tail.is_empty() || tail.starts_with(['/', '\\']) {
                                    *text = format!("{to}{}", tail.replace('\\', "/"));
                                    break;
                                }
                            }
                        }
                    }
                    // Codex serializes tool arguments as a JSON string. Leave all
                    // other strings (including quoted JSON in chat) byte-for-byte intact.
                    ("arguments", Value::String(text)) => {
                        if let Ok(mut args) = serde_json::from_str::<Value>(text) {
                            let before = args.clone();
                            rewrite_paths(&mut args, mappings);
                            if args != before {
                                *text = args.to_string();
                            }
                        }
                    }
                    ("output" | "toolUseResult", _) => {}
                    (_, child) => rewrite_paths(child, mappings),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| rewrite_paths(v, mappings)),
        _ => {}
    }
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
            let mut file = options.open(&target).map_err(|e| e.to_string())?;
            written.push(target);
            for record in records {
                serde_json::to_writer(&mut file, &record).map_err(|e| e.to_string())?;
                file.write_all(b"\n").map_err(|e| e.to_string())?;
            }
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
