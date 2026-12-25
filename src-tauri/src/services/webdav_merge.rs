//! Shared configuration merge and durable local half of WebDAV transactions.

pub(crate) mod preview;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{params, types::ValueRef, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zip::write::SimpleFileOptions;

use super::skill::{skill_state_read_guard, skill_state_write_guard};
use super::sync_protocol::{sha256_hex, MAX_SYNC_ARTIFACT_BYTES};
use super::webdav_sync::archive::{
    is_local_skills_path, restore_skills_zip, restore_skills_zip_journaled,
    zip_complete_skills_ssot, zip_shared_skills_ssot,
};

static APPLICATION_GENERATION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn application_generation() -> u64 {
    APPLICATION_GENERATION.load(Ordering::Acquire)
}
use crate::database::{lock_conn, Database};
use crate::error::AppError;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SyncDocument {
    pub schema_version: u32,
    pub entities: BTreeMap<String, BTreeMap<String, Value>>,
    pub files: BTreeMap<String, SkillFileMeta>,
    pub tombstones: BTreeSet<String>,
}

impl Default for SyncDocument {
    fn default() -> Self {
        Self {
            schema_version: 1,
            entities: BTreeMap::new(),
            files: BTreeMap::new(),
            tombstones: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct SkillFileMeta {
    pub sha256: String,
    pub mode: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct SyncSnapshot {
    pub document: SyncDocument,
    pub skills_zip: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResolutionRequest {
    pub token: String,
    pub choices: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncConflict {
    pub id: String,
    pub entity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub kind: String,
}

pub(crate) struct MergeResult {
    pub document: SyncDocument,
    pub conflicts: Vec<SyncConflict>,
    pub token: String,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingTransaction {
    pub id: String,
    pub captured: SyncDocument,
    pub target: SyncSnapshot,
    pub remote_committed: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LocalSyncState {
    pub baseline: Option<SyncDocument>,
    pub head: Option<String>,
    pub pending: Option<PendingTransaction>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectionCleanup {
    pub id: String,
    pub kind: String,
    pub payload: Value,
}

const PROJECTION_CLEANUP_SCOPE: &str = "__projection_cleanup__";
const PROJECTION_CLEANUP_TABLES: &[(&str, &str)] = &[
    ("mcp_servers", "mcp"),
    ("skills", "skill"),
    ("providers", "provider"),
    ("prompts", "prompt"),
];

struct TableSpec {
    name: &'static str,
    key: &'static [&'static str],
    columns: &'static [&'static str],
    json: &'static [&'static str],
}

const TABLES: &[TableSpec] = &[
    TableSpec {
        name: "providers",
        key: &["app_type", "id"],
        columns: &[
            "id",
            "app_type",
            "name",
            "settings_config",
            "website_url",
            "category",
            "created_at",
            "sort_index",
            "notes",
            "icon",
            "icon_color",
            "meta",
        ],
        json: &["settings_config", "meta"],
    },
    TableSpec {
        name: "provider_endpoints",
        key: &["app_type", "provider_id", "url"],
        columns: &["provider_id", "app_type", "url", "added_at"],
        json: &[],
    },
    TableSpec {
        name: "mcp_servers",
        key: &["id"],
        columns: &[
            "id",
            "name",
            "server_config",
            "description",
            "homepage",
            "docs",
            "tags",
        ],
        json: &["server_config", "tags"],
    },
    TableSpec {
        name: "prompts",
        key: &["app_type", "id"],
        columns: &[
            "id",
            "app_type",
            "name",
            "content",
            "description",
            "created_at",
            "updated_at",
        ],
        json: &[],
    },
    TableSpec {
        name: "skills",
        key: &["id"],
        columns: &[
            "id",
            "name",
            "description",
            "directory",
            "repo_owner",
            "repo_name",
            "repo_branch",
            "readme_url",
            "repo_host",
        ],
        json: &[],
    },
    TableSpec {
        name: "skill_repos",
        key: &["owner", "name"],
        columns: &["owner", "name", "branch", "host"],
        json: &[],
    },
    TableSpec {
        name: "profiles",
        key: &["id"],
        columns: &[
            "id",
            "name",
            "payload",
            "sort_order",
            "created_at",
            "updated_at",
        ],
        json: &["payload"],
    },
    TableSpec {
        name: "settings",
        key: &["key"],
        columns: &["key", "value"],
        json: &[],
    },
    TableSpec {
        name: "proxy_config",
        key: &["app_type"],
        columns: &[
            "app_type",
            "max_retries",
            "streaming_first_byte_timeout",
            "streaming_idle_timeout",
            "non_streaming_timeout",
            "circuit_failure_threshold",
            "circuit_success_threshold",
            "circuit_timeout_seconds",
            "circuit_error_rate_threshold",
            "circuit_min_requests",
            "default_cost_multiplier",
            "pricing_model_source",
        ],
        json: &[],
    },
];

fn error(message: impl Into<String>) -> AppError {
    AppError::Config(message.into())
}

fn shared_setting(key: &str) -> bool {
    matches!(
        key,
        "custom_icons"
            | "rectifier_config"
            | "optimizer_config"
            | "copilot_optimizer_config"
            | "privacy_filter_config"
    )
}

fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), canonical(value)))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(canonical).collect()),
        value => value.clone(),
    }
}

fn serialize(value: &impl Serialize) -> Result<String, AppError> {
    serde_json::to_string(value).map_err(|source| AppError::JsonSerialize { source })
}

fn deserialize<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, AppError> {
    serde_json::from_str(text).map_err(|_| error("Invalid WebDAV transaction metadata"))
}

fn row_key(spec: &TableSpec, row: &Value) -> Result<String, AppError> {
    let values = spec
        .key
        .iter()
        .map(|key| {
            row.get(*key)
                .filter(|v| v.is_string())
                .cloned()
                .ok_or_else(|| error(format!("Invalid {} identity", spec.name)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    serialize(&values)
}

fn entity_path(table: &str, key: &str) -> String {
    format!("{table}/{key}")
}

fn file_path(path: &str) -> String {
    format!("files/{path}")
}

fn validate_relative_path(path: &str) -> Result<(), AppError> {
    if path.is_empty()
        || path.len() > 4096
        || path.contains(['\\', ':', '\0'])
        || path.split('/').any(|part| {
            part.is_empty()
                || matches!(part, "." | "..")
                || part.ends_with(['.', ' '])
                || matches!(
                    part.split('.')
                        .next()
                        .unwrap_or("")
                        .to_ascii_uppercase()
                        .as_str(),
                    "CON"
                        | "PRN"
                        | "AUX"
                        | "NUL"
                        | "COM1"
                        | "COM2"
                        | "COM3"
                        | "COM4"
                        | "COM5"
                        | "COM6"
                        | "COM7"
                        | "COM8"
                        | "COM9"
                        | "LPT1"
                        | "LPT2"
                        | "LPT3"
                        | "LPT4"
                        | "LPT5"
                        | "LPT6"
                        | "LPT7"
                        | "LPT8"
                        | "LPT9"
                )
        })
    {
        return Err(error("Unsafe Skills relative path"));
    }
    Ok(())
}

type SkillFiles = BTreeMap<String, (SkillFileMeta, Vec<u8>)>;

fn read_files(raw: &[u8]) -> Result<SkillFiles, AppError> {
    if raw.len() as u64 > MAX_SYNC_ARTIFACT_BYTES {
        return Err(error("Skills ZIP exceeds size limit"));
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(raw))
        .map_err(|e| error(format!("Invalid Skills ZIP: {e}")))?;
    if archive.len() > 30_000 {
        return Err(error("Skills ZIP has too many entries"));
    }
    let mut files = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|e| error(format!("Invalid Skills ZIP entry: {e}")))?;
        let name = entry.name().to_string();
        validate_relative_path(name.trim_end_matches('/'))?;
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() || !names.insert(name.to_lowercase()) {
            return Err(error("Duplicate or symbolic Skills ZIP path"));
        }
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(MAX_SYNC_ARTIFACT_BYTES.saturating_sub(total) + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| error(format!("Read Skills ZIP failed: {e}")))?;
        total += bytes.len() as u64;
        if total > MAX_SYNC_ARTIFACT_BYTES {
            return Err(error("Expanded Skills ZIP exceeds size limit"));
        }
        let mode = entry.unix_mode().unwrap_or(0o644) & 0o777;
        files.insert(
            name,
            (
                SkillFileMeta {
                    sha256: sha256_hex(&bytes),
                    mode,
                },
                bytes,
            ),
        );
    }
    for name in files.keys() {
        let mut parent = name.as_str();
        while let Some((prefix, _)) = parent.rsplit_once('/') {
            if names.contains(&prefix.to_lowercase()) {
                return Err(error("Skills file conflicts with a directory"));
            }
            parent = prefix;
        }
    }
    Ok(files)
}

fn write_files(files: SkillFiles) -> Result<Vec<u8>, AppError> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, (meta, bytes)) in files {
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(meta.mode);
        writer
            .start_file(name, options)
            .map_err(|e| error(format!("Write Skills ZIP failed: {e}")))?;
        writer
            .write_all(&bytes)
            .map_err(|e| error(format!("Write Skills ZIP failed: {e}")))?;
    }
    Ok(writer
        .finish()
        .map_err(|e| error(format!("Finish Skills ZIP failed: {e}")))?
        .into_inner())
}

fn document_from_connection(conn: &Connection) -> Result<SyncDocument, AppError> {
    let mut document = SyncDocument::default();
    for spec in TABLES {
        let mut statement = conn.prepare(&format!(
            "SELECT {} FROM {}",
            spec.columns.join(","),
            spec.name
        ))?;
        let mut rows = statement.query([])?;
        let mut entities = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let mut object = serde_json::Map::new();
            for (index, column) in spec.columns.iter().enumerate() {
                let value = match row.get_ref(index)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(value) => json!(value),
                    ValueRef::Real(value) => json!(value),
                    ValueRef::Text(bytes) => {
                        let text = std::str::from_utf8(bytes)
                            .map_err(|_| error("Invalid UTF-8 configuration"))?;
                        if spec.json.contains(column) {
                            canonical(&serde_json::from_str::<Value>(text).map_err(|_| {
                                error(format!("Invalid JSON in {}.{column}", spec.name))
                            })?)
                        } else {
                            Value::String(text.to_string())
                        }
                    }
                    ValueRef::Blob(_) => {
                        return Err(error("Unexpected blob in shared configuration"))
                    }
                };
                object.insert(column.to_string(), value);
            }
            if spec.name == "settings" && !shared_setting(object["key"].as_str().unwrap_or("")) {
                continue;
            }
            // Account bindings and native-file ownership belong to this device.
            if spec.name == "providers" {
                if let Some(meta) = object.get_mut("meta").and_then(Value::as_object_mut) {
                    for key in ["authBinding", "githubAccountId", "liveConfigManaged"] {
                        meta.remove(key);
                    }
                }
            }
            if spec.name == "mcp_servers" {
                if let Some(config) = object
                    .get_mut("server_config")
                    .and_then(Value::as_object_mut)
                {
                    config.remove("cwd");
                }
            }
            let value = canonical(&Value::Object(object));
            entities.insert(row_key(spec, &value)?, value);
        }
        document.entities.insert(spec.name.to_string(), entities);
    }
    Ok(document)
}

fn capture_with_connection(conn: &Connection) -> Result<SyncSnapshot, AppError> {
    let temporary = tempfile::tempdir()
        .map_err(|e| error(format!("Create Skills snapshot directory failed: {e}")))?;
    let path = temporary.path().join("skills.zip");
    zip_shared_skills_ssot(&path)?;
    let skills_zip = std::fs::read(&path).map_err(|e| AppError::io(&path, e))?;
    let mut document = document_from_connection(conn)?;
    document.files = read_files(&skills_zip)?
        .into_iter()
        .map(|(path, (meta, _))| (path, meta))
        .collect();
    Ok(SyncSnapshot {
        document,
        skills_zip,
    })
}

pub(crate) fn capture_local(db: &Database) -> Result<SyncSnapshot, AppError> {
    let _skills = skill_state_read_guard();
    let conn = lock_conn!(db.conn);
    capture_with_connection(&conn)
}

pub(crate) fn read_legacy_snapshot(
    db_sql: &[u8],
    skills_zip: &[u8],
) -> Result<SyncSnapshot, AppError> {
    let sql = std::str::from_utf8(db_sql).map_err(|_| error("Legacy snapshot SQL is not UTF-8"))?;
    let (_staging, conn) = Database::stage_sync_sql(sql)?;
    let mut document = document_from_connection(&conn)?;
    document.files = read_files(skills_zip)?
        .into_iter()
        .map(|(path, (meta, _))| (path, meta))
        .collect();
    let snapshot = SyncSnapshot {
        document,
        skills_zip: skills_zip.to_vec(),
    };
    validate_snapshot(&snapshot)?;
    Ok(snapshot)
}

fn validate_document(document: &SyncDocument) -> Result<(), AppError> {
    if document.schema_version != 1 {
        return Err(error("Unsupported shared configuration schema"));
    }
    let mut skill_directories = BTreeSet::new();
    for (table, rows) in &document.entities {
        let spec = TABLES
            .iter()
            .find(|spec| spec.name == table)
            .ok_or_else(|| error("Unknown shared configuration table"))?;
        for (key, row) in rows {
            let object = row
                .as_object()
                .ok_or_else(|| error("Invalid shared configuration row"))?;
            if object.len() != spec.columns.len()
                || object
                    .keys()
                    .any(|column| !spec.columns.contains(&column.as_str()))
                || row_key(spec, row)? != *key
                || document.tombstones.contains(&entity_path(table, key))
            {
                return Err(error("Invalid shared configuration fields or identity"));
            }
            for (column, value) in object {
                if spec.json.contains(&column.as_str()) {
                    let valid = if column == "tags" {
                        value
                            .as_array()
                            .is_some_and(|tags| tags.iter().all(Value::is_string))
                    } else {
                        value.is_object()
                    };
                    if !valid {
                        return Err(error(format!("Invalid JSON shape in {table}.{column}")));
                    }
                } else if matches!(
                    column.as_str(),
                    "created_at" | "updated_at" | "sort_index" | "sort_order" | "added_at"
                ) {
                    if !value.is_null() && value.as_i64().is_none() {
                        return Err(error("Invalid shared integer field"));
                    }
                } else if table == "proxy_config"
                    && column != "app_type"
                    && column != "default_cost_multiplier"
                    && column != "pricing_model_source"
                {
                    if value
                        .as_f64()
                        .is_none_or(|number| number < 0.0 || !number.is_finite())
                    {
                        return Err(error("Invalid shared proxy parameter"));
                    }
                } else if !value.is_null() && !value.is_string() {
                    return Err(error("Invalid shared text field"));
                }
            }
            for column in [
                "name",
                "content",
                "settings_config",
                "server_config",
                "tags",
                "meta",
                "payload",
            ] {
                if spec.columns.contains(&column) && row[column].is_null() {
                    return Err(error("Missing required shared configuration field"));
                }
            }
            if table == "providers"
                && ["authBinding", "githubAccountId", "liveConfigManaged"]
                    .iter()
                    .any(|field| row["meta"].get(*field).is_some())
            {
                return Err(error(
                    "Device-local provider metadata in shared configuration",
                ));
            }
            if table == "profiles" {
                let payload = row["payload"]
                    .as_object()
                    .ok_or_else(|| error("Invalid Profile payload"))?;
                if payload
                    .keys()
                    .any(|key| !matches!(key.as_str(), "providers" | "mcp" | "skills" | "prompts"))
                {
                    return Err(error("Unknown Profile payload field"));
                }
                for value in payload.values() {
                    if value.as_object().is_none_or(|apps| {
                        apps.keys().any(|key| {
                            !matches!(key.as_str(), "claude" | "claude-desktop" | "codex")
                        })
                    }) {
                        return Err(error("Unknown Profile application"));
                    }
                }
                serde_json::from_value::<super::profile::ProfilePayload>(row["payload"].clone())
                    .map_err(|_| error("Invalid Profile references"))?;
            }
            if table == "mcp_servers" && row["server_config"].get("cwd").is_some() {
                return Err(error(
                    "Device-local MCP working directory in shared configuration",
                ));
            }
            if table == "settings" && !shared_setting(row["key"].as_str().unwrap_or("")) {
                return Err(error("Device-local setting in shared configuration"));
            }
            if table == "skills" {
                let directory = row["directory"]
                    .as_str()
                    .ok_or_else(|| error("Invalid Skill directory"))?;
                validate_relative_path(directory)?;
                if !skill_directories.insert(directory.to_lowercase()) {
                    return Err(error("Multiple Skills own the same directory"));
                }
            }
        }
    }
    if document.entities.len() != TABLES.len() {
        return Err(error("Incomplete shared configuration document"));
    }
    for endpoint in document.entities["provider_endpoints"].values() {
        let provider = serialize(&vec![
            endpoint["app_type"].clone(),
            endpoint["provider_id"].clone(),
        ])?;
        if !document.entities["providers"].contains_key(&provider) {
            return Err(error("Provider endpoint references absent provider"));
        }
    }
    let mut folded = BTreeSet::new();
    for (path, meta) in &document.files {
        validate_relative_path(path)?;
        if is_local_skills_path(path) {
            return Err(error("Device-local Skills path in shared configuration"));
        }
        if meta.sha256.len() != 64
            || !meta.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || meta.mode > 0o777
            || !folded.insert(path.to_lowercase())
            || document.tombstones.contains(&file_path(path))
        {
            return Err(error("Invalid Skills file metadata"));
        }
    }
    Ok(())
}

pub(crate) fn validate_snapshot(snapshot: &SyncSnapshot) -> Result<(), AppError> {
    validate_document(&snapshot.document)?;
    let actual = read_files(&snapshot.skills_zip)?
        .into_iter()
        .map(|(path, (meta, _))| (path, meta))
        .collect::<BTreeMap<_, _>>();
    if actual != snapshot.document.files {
        return Err(error("Skills file manifest does not match archive"));
    }
    Ok(())
}

struct MergeContext<'a> {
    token: String,
    resolution: Option<&'a ResolutionRequest>,
    conflicts: Vec<SyncConflict>,
}

impl MergeContext<'_> {
    fn choose<T: Clone>(
        &mut self,
        path: &str,
        field: Option<&str>,
        kind: &str,
        local: Option<&T>,
        remote: Option<&T>,
    ) -> Option<T> {
        let id = sha256_hex(format!("{path}\0{}", field.unwrap_or("")).as_bytes());
        let choice = self
            .resolution
            .filter(|resolution| resolution.token == self.token)
            .and_then(|resolution| resolution.choices.get(&id));
        match choice.map(String::as_str) {
            Some("local") => local.cloned(),
            Some("remote") => remote.cloned(),
            _ => {
                self.conflicts.push(SyncConflict {
                    id,
                    entity: if path.starts_with("provider_endpoints/") {
                        format!("provider_endpoints/{}", &sha256_hex(path.as_bytes())[..12])
                    } else {
                        path.to_string()
                    },
                    field: field.map(str::to_string),
                    kind: if kind == "delete_edit" {
                        if local.is_none() {
                            "local_deleted"
                        } else {
                            "remote_deleted"
                        }
                    } else {
                        kind
                    }
                    .to_string(),
                });
                local.cloned()
            }
        }
    }

    fn value(
        &mut self,
        path: &str,
        base: Option<&Value>,
        local: Option<&Value>,
        remote: Option<&Value>,
    ) -> Option<Value> {
        if local == remote {
            return local.cloned();
        }
        if local == base {
            return remote.cloned();
        }
        if remote == base {
            return local.cloned();
        }
        if let (Some(base), Some(local), Some(remote)) = (
            base.and_then(Value::as_object),
            local.and_then(Value::as_object),
            remote.and_then(Value::as_object),
        ) {
            let mut merged = serde_json::Map::new();
            let fields = base
                .keys()
                .chain(local.keys())
                .chain(remote.keys())
                .collect::<BTreeSet<_>>();
            for field in fields {
                let (b, l, r) = (base.get(field), local.get(field), remote.get(field));
                let value = if field == "updated_at" {
                    l.into_iter()
                        .chain(r)
                        .filter_map(Value::as_i64)
                        .max()
                        .map(|value| json!(value))
                        .or_else(|| l.cloned())
                        .or_else(|| r.cloned())
                } else if l == r {
                    l.cloned()
                } else if l == b {
                    r.cloned()
                } else if r == b {
                    l.cloned()
                } else {
                    self.choose(path, Some(field), "edit_edit", l, r)
                };
                if let Some(value) = value {
                    merged.insert(field.clone(), value);
                }
            }
            return Some(canonical(&Value::Object(merged)));
        }
        self.choose(
            path,
            None,
            if local.is_none() || remote.is_none() {
                "delete_edit"
            } else {
                "identity_collision"
            },
            local,
            remote,
        )
    }
}

fn profile_references(row: &Value) -> Result<BTreeSet<(String, String)>, AppError> {
    let mut references = BTreeSet::new();
    for (section, table, list) in [
        ("providers", "providers", false),
        ("mcp", "mcp_servers", true),
        ("skills", "skills", true),
        ("prompts", "prompts", false),
    ] {
        let Some(apps) = row["payload"][section].as_object() else {
            continue;
        };
        for (app, value) in apps {
            let ids = if list {
                value
                    .as_array()
                    .map(|ids| ids.iter().filter_map(Value::as_str).collect::<Vec<_>>())
                    .unwrap_or_default()
            } else {
                value
                    .as_str()
                    .into_iter()
                    .filter(|id| !id.is_empty())
                    .collect()
            };
            for id in ids {
                let key = if matches!(table, "providers" | "prompts") {
                    serialize(&[app.as_str(), id])?
                } else {
                    serialize(&[id])?
                };
                references.insert((table.to_string(), key));
            }
        }
    }
    Ok(references)
}

/// Remove only references introduced by this merge. Historical dangling IDs keep
/// their existing Profile semantics, including an unrecorded (null) application.
fn remove_new_profile_reference(
    merged: &mut SyncDocument,
    base: Option<&SyncDocument>,
    selected: &SyncDocument,
    table: &str,
    key: &str,
) -> Result<(), AppError> {
    let identity: Vec<String> = deserialize(key)?;
    let id = identity
        .last()
        .ok_or_else(|| error("Invalid Profile reference identity"))?;
    let section = match table {
        "providers" => "providers",
        "mcp_servers" => "mcp",
        "skills" => "skills",
        "prompts" => "prompts",
        _ => return Ok(()),
    };
    let existing = merged.entities[table]
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    for (profile_key, profile) in merged.entities.get_mut("profiles").unwrap() {
        let previous = base.and_then(|base| base.entities["profiles"].get(profile_key));
        let old_references = previous
            .map(profile_references)
            .transpose()?
            .unwrap_or_default();
        if old_references.contains(&(table.to_string(), key.to_string())) {
            continue;
        }
        let selected_profile = selected.entities["profiles"].get(profile_key);
        let Some(apps) = profile["payload"][section].as_object_mut() else {
            continue;
        };
        for (app, value) in apps {
            if matches!(table, "providers" | "prompts") && identity.first() != Some(app) {
                continue;
            }
            let selected_value =
                selected_profile.and_then(|profile| profile["payload"][section].get(app));
            if matches!(table, "mcp_servers" | "skills") {
                if let Some(ids) = value.as_array_mut() {
                    if ids.iter().any(|value| value.as_str() == Some(id)) {
                        ids.retain(|value| value.as_str() != Some(id));
                        if ids.is_empty() && selected_value.is_none_or(Value::is_null) {
                            *value = Value::Null;
                        }
                    }
                }
            } else if value.as_str() == Some(id) {
                let replacement = selected_value.cloned().unwrap_or(Value::Null);
                let safe = if let Some(replacement_id) =
                    replacement.as_str().filter(|id| !id.is_empty())
                {
                    let replacement_key = serialize(&[app.as_str(), replacement_id])?;
                    replacement_id != id
                        && (existing.contains(&replacement_key)
                            || old_references.contains(&(table.to_string(), replacement_key)))
                } else {
                    true
                };
                *value = if safe { replacement } else { Value::Null };
            }
        }
    }
    Ok(())
}

fn merge_profile_dependencies(
    context: &mut MergeContext<'_>,
    merged: &mut SyncDocument,
    base: Option<&SyncDocument>,
    local: &SyncDocument,
    remote: &SyncDocument,
) -> Result<(), AppError> {
    let mut missing = BTreeSet::new();
    for (key, profile) in &merged.entities["profiles"] {
        let previous = base.and_then(|base| base.entities["profiles"].get(key));
        let previous = previous
            .map(profile_references)
            .transpose()?
            .unwrap_or_default();
        for (table, reference) in profile_references(profile)?.difference(&previous) {
            if !merged.entities[table].contains_key(reference)
                && [local, remote].iter().any(|side| {
                    side.entities[table].contains_key(reference)
                        && side.entities["profiles"].get(key).is_some_and(|row| {
                            profile_references(row).is_ok_and(|refs| {
                                refs.contains(&(table.clone(), reference.clone()))
                            })
                        })
                })
            {
                missing.insert((table.clone(), reference.clone()));
            }
        }
    }
    for (table, key) in missing {
        let path = entity_path(&table, &key);
        // A reference and a child edit describe the same deletion decision.
        context.conflicts.retain(|conflict| conflict.entity != path);
        if table == "skills" {
            let directories = [local, remote]
                .iter()
                .filter_map(|side| side.entities["skills"].get(&key))
                .filter_map(|row| row["directory"].as_str())
                .map(str::to_lowercase)
                .collect::<Vec<_>>();
            context.conflicts.retain(|conflict| {
                !conflict.entity.strip_prefix("files/").is_some_and(|file| {
                    directories
                        .iter()
                        .any(|directory| skill_file_in_directory(file, directory))
                })
            });
        }
        let value = context.choose(
            &path,
            None,
            "delete_edit",
            local.entities[&table].get(&key),
            remote.entities[&table].get(&key),
        );
        if let Some(value) = value {
            let source = if local.entities[&table].get(&key) == Some(&value) {
                local
            } else {
                remote
            };
            merged
                .entities
                .get_mut(&table)
                .unwrap()
                .insert(key.clone(), value.clone());
            merged.tombstones.remove(&path);
            if table == "providers" {
                for (endpoint_key, endpoint) in &source.entities["provider_endpoints"] {
                    if endpoint["app_type"] == value["app_type"]
                        && endpoint["provider_id"] == value["id"]
                    {
                        merged
                            .entities
                            .get_mut("provider_endpoints")
                            .unwrap()
                            .insert(endpoint_key.clone(), endpoint.clone());
                        merged
                            .tombstones
                            .remove(&entity_path("provider_endpoints", endpoint_key));
                    }
                }
            } else if table == "skills" {
                let directory = value["directory"]
                    .as_str()
                    .ok_or_else(|| error("Invalid Skill directory"))?;
                for (file, metadata) in &source.files {
                    if skill_file_in_directory(file, &directory.to_lowercase()) {
                        merged.files.insert(file.clone(), metadata.clone());
                        merged.tombstones.remove(&file_path(file));
                    }
                }
            }
        } else {
            let source = if !local.entities[&table].contains_key(&key) {
                local
            } else {
                remote
            };
            remove_new_profile_reference(merged, base, source, &table, &key)?;
        }
    }
    Ok(())
}

fn skill_file_in_directory(path: &str, folded_directory: &str) -> bool {
    path.to_lowercase()
        .strip_prefix(folded_directory)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

#[derive(Clone)]
struct SkillDirectoryBundle {
    owner: String,
    row: Value,
    files: BTreeMap<String, SkillFileMeta>,
}

fn skill_directory_bundle(
    document: &SyncDocument,
    directory: &str,
) -> Option<SkillDirectoryBundle> {
    let (owner, row) = document.entities["skills"].iter().find(|(_, row)| {
        row["directory"]
            .as_str()
            .is_some_and(|value| value.to_lowercase() == directory)
    })?;
    Some(SkillDirectoryBundle {
        owner: owner.clone(),
        row: row.clone(),
        files: document
            .files
            .iter()
            .filter(|(file, _)| skill_file_in_directory(file, directory))
            .map(|(file, meta)| (file.clone(), meta.clone()))
            .collect(),
    })
}

fn merge_skill_directory_owners(
    context: &mut MergeContext<'_>,
    merged: &mut SyncDocument,
    base: Option<&SyncDocument>,
    local: &SyncDocument,
    remote: &SyncDocument,
) -> Result<(), AppError> {
    let mut owners = BTreeMap::<String, Vec<String>>::new();
    for (key, row) in &merged.entities["skills"] {
        let directory = row["directory"]
            .as_str()
            .ok_or_else(|| error("Invalid Skill directory"))?;
        owners
            .entry(directory.to_lowercase())
            .or_default()
            .push(key.clone());
    }
    for (directory, owners) in owners.into_iter().filter(|(_, owners)| owners.len() > 1) {
        let local_bundle = skill_directory_bundle(local, &directory);
        let remote_bundle = skill_directory_bundle(remote, &directory);
        let owner_paths = owners
            .iter()
            .map(|owner| entity_path("skills", owner))
            .collect::<BTreeSet<_>>();
        let file_paths = base
            .into_iter()
            .chain([local, remote])
            .flat_map(|side| side.files.keys())
            .filter(|file| skill_file_in_directory(file, &directory))
            .cloned()
            .collect::<BTreeSet<_>>();
        context.conflicts.retain(|conflict| {
            !owner_paths.contains(&conflict.entity)
                && !file_paths
                    .iter()
                    .any(|file| conflict.entity == file_path(file))
        });
        let path = format!(
            "skills/directory/{}",
            &sha256_hex(directory.as_bytes())[..12]
        );
        let selected = context.choose(
            &path,
            Some("directory"),
            "identity_collision",
            local_bundle.as_ref(),
            remote_bundle.as_ref(),
        );
        let source = if selected.as_ref().is_some_and(|bundle| {
            local_bundle
                .as_ref()
                .is_some_and(|local| local.owner == bundle.owner)
        }) {
            local
        } else {
            remote
        };
        for owner in owners {
            merged.entities.get_mut("skills").unwrap().remove(&owner);
            merged.tombstones.insert(entity_path("skills", &owner));
            if selected.as_ref().is_none_or(|bundle| bundle.owner != owner) {
                remove_new_profile_reference(merged, base, source, "skills", &owner)?;
            }
        }
        let merged_files = merged
            .files
            .keys()
            .filter(|file| skill_file_in_directory(file, &directory))
            .cloned()
            .collect::<Vec<_>>();
        for file in merged_files {
            merged.files.remove(&file);
        }
        for file in file_paths {
            merged.tombstones.insert(file_path(&file));
        }
        if let Some(bundle) = selected {
            merged
                .tombstones
                .remove(&entity_path("skills", &bundle.owner));
            merged
                .entities
                .get_mut("skills")
                .unwrap()
                .insert(bundle.owner, bundle.row);
            for (file, metadata) in bundle.files {
                merged.tombstones.remove(&file_path(&file));
                merged.files.insert(file, metadata);
            }
        }
    }
    Ok(())
}

pub(crate) fn merge_documents(
    base: Option<&SyncDocument>,
    local: &SyncDocument,
    remote: &SyncDocument,
    resolution: Option<&ResolutionRequest>,
) -> Result<MergeResult, AppError> {
    validate_document(local)?;
    validate_document(remote)?;
    if let Some(base) = base {
        validate_document(base)?;
    }
    let token = sha256_hex(serialize(&(base, local, remote))?.as_bytes());
    let mut context = MergeContext {
        token: token.clone(),
        resolution,
        conflicts: Vec::new(),
    };
    let mut merged = SyncDocument {
        tombstones: remote
            .tombstones
            .union(&local.tombstones)
            .cloned()
            .chain(
                base.into_iter()
                    .flat_map(|base| base.tombstones.iter().cloned()),
            )
            .collect(),
        ..SyncDocument::default()
    };
    for spec in TABLES {
        let empty = BTreeMap::new();
        let base_rows = base
            .and_then(|base| base.entities.get(spec.name))
            .unwrap_or(&empty);
        let local_rows = &local.entities[spec.name];
        let remote_rows = &remote.entities[spec.name];
        let keys = base_rows
            .keys()
            .chain(local_rows.keys())
            .chain(remote_rows.keys())
            .collect::<BTreeSet<_>>();
        let mut rows = BTreeMap::new();
        for key in keys {
            let path = entity_path(spec.name, key);
            let value = if base.is_none() && merged.tombstones.contains(&path) {
                None
            } else {
                context.value(
                    &path,
                    base_rows.get(key),
                    local_rows.get(key),
                    remote_rows.get(key),
                )
            };
            if let Some(value) = value {
                merged.tombstones.remove(&path);
                rows.insert(key.clone(), value);
            } else if base_rows.contains_key(key) {
                merged.tombstones.insert(path);
            }
        }
        merged.entities.insert(spec.name.to_string(), rows);
    }
    let empty = BTreeMap::new();
    let base_files = base.map(|base| &base.files).unwrap_or(&empty);
    let paths = base_files
        .keys()
        .chain(local.files.keys())
        .chain(remote.files.keys())
        .collect::<BTreeSet<_>>();
    for path in paths {
        let tombstone = file_path(path);
        let (b, l, r) = (
            base_files.get(path),
            local.files.get(path),
            remote.files.get(path),
        );
        let value = if base.is_none() && merged.tombstones.contains(&tombstone) {
            None
        } else if l == r {
            l.cloned()
        } else if l == b {
            r.cloned()
        } else if r == b {
            l.cloned()
        } else {
            context.choose(
                &tombstone,
                None,
                if l.is_none() || r.is_none() {
                    "delete_edit"
                } else {
                    "edit_edit"
                },
                l,
                r,
            )
        };
        if let Some(value) = value {
            merged.tombstones.remove(&tombstone);
            merged.files.insert(path.clone(), value);
        } else if base_files.contains_key(path) {
            merged.tombstones.insert(tombstone);
        }
    }
    // A provider deletion also removes unchanged endpoint children.
    let orphaned = merged.entities["provider_endpoints"]
        .iter()
        .filter_map(|(key, row)| {
            let parent =
                serialize(&vec![row["app_type"].clone(), row["provider_id"].clone()]).ok()?;
            (!merged.entities["providers"].contains_key(&parent)).then_some((key.clone(), parent))
        })
        .collect::<Vec<_>>();
    for (key, parent) in orphaned {
        let b = base.and_then(|base| base.entities["provider_endpoints"].get(&key));
        let l = local.entities["provider_endpoints"].get(&key);
        let r = remote.entities["provider_endpoints"].get(&key);
        if l != b && l.is_some() || r != b && r.is_some() {
            let parent_path = entity_path("providers", &parent);
            if let Some(value) = context.choose(
                &parent_path,
                Some("endpoints"),
                "delete_edit",
                local.entities["providers"].get(&parent),
                remote.entities["providers"].get(&parent),
            ) {
                merged
                    .entities
                    .get_mut("providers")
                    .unwrap()
                    .insert(parent.clone(), value);
                merged.tombstones.remove(&parent_path);
                continue;
            }
        }
        merged
            .entities
            .get_mut("provider_endpoints")
            .unwrap()
            .remove(&key);
        merged
            .tombstones
            .insert(entity_path("provider_endpoints", &key));
    }
    for (key, row) in base.into_iter().flat_map(|base| &base.entities["skills"]) {
        if merged.entities["skills"].contains_key(key) {
            continue;
        }
        let Some(directory) = row["directory"].as_str() else {
            continue;
        };
        if merged.entities["skills"].values().any(|owner| {
            owner["directory"]
                .as_str()
                .is_some_and(|value| value.to_lowercase() == directory.to_lowercase())
        }) {
            continue;
        }
        let prefix = format!("{directory}/");
        let surviving = merged
            .files
            .keys()
            .filter(|path| path.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        if surviving.is_empty() {
            continue;
        }
        let path = entity_path("skills", key);
        if let Some(value) = context.choose(
            &path,
            Some("files"),
            "delete_edit",
            local.entities["skills"].get(key),
            remote.entities["skills"].get(key),
        ) {
            merged
                .entities
                .get_mut("skills")
                .unwrap()
                .insert(key.clone(), value);
            merged.tombstones.remove(&path);
        } else {
            for file in surviving {
                merged.files.remove(&file);
                merged.tombstones.insert(file_path(&file));
            }
        }
    }
    merge_profile_dependencies(&mut context, &mut merged, base, local, remote)?;
    merge_skill_directory_owners(&mut context, &mut merged, base, local, remote)?;
    if context.conflicts.is_empty() {
        validate_document(&merged)?;
    }
    Ok(MergeResult {
        document: merged,
        conflicts: context.conflicts,
        token,
    })
}

pub(crate) fn assemble_snapshot(
    document: SyncDocument,
    local: &SyncSnapshot,
    remote: &SyncSnapshot,
) -> Result<SyncSnapshot, AppError> {
    let local_files = read_files(&local.skills_zip)?;
    let remote_files = read_files(&remote.skills_zip)?;
    let mut files = BTreeMap::new();
    for (path, meta) in &document.files {
        let entry = local_files
            .get(path)
            .filter(|(actual, _)| actual == meta)
            .or_else(|| remote_files.get(path).filter(|(actual, _)| actual == meta))
            .ok_or_else(|| error("Merged Skills content is unavailable"))?;
        files.insert(path.clone(), entry.clone());
    }
    let snapshot = SyncSnapshot {
        document,
        skills_zip: write_files(files)?,
    };
    validate_snapshot(&snapshot)?;
    Ok(snapshot)
}

pub(crate) fn create_sync_state_table(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS webdav_sync_state (
        scope TEXT PRIMARY KEY, baseline TEXT, head TEXT,
        pending_id TEXT, captured TEXT, target TEXT, target_zip BLOB, phase TEXT,
        apply_before TEXT, apply_before_zip BLOB, apply_target TEXT, apply_target_zip BLOB,
        skills_transaction_path TEXT
    );",
    )?;
    if !Database::has_column(conn, "webdav_sync_state", "skills_transaction_path")? {
        conn.execute(
            "ALTER TABLE webdav_sync_state ADD COLUMN skills_transaction_path TEXT",
            [],
        )?;
    }
    Ok(())
}

fn projection_cleanup_from_connection(
    conn: &Connection,
) -> Result<Vec<ProjectionCleanup>, AppError> {
    let saved: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT phase,captured FROM webdav_sync_state WHERE scope=?1",
            [PROJECTION_CLEANUP_SCOPE],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match saved {
        None => Ok(Vec::new()),
        Some((Some(phase), Some(captured))) if phase == "projection_cleanup" => {
            deserialize(&captured)
        }
        _ => Err(error("Invalid projection cleanup journal")),
    }
}

fn enqueue_projection_cleanup(
    conn: &Connection,
    pending: impl IntoIterator<Item = ProjectionCleanup>,
) -> Result<(), AppError> {
    let mut entries = projection_cleanup_from_connection(conn)?
        .into_iter()
        .map(|entry| (entry.id.clone(), entry))
        .collect::<BTreeMap<_, _>>();
    for entry in pending {
        entries.insert(entry.id.clone(), entry);
    }
    if entries.is_empty() {
        conn.execute(
            "DELETE FROM webdav_sync_state WHERE scope=?1",
            [PROJECTION_CLEANUP_SCOPE],
        )?;
    } else {
        let entries = entries.into_values().collect::<Vec<_>>();
        conn.execute(
            "INSERT INTO webdav_sync_state(scope,phase,captured) VALUES(?1,'projection_cleanup',?2) ON CONFLICT(scope) DO UPDATE SET phase=excluded.phase,captured=excluded.captured",
            params![PROJECTION_CLEANUP_SCOPE, serialize(&entries)?],
        )?;
    }
    Ok(())
}

pub(crate) fn pending_projection_cleanup(
    db: &Database,
) -> Result<Vec<ProjectionCleanup>, AppError> {
    let conn = lock_conn!(db.conn);
    create_sync_state_table(&conn)?;
    projection_cleanup_from_connection(&conn)
}

pub(crate) fn acknowledge_projection_cleanup(db: &Database, id: &str) -> Result<(), AppError> {
    let mut conn = lock_conn!(db.conn);
    create_sync_state_table(&conn)?;
    let transaction = conn.transaction()?;
    let pending = projection_cleanup_from_connection(&transaction)?;
    transaction.execute(
        "DELETE FROM webdav_sync_state WHERE scope=?1",
        [PROJECTION_CLEANUP_SCOPE],
    )?;
    enqueue_projection_cleanup(
        &transaction,
        pending.into_iter().filter(|entry| entry.id != id),
    )?;
    transaction.commit()?;
    Ok(())
}

fn current_webdav_scope() -> Option<String> {
    let mut settings = crate::settings::get_webdav_sync_settings()?;
    settings.normalize();
    settings.validate().ok()?;
    super::webdav_sync_v3::scope_key(&settings).ok()
}

fn generated_omo_variant(id: &str) -> Option<&'static str> {
    let (variant, suffix) = if let Some(suffix) = id.strip_prefix("omo-slim-") {
        ("omo-slim", suffix)
    } else {
        ("omo", id.strip_prefix("omo-")?)
    };
    uuid::Uuid::parse_str(suffix).ok()?;
    Some(variant)
}

/// Called only while the provider save holds the database connection lock.
pub(crate) fn automatic_provider_import_is_deleted(
    conn: &Connection,
    app: &str,
    id: &str,
    category: Option<&str>,
) -> Result<bool, AppError> {
    let variant = (app == "opencode")
        .then(|| generated_omo_variant(id).filter(|variant| Some(*variant) == category))
        .flatten();
    let matches_id = |deleted_id: &str| {
        deleted_id == id
            || variant.is_some_and(|variant| generated_omo_variant(deleted_id) == Some(variant))
    };
    create_sync_state_table(conn)?;
    if projection_cleanup_from_connection(conn)?
        .iter()
        .any(|entry| {
            entry.kind == "provider"
                && entry.payload["app_type"].as_str() == Some(app)
                && entry.payload["object"]["id"]
                    .as_str()
                    .is_some_and(matches_id)
        })
    {
        return Ok(true);
    }
    let Some(scope) = current_webdav_scope() else {
        return Ok(false);
    };
    let key = row_key(&TABLES[0], &json!({"app_type": app, "id": id}))?;
    let identity = entity_path("providers", &key);
    let document_deletes_id = |document: &SyncDocument| {
        document.tombstones.contains(&identity)
            || variant.is_some()
                && document.tombstones.iter().any(|path| {
                    path.strip_prefix("providers/")
                        .and_then(|key| serde_json::from_str::<Vec<String>>(key).ok())
                        .is_some_and(|parts| {
                            parts.len() == 2 && parts[0] == app && matches_id(&parts[1])
                        })
                })
    };
    let state = load_state_from_connection(conn, &scope)?;
    Ok(state.baseline.as_ref().is_some_and(document_deletes_id)
        || state.pending.as_ref().is_some_and(|pending| {
            pending.remote_committed
                && (document_deletes_id(&pending.target.document)
                    || pending.captured.entities["providers"]
                        .iter()
                        .any(|(key, row)| {
                            row["app_type"].as_str() == Some(app)
                                && row["id"].as_str().is_some_and(matches_id)
                                && !pending.target.document.entities["providers"].contains_key(key)
                        }))
        }))
}

/// Native startup imports must not recreate identities already deleted by sync.
/// The caller holds the same database transaction that will save the imported row.
pub(crate) fn automatic_native_import_is_deleted(
    conn: &Connection,
    table: &str,
    app: Option<&str>,
    id: Option<&str>,
) -> Result<bool, AppError> {
    let kind = match table {
        "mcp_servers" => "mcp",
        "prompts" => "prompt",
        _ => return Err(error("Unsupported native import identity")),
    };
    let matches_row = |row: &Value| {
        app.is_none_or(|app| row["app_type"].as_str() == Some(app))
            && id.is_none_or(|id| row["id"].as_str() == Some(id))
    };
    create_sync_state_table(conn)?;
    if projection_cleanup_from_connection(conn)?
        .iter()
        .any(|entry| {
            entry.kind == kind
                && app.is_none_or(|app| entry.payload["app_type"].as_str() == Some(app))
                && id.is_none_or(|id| entry.payload["object"]["id"].as_str() == Some(id))
        })
    {
        return Ok(true);
    }
    let Some(scope) = current_webdav_scope() else {
        return Ok(false);
    };
    let document_deletes_identity = |document: &SyncDocument| {
        document.tombstones.iter().any(|path| {
            path.strip_prefix(&format!("{table}/"))
                .and_then(|key| serde_json::from_str::<Vec<String>>(key).ok())
                .is_some_and(|parts| match parts.as_slice() {
                    [deleted_id] if table == "mcp_servers" => id.is_none_or(|id| id == deleted_id),
                    [deleted_app, deleted_id] if table == "prompts" => {
                        app.is_none_or(|app| app == deleted_app)
                            && id.is_none_or(|id| id == deleted_id)
                    }
                    _ => false,
                })
        })
    };
    let state = load_state_from_connection(conn, &scope)?;
    Ok(state
        .baseline
        .as_ref()
        .is_some_and(document_deletes_identity)
        || state.pending.as_ref().is_some_and(|pending| {
            pending.remote_committed
                && (document_deletes_identity(&pending.target.document)
                    || pending.captured.entities[table].iter().any(|(key, row)| {
                        matches_row(row)
                            && !pending.target.document.entities[table].contains_key(key)
                    }))
        }))
}

fn cleanup_identities_from_connection(
    conn: &Connection,
) -> Result<BTreeMap<String, BTreeMap<String, Value>>, AppError> {
    let mut identities = BTreeMap::new();
    for spec in TABLES.iter().filter(|spec| {
        PROJECTION_CLEANUP_TABLES
            .iter()
            .any(|(table, _)| *table == spec.name)
    }) {
        // Full backups preserve SQLite values that the shared JSON model cannot
        // represent. Only deleted identities need their previous projection data.
        let mut statement =
            conn.prepare(&format!("SELECT {} FROM {}", spec.key.join(","), spec.name))?;
        let mut rows = statement.query([])?;
        let mut entities = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let mut object = serde_json::Map::new();
            for (index, column) in spec.key.iter().enumerate() {
                object.insert(column.to_string(), Value::String(row.get(index)?));
            }
            let value = Value::Object(object);
            entities.insert(row_key(spec, &value)?, value);
        }
        identities.insert(spec.name.to_string(), entities);
    }
    Ok(identities)
}

fn collect_projection_cleanup(
    conn: &Connection,
    current: &BTreeMap<String, BTreeMap<String, Value>>,
    target: &BTreeMap<String, BTreeMap<String, Value>>,
) -> Result<Vec<ProjectionCleanup>, AppError> {
    let mut pending = Vec::new();
    for &(table, kind) in PROJECTION_CLEANUP_TABLES {
        for (key, row) in &current[table] {
            if target[table].contains_key(key) {
                continue;
            }
            let id = row["id"]
                .as_str()
                .ok_or_else(|| error("Invalid cleanup object identity"))?;
            let payload = match table {
                "mcp_servers" => Database::mcp_server_from_connection(conn, id)?
                    .map(|object| json!({"object": object})),
                "skills" => {
                    if let Some(object) = Database::installed_skill_from_connection(conn, id)? {
                        let source_hash =
                            super::skill::SkillService::cleanup_source_hash(&object.directory)
                                .map_err(|error| AppError::Config(error.to_string()))?;
                        Some(json!({"object": object, "source_hash": source_hash}))
                    } else {
                        None
                    }
                }
                "providers" => {
                    let app = row["app_type"]
                        .as_str()
                        .ok_or_else(|| error("Invalid cleanup application"))?;
                    let was_current: bool = conn.query_row(
                        "SELECT is_current FROM providers WHERE id=?1 AND app_type=?2",
                        params![id, app],
                        |row| row.get(0),
                    )?;
                    Database::provider_from_connection(conn, app, id)?
                        .map(|object| json!({"object": object, "app_type": app, "was_current": was_current}))
                }
                "prompts" => {
                    let app = row["app_type"]
                        .as_str()
                        .ok_or_else(|| error("Invalid cleanup application"))?;
                    Database::prompt_from_connection(conn, app, id)?
                        .map(|object| json!({"object": object, "app_type": app}))
                }
                _ => unreachable!(),
            };
            if let Some(payload) = payload {
                let id = sha256_hex(serialize(&(kind, &payload))?.as_bytes());
                pending.push(ProjectionCleanup {
                    id,
                    kind: kind.to_string(),
                    payload,
                });
            }
        }
    }
    Ok(pending)
}

fn load_state_from_connection(conn: &Connection, scope: &str) -> Result<LocalSyncState, AppError> {
    let row = conn.query_row("SELECT baseline,head,pending_id,captured,target,target_zip,phase FROM webdav_sync_state WHERE scope=?1", [scope], |row| {
        Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, Option<String>>(3)?, row.get::<_, Option<String>>(4)?, row.get::<_, Option<Vec<u8>>>(5)?, row.get::<_, Option<String>>(6)?))
    }).optional()?;
    let Some((baseline, head, id, captured, target, zip, phase)) = row else {
        return Ok(LocalSyncState::default());
    };
    let baseline = baseline.and_then(|value| {
        let parsed = deserialize::<SyncDocument>(&value).and_then(|document| {
            validate_document(&document)?;
            Ok(document)
        });
        match parsed {
            Ok(document) => Some(document),
            Err(_) => {
                // A baseline is comparison history, never an instruction to replay.
                // Rejoin without it while keeping head's missing-remote protection.
                log::warn!("Invalid WebDAV baseline ignored; the next sync will rejoin");
                None
            }
        }
    });
    let pending = if let Some(id) = id {
        if !matches!(
            phase.as_deref(),
            Some("prepared" | "committed" | "applying")
        ) {
            return Err(error("Invalid WebDAV transaction phase"));
        }
        let pending = PendingTransaction {
            id,
            captured: deserialize(
                &captured.ok_or_else(|| error("Incomplete WebDAV transaction journal"))?,
            )?,
            target: SyncSnapshot {
                document: deserialize(
                    &target.ok_or_else(|| error("Incomplete WebDAV transaction target"))?,
                )?,
                skills_zip: zip.ok_or_else(|| error("Missing WebDAV transaction archive"))?,
            },
            remote_committed: matches!(phase.as_deref(), Some("committed" | "applying")),
        };
        // A damaged journal cannot be discarded as baseline history. Preserve it
        // and require recovery before another transaction can be prepared.
        validate_document(&pending.captured)?;
        validate_document(&pending.target.document)?;
        Some(pending)
    } else {
        None
    };
    Ok(LocalSyncState {
        baseline,
        head,
        pending,
    })
}

pub(crate) fn load_state(db: &Database, scope: &str) -> Result<LocalSyncState, AppError> {
    let conn = lock_conn!(db.conn);
    load_state_from_connection(&conn, scope)
}

pub(crate) fn prepare_transaction(
    db: &Database,
    scope: &str,
    id: &str,
    captured: &SyncDocument,
    target: &SyncSnapshot,
) -> Result<(), AppError> {
    validate_snapshot(target)?;
    let conn = lock_conn!(db.conn);
    if load_state_from_connection(&conn, scope)?.pending.is_some() {
        return Err(error(
            "Recover the unfinished WebDAV transaction before preparing another",
        ));
    }
    conn.execute("INSERT INTO webdav_sync_state(scope,pending_id,captured,target,target_zip,phase) VALUES(?1,?2,?3,?4,?5,'prepared') ON CONFLICT(scope) DO UPDATE SET pending_id=excluded.pending_id,captured=excluded.captured,target=excluded.target,target_zip=excluded.target_zip,phase=excluded.phase", params![scope,id,serialize(captured)?,serialize(&target.document)?,target.skills_zip])?;
    Ok(())
}

pub(crate) fn mark_remote_committed(db: &Database, scope: &str, id: &str) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    if conn.execute("UPDATE webdav_sync_state SET phase=CASE WHEN phase='applying' THEN phase ELSE 'committed' END WHERE scope=?1 AND pending_id=?2", params![scope,id])? != 1 { return Err(error("WebDAV transaction identity changed")); }
    Ok(())
}

pub(crate) fn discard_prepared(db: &Database, scope: &str, id: &str) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    let state = load_state_from_connection(&conn, scope)?;
    if state
        .pending
        .as_ref()
        .is_some_and(|pending| pending.id == id && pending.remote_committed)
    {
        return Err(error("Cannot discard a committed WebDAV transaction"));
    }
    conn.execute("UPDATE webdav_sync_state SET pending_id=NULL,captured=NULL,target=NULL,target_zip=NULL,phase=NULL,apply_before=NULL,apply_before_zip=NULL,apply_target=NULL,apply_target_zip=NULL,skills_transaction_path=NULL WHERE scope=?1 AND pending_id=?2", params![scope,id])?;
    Ok(())
}

pub(crate) fn clear_state(db: &Database, scope: &str) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    if load_state_from_connection(&conn, scope)?.pending.is_some() {
        return Ok(());
    }
    conn.execute("DELETE FROM webdav_sync_state WHERE scope=?1", [scope])?;
    Ok(())
}

fn sqlite_value(
    spec: &TableSpec,
    column: &str,
    value: &Value,
) -> Result<rusqlite::types::Value, AppError> {
    use rusqlite::types::Value as SqlValue;
    if spec.json.contains(&column) {
        return Ok(SqlValue::Text(serialize(value)?));
    }
    Ok(match value {
        Value::Null => SqlValue::Null,
        Value::String(value) => SqlValue::Text(value.clone()),
        Value::Number(value) if value.is_i64() => SqlValue::Integer(value.as_i64().unwrap()),
        Value::Number(value) => SqlValue::Real(
            value
                .as_f64()
                .ok_or_else(|| error("Invalid numeric configuration value"))?,
        ),
        Value::Bool(value) => SqlValue::Integer(i64::from(*value)),
        _ => return Err(error(format!("Invalid {}.{column} type", spec.name))),
    })
}

fn apply_entities(
    conn: &Connection,
    current: &SyncDocument,
    target: &SyncDocument,
) -> Result<(), AppError> {
    for spec in TABLES.iter().rev() {
        if spec.name == "proxy_config" {
            continue;
        }
        let predicate = spec
            .key
            .iter()
            .map(|column| format!("{column}=?"))
            .collect::<Vec<_>>()
            .join(" AND ");
        for (key, row) in &current.entities[spec.name] {
            if !target.entities[spec.name].contains_key(key) {
                let values = spec
                    .key
                    .iter()
                    .map(|column| sqlite_value(spec, column, &row[*column]))
                    .collect::<Result<Vec<_>, _>>()?;
                conn.execute(
                    &format!("DELETE FROM {} WHERE {predicate}", spec.name),
                    rusqlite::params_from_iter(values),
                )?;
            }
        }
    }
    for spec in TABLES {
        for (key, row) in &target.entities[spec.name] {
            if current.entities[spec.name].get(key) == Some(row) {
                continue;
            }
            let mut row = row.clone();
            if spec.name == "providers" {
                if let Some(local_meta) = current.entities[spec.name]
                    .get(key)
                    .and_then(|local| local.get("meta"))
                {
                    if let Some(meta) = row.get_mut("meta").and_then(Value::as_object_mut) {
                        for field in ["authBinding", "githubAccountId", "liveConfigManaged"] {
                            if let Some(value) = local_meta.get(field) {
                                meta.insert(field.to_string(), value.clone());
                            }
                        }
                    }
                }
                // The exported current view has account bindings removed. Read them from the live row.
                let local_meta: Option<String> = conn
                    .query_row(
                        "SELECT meta FROM providers WHERE id=?1 AND app_type=?2",
                        params![row["id"].as_str(), row["app_type"].as_str()],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(meta) = row.get_mut("meta").and_then(Value::as_object_mut) {
                    if let Some(local) = local_meta {
                        let local: Value = serde_json::from_str(&local)
                            .map_err(|_| error("Invalid device-local provider metadata"))?;
                        for field in ["authBinding", "githubAccountId", "liveConfigManaged"] {
                            if let Some(value) = local.get(field) {
                                meta.insert(field.to_string(), value.clone());
                            }
                        }
                    } else {
                        meta.insert("liveConfigManaged".to_string(), json!(false));
                    }
                }
            }
            if spec.name == "mcp_servers" {
                let local_config: Option<String> = conn
                    .query_row(
                        "SELECT server_config FROM mcp_servers WHERE id=?1",
                        [row["id"].as_str()],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(local) = local_config {
                    let local: Value = serde_json::from_str(&local)
                        .map_err(|_| error("Invalid device-local MCP configuration"))?;
                    if let (Some(cwd), Some(config)) = (
                        local.get("cwd"),
                        row.get_mut("server_config").and_then(Value::as_object_mut),
                    ) {
                        config.insert("cwd".to_string(), cwd.clone());
                    }
                }
            }
            let values = spec
                .columns
                .iter()
                .map(|column| sqlite_value(spec, column, &row[*column]))
                .collect::<Result<Vec<_>, _>>()?;
            let placeholders = std::iter::repeat_n("?", spec.columns.len())
                .collect::<Vec<_>>()
                .join(",");
            let updates = spec
                .columns
                .iter()
                .filter(|column| !spec.key.contains(column))
                .map(|column| format!("{column}=excluded.{column}"))
                .collect::<Vec<_>>()
                .join(",");
            // Endpoint identity is logical, while its SQLite id is machine-local.
            if spec.name == "provider_endpoints" {
                let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM provider_endpoints WHERE app_type=?1 AND provider_id=?2 AND url=?3)", params![row["app_type"].as_str(),row["provider_id"].as_str(),row["url"].as_str()], |row| row.get(0))?;
                if exists {
                    conn.execute("UPDATE provider_endpoints SET added_at=?1 WHERE app_type=?2 AND provider_id=?3 AND url=?4", params![row["added_at"].as_i64(),row["app_type"].as_str(),row["provider_id"].as_str(),row["url"].as_str()])?;
                    continue;
                }
                conn.execute(
                    &format!(
                        "INSERT INTO {}({}) VALUES({placeholders})",
                        spec.name,
                        spec.columns.join(",")
                    ),
                    rusqlite::params_from_iter(values),
                )?;
            } else {
                conn.execute(&format!("INSERT INTO {}({}) VALUES({placeholders}) ON CONFLICT({}) DO UPDATE SET {updates}",spec.name,spec.columns.join(","),spec.key.join(",")),rusqlite::params_from_iter(values))?;
                if spec.name == "prompts" && !current.entities[spec.name].contains_key(key) {
                    conn.execute(
                        "UPDATE prompts SET enabled=0 WHERE id=?1 AND app_type=?2",
                        params![row["id"].as_str(), row["app_type"].as_str()],
                    )?;
                }
            }
        }
    }
    let invalid: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
        [],
        |row| row.get(0),
    )?;
    if invalid {
        return Err(error("Merged configuration violates a foreign key"));
    }
    Ok(())
}

fn recover_missing_skills(conn: &Connection) -> Result<(), AppError> {
    let saved: Option<(Vec<u8>,String)> = conn.query_row("SELECT apply_before_zip,skills_transaction_path FROM webdav_sync_state WHERE phase='applying' AND skills_transaction_path IS NOT NULL LIMIT 1", [], |row| Ok((row.get(0)?,row.get(1)?))).optional()?;
    let Some((archive, transaction)) = saved else {
        return Ok(());
    };
    let ssot = skills_root();
    let transaction = std::path::PathBuf::from(transaction);
    if transaction.parent() != ssot.parent()
        || !transaction
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(".skills-restore-"))
    {
        return Err(error("Invalid Skills transaction recovery path"));
    }
    // Both trees remain only in the gap between the two renames. An intentionally empty live tree has no staged new tree.
    if transaction.join("previous").is_dir()
        && transaction.join("new").is_dir()
        && (!ssot.exists()
            || std::fs::read_dir(&ssot)
                .map_err(|e| AppError::io(&ssot, e))?
                .next()
                .is_none())
    {
        restore_skills_zip(&archive)?;
    }
    Ok(())
}

fn skills_root() -> std::path::PathBuf {
    match crate::settings::get_skill_storage_location() {
        super::skill::SkillStorageLocation::CcSwitch => {
            crate::config::get_app_config_dir().join("skills")
        }
        super::skill::SkillStorageLocation::Unified => {
            crate::config::get_home_dir().join(".agents").join("skills")
        }
    }
}

pub(crate) fn validate_skills_archive(raw: &[u8]) -> Result<(), AppError> {
    read_files(raw).map(|_| ())
}

pub(crate) fn capture_skills_archive() -> Result<Vec<u8>, AppError> {
    let temporary = tempfile::tempdir()
        .map_err(|e| error(format!("Create Skills snapshot directory failed: {e}")))?;
    let path = temporary.path().join("skills.zip");
    zip_complete_skills_ssot(&path)?;
    std::fs::read(&path).map_err(|e| AppError::io(&path, e))
}

pub(crate) fn begin_backup_restore(conn: &Connection, before: &[u8]) -> Result<(), AppError> {
    conn.execute("INSERT OR REPLACE INTO webdav_sync_state(scope,phase,apply_before_zip,skills_transaction_path) VALUES('__backup_restore__','restoring',?1,?2)",params![before,skills_root().to_string_lossy()])?;
    Ok(())
}

fn recover_restore_on_connection(conn: &Connection) -> Result<(), AppError> {
    let saved: Option<(Vec<u8>,String)> = conn.query_row("SELECT apply_before_zip,skills_transaction_path FROM webdav_sync_state WHERE scope='__backup_restore__' AND phase='restoring'",[],|row| Ok((row.get(0)?,row.get(1)?))).optional()?;
    if let Some((before, path)) = saved {
        if std::path::Path::new(&path) != skills_root() {
            return Err(error(
                "Skills storage location changed during interrupted backup restore",
            ));
        }
        validate_skills_archive(&before)?;
        restore_skills_zip(&before)?;
        conn.execute(
            "DELETE FROM webdav_sync_state WHERE scope='__backup_restore__'",
            [],
        )?;
    }
    Ok(())
}

pub(crate) fn recover_interrupted_restore(db: &Database) -> Result<(), AppError> {
    let pending = {
        let _skills = skill_state_write_guard();
        let conn = lock_conn!(db.conn);
        recover_restore_on_connection(&conn)?;
        recover_missing_skills(&conn)?;
        let mut statement=conn.prepare("SELECT scope,pending_id FROM webdav_sync_state WHERE phase IN ('committed','applying')")?;
        let pending = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        pending
    };
    for (scope, id) in pending {
        let result = apply_transaction(db, &scope, &id, None)?;
        if !result.conflicts.is_empty() {
            log::warn!("[WebDAV] Interrupted local application has unresolved changes");
        }
    }
    Ok(())
}

pub(crate) fn rollback_backup_restore(conn: &Connection, original: AppError) -> AppError {
    match recover_restore_on_connection(conn) {
        Ok(()) => original,
        Err(rollback) => error(format!(
            "Backup restore failed: {original}. Skills recovery remains pending: {rollback}"
        )),
    }
}

pub(crate) fn apply_transaction(
    db: &Database,
    scope: &str,
    id: &str,
    resolution: Option<&ResolutionRequest>,
) -> Result<MergeResult, AppError> {
    let _webdav_suppression = super::webdav_auto_sync::AutoSyncSuppressionGuard::new();
    let _s3_suppression = super::s3_auto_sync::AutoSyncSuppressionGuard::new();
    let _skills = skill_state_write_guard();
    let backup_guard = crate::database::backup::lock_backup_file_operations();
    let mut conn = lock_conn!(db.conn);
    let state = load_state_from_connection(&conn, scope)?;
    let Some(pending) = state.pending else {
        return Err(error("WebDAV transaction not found"));
    };
    if pending.id != id || !pending.remote_committed {
        return Err(error("WebDAV transaction has not committed remotely"));
    }
    recover_missing_skills(&conn)?;
    let saved_apply: Option<(String,String,Vec<u8>)> = conn.query_row("SELECT apply_before,apply_target,apply_target_zip FROM webdav_sync_state WHERE scope=?1 AND phase='applying'", [scope], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional()?;
    let (captured, desired) = if let Some((before, target, zip)) = saved_apply {
        (
            deserialize(&before)?,
            SyncSnapshot {
                document: deserialize(&target)?,
                skills_zip: zip,
            },
        )
    } else {
        (pending.captured, pending.target.clone())
    };
    let current = capture_with_connection(&conn)?;
    let result = merge_documents(
        Some(&captured),
        &current.document,
        &desired.document,
        resolution,
    )?;
    if !result.conflicts.is_empty() {
        preview::cache(&result, current, desired);
        return Ok(result);
    }
    let applied = assemble_snapshot(result.document.clone(), &current, &desired)?;
    let projection_cleanup = collect_projection_cleanup(
        &conn,
        &current.document.entities,
        &applied.document.entities,
    )?;
    let complete_skills = capture_skills_archive()?;
    let backup = Database::backup_database_file_from_conn(&backup_guard, &conn, &[])?;
    if let Some(path) = backup.as_ref() {
        crate::config::atomic_write_private(
            &crate::database::backup::skills_backup_path(path),
            &complete_skills,
        )?;
    }
    // This image survives process death between moving the old Skills tree and installing the new one.
    conn.execute("UPDATE webdav_sync_state SET phase='applying',apply_before=?1,apply_before_zip=?2,apply_target=?3,apply_target_zip=?4 WHERE scope=?5 AND pending_id=?6", params![serialize(&current.document)?,complete_skills,serialize(&applied.document)?,applied.skills_zip,scope,id])?;
    let skills_transaction = restore_skills_zip_journaled(&applied.skills_zip, |path| {
        conn.execute("UPDATE webdav_sync_state SET skills_transaction_path=?1 WHERE scope=?2 AND pending_id=?3", params![path.to_string_lossy(),scope,id])?;
        Ok(())
    })?;
    let apply_result = (|| {
        let transaction = conn.transaction()?;
        enqueue_projection_cleanup(&transaction, projection_cleanup)?;
        apply_entities(&transaction, &current.document, &applied.document)?;
        transaction.execute("UPDATE webdav_sync_state SET baseline=?1,head=?2,pending_id=NULL,captured=NULL,target=NULL,target_zip=NULL,phase=NULL,apply_before=NULL,apply_before_zip=NULL,apply_target=NULL,apply_target_zip=NULL,skills_transaction_path=NULL WHERE scope=?3 AND pending_id=?2", params![serialize(&pending.target.document)?,id,scope])?;
        transaction.commit()?;
        Ok::<_, AppError>(())
    })();
    if let Err(error) = apply_result {
        return Err(skills_transaction.rollback(error));
    }
    skills_transaction.commit();
    db.read_cache.invalidate_all();
    APPLICATION_GENERATION.fetch_add(1, Ordering::Release);
    Ok(result)
}

/// A user restore rejoins cautiously and never imports another device's pending work.
pub(crate) fn prepare_database_restore(
    current: &Connection,
    staging: &Connection,
) -> Result<(), AppError> {
    recover_restore_on_connection(current)?;
    recover_missing_skills(current)?;
    let cleanup = collect_projection_cleanup(
        current,
        &cleanup_identities_from_connection(current)?,
        &cleanup_identities_from_connection(staging)?,
    )?;
    let existing_cleanup = projection_cleanup_from_connection(current)?;
    staging.execute("DELETE FROM webdav_sync_state", [])?;
    let mut statement = current
        .prepare("SELECT scope,head FROM webdav_sync_state WHERE scope NOT IN ('__backup_restore__','__projection_cleanup__')")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        staging.execute(
            "INSERT INTO webdav_sync_state(scope,head) VALUES(?1,?2)",
            params![row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?],
        )?;
    }
    enqueue_projection_cleanup(staging, existing_cleanup.into_iter().chain(cleanup))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn document(names: &[&str]) -> SyncDocument {
        let mut document = SyncDocument::default();
        for spec in TABLES {
            document
                .entities
                .insert(spec.name.to_string(), BTreeMap::new());
        }
        for name in names {
            let row = json!({"id": name, "app_type": "claude", "name": name, "content": "content", "description": null, "created_at": null, "updated_at": null});
            let key = row_key(
                TABLES.iter().find(|table| table.name == "prompts").unwrap(),
                &row,
            )
            .unwrap();
            document
                .entities
                .get_mut("prompts")
                .unwrap()
                .insert(key, row);
        }
        document
    }

    #[test]
    fn independent_offline_additions_and_deletions_converge_in_either_order() {
        let base = document(&["共同", "旧甲", "旧乙"]);
        let a = document(&["共同", "旧乙", "甲新"]);
        let b = document(&["共同", "旧甲", "乙新"]);
        let expected = document(&["共同", "甲新", "乙新"]);
        for (first, second) in [(&a, &b), (&b, &a)] {
            let one = merge_documents(Some(&base), first, &base, None).unwrap();
            let two = merge_documents(Some(&base), second, &one.document, None).unwrap();
            assert!(two.conflicts.is_empty());
            assert_eq!(two.document.entities, expected.entities);
            let three = merge_documents(Some(&one.document), first, &two.document, None).unwrap();
            assert_eq!(three.document.entities, expected.entities);
        }
    }

    pub(super) fn prompt<'a>(document: &'a mut SyncDocument, name: &str) -> &'a mut Value {
        document
            .entities
            .get_mut("prompts")
            .unwrap()
            .values_mut()
            .find(|row| row["id"] == name)
            .unwrap()
    }

    #[test]
    fn independent_fields_merge_while_changed_content_remains_atomic() {
        let base = document(&["one"]);
        let mut local = base.clone();
        let mut remote = base.clone();
        prompt(&mut local, "one")["name"] = json!("renamed");
        prompt(&mut remote, "one")["content"] = json!("remote content");
        prompt(&mut local, "one")["updated_at"] = json!(10);
        prompt(&mut remote, "one")["updated_at"] = json!(20);
        let result = merge_documents(Some(&base), &local, &remote, None).unwrap();
        let merged = result.document.entities["prompts"].values().next().unwrap();
        assert!(result.conflicts.is_empty());
        assert_eq!(merged["name"], "renamed");
        assert_eq!(merged["content"], "remote content");
        assert_eq!(merged["updated_at"], 20);
        prompt(&mut local, "one")["content"] = json!("local content");
        let conflict = merge_documents(Some(&base), &local, &remote, None).unwrap();
        assert_eq!(conflict.conflicts.len(), 1);
        assert_eq!(conflict.conflicts[0].field.as_deref(), Some("content"));
        let serialized = serde_json::to_string(&conflict.conflicts).unwrap();
        assert!(!serialized.contains("local content"));
        assert!(!serialized.contains("remote content"));
    }

    #[test]
    fn delete_edit_requires_a_version_bound_explicit_choice() {
        let base = document(&["one"]);
        let local = document(&[]);
        let mut remote = base.clone();
        prompt(&mut remote, "one")["content"] = json!("edited");
        let first = merge_documents(Some(&base), &local, &remote, None).unwrap();
        assert_eq!(first.conflicts[0].kind, "local_deleted");
        let resolution = ResolutionRequest {
            token: first.token,
            choices: BTreeMap::from([(first.conflicts[0].id.clone(), "remote".to_string())]),
        };
        let resolved = merge_documents(Some(&base), &local, &remote, Some(&resolution)).unwrap();
        assert!(resolved.conflicts.is_empty());
        assert_eq!(
            resolved.document.entities["prompts"],
            remote.entities["prompts"]
        );
        prompt(&mut remote, "one")["content"] = json!("changed again");
        assert_eq!(
            merge_documents(Some(&base), &local, &remote, Some(&resolution))
                .unwrap()
                .conflicts
                .len(),
            1
        );
    }

    #[test]
    fn first_join_unions_entities_and_honors_persistent_deletions() {
        let base = document(&["deleted"]);
        let removed = merge_documents(Some(&base), &document(&[]), &base, None)
            .unwrap()
            .document;
        let joined = merge_documents(None, &document(&["deleted", "new"]), &removed, None).unwrap();
        assert!(joined.conflicts.is_empty());
        assert_eq!(
            joined.document.entities["prompts"],
            document(&["new"]).entities["prompts"]
        );
        let collision = merge_documents(
            None,
            &document(&["one"]),
            &{
                let mut other = document(&["one"]);
                prompt(&mut other, "one")["content"] = json!("different creation");
                other
            },
            None,
        )
        .unwrap();
        assert_eq!(collision.conflicts[0].kind, "identity_collision");
    }

    pub(super) fn snapshot(mut document: SyncDocument, entries: &[(&str, &[u8])]) -> SyncSnapshot {
        let files = entries
            .iter()
            .map(|(path, bytes)| {
                (
                    path.to_string(),
                    (
                        SkillFileMeta {
                            sha256: sha256_hex(bytes),
                            mode: 0o644,
                        },
                        bytes.to_vec(),
                    ),
                )
            })
            .collect::<SkillFiles>();
        document.files = files
            .iter()
            .map(|(path, (meta, _))| (path.clone(), meta.clone()))
            .collect();
        SyncSnapshot {
            document,
            skills_zip: write_files(files).unwrap(),
        }
    }

    fn add_test_entity(document: &mut SyncDocument, table: &str, row: Value) -> String {
        let spec = TABLES.iter().find(|spec| spec.name == table).unwrap();
        let key = row_key(spec, &row).unwrap();
        document
            .entities
            .get_mut(table)
            .unwrap()
            .insert(key.clone(), row);
        key
    }

    fn skill_row(id: &str, directory: &str) -> Value {
        json!({"id":id,"name":id,"description":null,"directory":directory,"repo_owner":null,"repo_name":null,"repo_branch":null,"readme_url":null,"repo_host":null})
    }

    #[test]
    fn different_skill_owners_require_one_choice_for_metadata_and_the_entire_directory() {
        let mut local = snapshot(
            document(&[]),
            &[("foo/SKILL.md", b"local"), ("foo/local.txt", b"A")],
        );
        let mut remote = snapshot(
            document(&[]),
            &[("foo/SKILL.md", b"remote"), ("foo/remote.txt", b"B")],
        );
        let local_owner = add_test_entity(
            &mut local.document,
            "skills",
            skill_row("repo-a/foo", "foo"),
        );
        let remote_owner = add_test_entity(
            &mut remote.document,
            "skills",
            skill_row("repo-b/foo", "foo"),
        );
        let conflict = merge_documents(None, &local.document, &remote.document, None).unwrap();
        assert_eq!(conflict.conflicts.len(), 1);
        assert_eq!(conflict.conflicts[0].field.as_deref(), Some("directory"));
        for (choice, expected, rejected) in [
            ("local", &local, &remote_owner),
            ("remote", &remote, &local_owner),
        ] {
            let resolution = ResolutionRequest {
                token: conflict.token.clone(),
                choices: BTreeMap::from([(conflict.conflicts[0].id.clone(), choice.to_string())]),
            };
            let merged =
                merge_documents(None, &local.document, &remote.document, Some(&resolution))
                    .unwrap();
            assert!(merged.conflicts.is_empty());
            assert_eq!(
                merged.document.entities["skills"],
                expected.document.entities["skills"]
            );
            assert_eq!(merged.document.files, expected.document.files);
            assert!(merged
                .document
                .tombstones
                .contains(&entity_path("skills", rejected)));
            let assembled = assemble_snapshot(merged.document, &local, &remote).unwrap();
            assert_eq!(
                read_files(&assembled.skills_zip).unwrap(),
                read_files(&expected.skills_zip).unwrap()
            );
        }
        let mut invalid = local.document.clone();
        add_test_entity(&mut invalid, "skills", skill_row("other", "FOO"));
        assert!(validate_document(&invalid).is_err());
    }

    #[test]
    fn new_profile_references_conflict_with_deletion_for_each_shared_object_kind() {
        for (table, section, list) in [
            ("providers", "providers", false),
            ("mcp_servers", "mcp", true),
            ("skills", "skills", true),
            ("prompts", "prompts", false),
        ] {
            let mut base = snapshot(
                document(&[]),
                if table == "skills" {
                    &[("one/SKILL.md", b"skill" as &[u8])][..]
                } else {
                    &[]
                },
            );
            let row = match table {
                "providers" => {
                    json!({"id":"p","app_type":"claude","name":"P","settings_config":{},"website_url":null,"category":null,"created_at":null,"sort_index":null,"notes":null,"icon":null,"icon_color":null,"meta":{}})
                }
                "mcp_servers" => {
                    json!({"id":"p","name":"P","server_config":{"command":"shared"},"description":null,"homepage":null,"docs":null,"tags":[]})
                }
                "skills" => skill_row("p", "one"),
                "prompts" => document(&["p"]).entities["prompts"]
                    .values()
                    .next()
                    .unwrap()
                    .clone(),
                _ => unreachable!(),
            };
            let object_key = add_test_entity(&mut base.document, table, row);
            let profile_key = add_test_entity(
                &mut base.document,
                "profiles",
                json!({"id":"q","name":"Q","payload":{},"sort_order":0,"created_at":0,"updated_at":0}),
            );
            let mut local = base.clone();
            local.document.entities.get_mut(table).unwrap().clear();
            if table == "skills" {
                local = snapshot(local.document, &[]);
            }
            let mut remote = base.clone();
            let payload = &mut remote
                .document
                .entities
                .get_mut("profiles")
                .unwrap()
                .get_mut(&profile_key)
                .unwrap()["payload"];
            payload[section] = json!({"claude": if list { json!(["p"]) } else { json!("p") }});
            let conflict = merge_documents(
                Some(&base.document),
                &local.document,
                &remote.document,
                None,
            )
            .unwrap();
            assert_eq!(conflict.conflicts.len(), 1, "{table}");
            for choice in ["local", "remote"] {
                let resolution = ResolutionRequest {
                    token: conflict.token.clone(),
                    choices: BTreeMap::from([(
                        conflict.conflicts[0].id.clone(),
                        choice.to_string(),
                    )]),
                };
                let merged = merge_documents(
                    Some(&base.document),
                    &local.document,
                    &remote.document,
                    Some(&resolution),
                )
                .unwrap();
                assert!(merged.conflicts.is_empty(), "{table}: {choice}");
                let references =
                    profile_references(&merged.document.entities["profiles"][&profile_key])
                        .unwrap();
                assert_eq!(
                    merged.document.entities[table].contains_key(&object_key),
                    choice == "remote",
                    "{table}"
                );
                assert_eq!(
                    references.contains(&(table.to_string(), object_key.clone())),
                    choice == "remote",
                    "{table}"
                );
                assemble_snapshot(merged.document, &local, &remote).unwrap();
            }
        }
    }

    #[test]
    fn historical_profile_dangling_references_keep_their_compatibility_semantics() {
        let mut base = document(&[]);
        add_test_entity(
            &mut base,
            "profiles",
            json!({"id":"q","name":"Q","payload":{"providers":{"claude":"gone"},"mcp":{"claude":["gone"]},"skills":{"claude":["gone"]},"prompts":{"claude":"gone"}},"sort_order":0,"created_at":0,"updated_at":0}),
        );
        let result = merge_documents(Some(&base), &base, &base, None).unwrap();
        assert!(result.conflicts.is_empty());
        assert_eq!(result.document, base);
    }

    #[test]
    fn skills_merge_independent_files_and_reject_unavailable_or_unsafe_content() {
        let base = snapshot(document(&[]), &[("one/SKILL.md", b"base")]);
        let local = snapshot(
            document(&[]),
            &[("one/SKILL.md", b"base"), ("one/a.txt", b"A")],
        );
        let remote = snapshot(
            document(&[]),
            &[("one/SKILL.md", b"base"), ("one/b.txt", b"B")],
        );
        let merged = merge_documents(
            Some(&base.document),
            &local.document,
            &remote.document,
            None,
        )
        .unwrap();
        let result = assemble_snapshot(merged.document, &local, &remote).unwrap();
        assert_eq!(
            read_files(&result.skills_zip)
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["one/SKILL.md", "one/a.txt", "one/b.txt"]
        );
        let mut tampered = result.clone();
        tampered.document.files.get_mut("one/a.txt").unwrap().sha256 = "0".repeat(64);
        assert!(validate_snapshot(&tampered).is_err());
        for path in [
            "../outside",
            "/absolute",
            "C:/drive",
            "one\\windows",
            "one/CON.txt",
            "one/..",
        ][..]
            .iter()
        {
            assert!(validate_relative_path(path).is_err(), "{path}");
        }
        let duplicate = snapshot(document(&[]), &[("one/A.txt", b"A"), ("one/a.txt", b"B")]);
        assert!(validate_snapshot(&duplicate).is_err());
    }

    #[test]
    fn shared_document_rejects_runtime_fields_and_unknown_schema() {
        let mut invalid = document(&["one"]);
        prompt(&mut invalid, "one")["enabled"] = json!(true);
        assert!(merge_documents(None, &invalid, &document(&[]), None).is_err());
        let mut unknown = document(&[]);
        unknown.schema_version = 2;
        assert!(merge_documents(None, &unknown, &document(&[]), None).is_err());
    }

    fn isolated_home() -> (tempfile::TempDir, crate::test_support::EnvVars) {
        let home = tempfile::tempdir().unwrap();
        let env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", home.path());
        std::fs::create_dir_all(home.path().join(".cc-switch")).unwrap();
        std::fs::write(home.path().join(".cc-switch/cc-switch.db"), b"").unwrap();
        (home, env)
    }

    fn seed_prompt(db: &Database, id: &str, content: &str) {
        db.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO prompts(id,app_type,name,content) VALUES(?1,'claude',?1,?2)",
                params![id, content],
            )
            .unwrap();
    }

    fn automatic_import_settings() -> crate::settings::WebDavSyncSettings {
        let settings = crate::settings::WebDavSyncSettings {
            enabled: true,
            base_url: "https://example.invalid".to_string(),
            username: "test".to_string(),
            ..Default::default()
        };
        crate::settings::set_webdav_sync_settings(Some(settings.clone())).unwrap();
        settings
    }

    #[test]
    #[serial_test::serial]
    fn startup_native_imports_respect_deleted_mcp_and_prompt_after_cleanup_ack() {
        use crate::app_config::{AppType, McpApps, McpServer};
        use crate::services::{mcp::McpService, prompt::PromptService};
        let _home = crate::test_support::TestHome::new();
        let settings = automatic_import_settings();
        let scope = super::super::webdav_sync_v3::scope_key(&settings).unwrap();
        let db = std::sync::Arc::new(Database::memory().unwrap());
        let state = crate::store::AppState::new(db.clone());
        db.save_mcp_server(&McpServer {
            id: "native".into(),
            name: "Native".into(),
            server: json!({"command": "echo"}),
            apps: McpApps {
                claude: true,
                ..Default::default()
            },
            description: None,
            homepage: None,
            docs: None,
            tags: vec![],
        })
        .unwrap();
        seed_prompt(&db, "deleted-template", "old prompt");
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE prompts SET enabled=0 WHERE id='deleted-template' AND app_type='claude'",
                [],
            )
            .unwrap();
        assert!(!db.get_prompts(&AppType::Claude).unwrap()["deleted-template"].enabled);
        let before = capture_local(&db).unwrap();
        let mut target = before.clone();
        for table in ["mcp_servers", "prompts"] {
            let keys = target.document.entities.get_mut(table).unwrap();
            for key in keys.keys() {
                target.document.tombstones.insert(entity_path(table, key));
            }
            keys.clear();
        }
        crate::config::write_text_file(
            &crate::codex_config::get_codex_config_path(),
            "[mcp_servers.native]\ncommand = \"echo\"\n",
        )
        .unwrap();
        let prompt_path = crate::prompt_files::prompt_file_path(&AppType::Claude).unwrap();
        crate::config::write_text_file(&prompt_path, "unmanaged residual").unwrap();
        prepare_transaction(&db, &scope, "delete", &before.document, &target).unwrap();
        mark_remote_committed(&db, &scope, "delete").unwrap();
        apply_transaction(&db, &scope, "delete", None).unwrap();
        assert!(super::super::sync_projection::recover_before_startup_imports(&state));
        assert!(pending_projection_cleanup(&db).unwrap().is_empty());

        assert_eq!(
            McpService::import_from_app_on_startup(&state, &AppType::Codex).unwrap(),
            0
        );
        assert!(db.get_all_mcp_servers().unwrap().is_empty());
        assert_eq!(
            PromptService::import_from_file_on_first_launch(&state, AppType::Claude).unwrap(),
            0
        );
        assert!(db.get_prompts(&AppType::Claude).unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(&prompt_path).unwrap(),
            "unmanaged residual"
        );

        assert_eq!(
            McpService::import_from_app(&state, &AppType::Codex).unwrap(),
            1
        );
        assert!(db.get_all_mcp_servers().unwrap()["native"].apps.codex);
        let explicit = PromptService::import_from_file(&state, AppType::Claude).unwrap();
        assert_eq!(
            db.get_prompts(&AppType::Claude).unwrap()[&explicit].content,
            "unmanaged residual"
        );
    }

    #[test]
    #[serial_test::serial]
    fn native_bootstrap_uses_current_scope_and_unconsumed_real_deletions() {
        use crate::app_config::{AppType, McpApps, McpServer};
        let _home = crate::test_support::TestHome::new();
        let mut settings = automatic_import_settings();
        let scope = super::super::webdav_sync_v3::scope_key(&settings).unwrap();
        let db = Database::memory().unwrap();
        let server = McpServer {
            id: "native".into(),
            name: "Native".into(),
            server: json!({"command": "echo"}),
            apps: McpApps::default(),
            description: None,
            homepage: None,
            docs: None,
            tags: vec![],
        };
        let template = crate::prompt::Prompt {
            id: "deleted-template".into(),
            name: "Template".into(),
            content: "body".into(),
            description: None,
            enabled: false,
            created_at: None,
            updated_at: None,
        };
        db.save_mcp_server(&server).unwrap();
        db.save_prompt(&AppType::Claude, &template).unwrap();
        let before = capture_local(&db).unwrap();
        let mut target = before.clone();
        target
            .document
            .entities
            .get_mut("mcp_servers")
            .unwrap()
            .clear();
        target.document.entities.get_mut("prompts").unwrap().clear();
        prepare_transaction(&db, &scope, "delete", &before.document, &target).unwrap();
        mark_remote_committed(&db, &scope, "delete").unwrap();
        db.delete_mcp_server("native").unwrap();
        db.delete_prompt(&AppType::Claude, "deleted-template")
            .unwrap();
        let mut generated = template.clone();
        generated.id = "new-timestamp".into();
        assert!(!db
            .save_mcp_server_from_automatic_import(&AppType::Codex, &server)
            .unwrap());
        assert!(!db
            .save_prompt_from_first_launch(&AppType::Claude, &generated)
            .unwrap());
        assert!(db
            .save_prompt_from_first_launch(&AppType::Gemini, &generated)
            .unwrap());

        settings.profile = "other".into();
        crate::settings::set_webdav_sync_settings(Some(settings)).unwrap();
        assert!(db
            .save_mcp_server_from_automatic_import(&AppType::Codex, &server)
            .unwrap());
        assert!(db
            .save_prompt_from_first_launch(&AppType::Claude, &generated)
            .unwrap());
        db.delete_mcp_server("native").unwrap();
        db.delete_prompt(&AppType::Claude, &generated.id).unwrap();
        enqueue_projection_cleanup(
            &db.conn.lock().unwrap(),
            [
                ProjectionCleanup {
                    id: "mcp-delete".into(),
                    kind: "mcp".into(),
                    payload: json!({"object": server}),
                },
                ProjectionCleanup {
                    id: "prompt-delete".into(),
                    kind: "prompt".into(),
                    payload: json!({"object": template, "app_type": "claude"}),
                },
            ],
        )
        .unwrap();
        crate::settings::set_webdav_sync_settings(None).unwrap();
        assert!(!db
            .save_mcp_server_from_automatic_import(&AppType::Codex, &server)
            .unwrap());
        assert!(!db
            .save_prompt_from_first_launch(&AppType::Claude, &generated)
            .unwrap());
        for entry in pending_projection_cleanup(&db).unwrap() {
            acknowledge_projection_cleanup(&db, &entry.id).unwrap();
        }
        assert!(db
            .save_mcp_server_from_automatic_import(&AppType::Codex, &server)
            .unwrap());
        assert!(db
            .save_prompt_from_first_launch(&AppType::Claude, &generated)
            .unwrap());
        assert!(!db
            .save_prompt_from_first_launch(&AppType::Claude, &generated)
            .unwrap());
        let mut current = server.clone();
        current.name = "Explicitly recreated".into();
        current.apps.claude = true;
        db.save_mcp_server(&current).unwrap();
        assert!(!db
            .save_mcp_server_from_automatic_import(&AppType::Gemini, &server)
            .unwrap());
        let saved = db
            .get_all_mcp_servers()
            .unwrap()
            .shift_remove("native")
            .unwrap();
        assert_eq!(saved.name, "Explicitly recreated");
        assert!(saved.apps.claude && saved.apps.gemini);
    }

    #[test]
    #[serial_test::serial]
    fn queued_native_bootstrap_rechecks_deletion_in_its_save_transaction() {
        use crate::app_config::{AppType, McpApps, McpServer};
        let _home = crate::test_support::TestHome::new();
        let settings = automatic_import_settings();
        let scope = super::super::webdav_sync_v3::scope_key(&settings).unwrap();
        let db = std::sync::Arc::new(Database::memory().unwrap());
        let mut deleted = document(&[]);
        deleted
            .tombstones
            .insert(entity_path("mcp_servers", &serialize(&["native"]).unwrap()));
        deleted.tombstones.insert(entity_path(
            "prompts",
            &serialize(&["claude", "old-id"]).unwrap(),
        ));
        let mut conn = db.conn.lock().unwrap();
        let (started, waiting) = std::sync::mpsc::channel();
        let writer_db = db.clone();
        let writer = std::thread::spawn(move || {
            started.send(()).unwrap();
            let mcp = writer_db
                .save_mcp_server_from_automatic_import(
                    &AppType::Codex,
                    &McpServer {
                        id: "native".into(),
                        name: "Native".into(),
                        server: json!({"command": "echo"}),
                        apps: McpApps::default(),
                        description: None,
                        homepage: None,
                        docs: None,
                        tags: vec![],
                    },
                )
                .unwrap();
            let prompt = writer_db
                .save_prompt_from_first_launch(
                    &AppType::Claude,
                    &crate::prompt::Prompt {
                        id: "new-timestamp".into(),
                        name: "Template".into(),
                        content: "body".into(),
                        description: None,
                        enabled: true,
                        created_at: None,
                        updated_at: None,
                    },
                )
                .unwrap();
            (mcp, prompt)
        });
        waiting.recv().unwrap();
        let transaction = conn.transaction().unwrap();
        transaction
            .execute(
                "INSERT INTO webdav_sync_state(scope,baseline,head) VALUES(?1,?2,'delete')",
                params![scope, serialize(&deleted).unwrap()],
            )
            .unwrap();
        transaction.commit().unwrap();
        drop(conn);
        assert_eq!(writer.join().unwrap(), (false, false));
        assert!(db.get_all_mcp_servers().unwrap().is_empty());
        assert!(db.get_prompts(&AppType::Claude).unwrap().is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn automatic_provider_import_keeps_deleted_identity_after_cleanup_ack() {
        let _home = crate::test_support::TestHome::new();
        let mut settings = automatic_import_settings();
        let scope = super::super::webdav_sync_v3::scope_key(&settings).unwrap();
        let db = Database::memory().unwrap();
        let app = crate::app_config::AppType::Pi;
        let mut provider = crate::provider::Provider::with_id(
            "native".to_string(),
            "Native".to_string(),
            json!({}),
            None,
        );
        db.save_provider(&app, &provider).unwrap();
        let before = capture_local(&db).unwrap();
        let key = row_key(&TABLES[0], &json!({"app_type": "pi", "id": "native"})).unwrap();
        let mut target = before.clone();
        target
            .document
            .entities
            .get_mut("providers")
            .unwrap()
            .remove(&key);
        target
            .document
            .tombstones
            .insert(entity_path("providers", &key));
        prepare_transaction(&db, &scope, "delete", &before.document, &target).unwrap();
        mark_remote_committed(&db, &scope, "delete").unwrap();
        apply_transaction(&db, &scope, "delete", None).unwrap();
        for entry in pending_projection_cleanup(&db).unwrap() {
            acknowledge_projection_cleanup(&db, &entry.id).unwrap();
        }
        assert!(pending_projection_cleanup(&db).unwrap().is_empty());
        assert!(!db
            .save_provider_from_automatic_import(&app, &provider)
            .unwrap());
        assert!(!db.provider_exists("native", &app).unwrap());
        assert!(db
            .save_provider_from_automatic_import(&crate::app_config::AppType::Omp, &provider)
            .unwrap());

        settings.profile = "other".to_string();
        crate::settings::set_webdav_sync_settings(Some(settings.clone())).unwrap();
        assert!(db
            .save_provider_from_automatic_import(&app, &provider)
            .unwrap());
        db.delete_provider(&app, "native").unwrap();
        settings.profile = "default".to_string();
        crate::settings::set_webdav_sync_settings(Some(settings)).unwrap();
        assert!(!db
            .save_provider_from_automatic_import(&app, &provider)
            .unwrap());
        db.save_provider(&app, &provider).unwrap();
        provider.name = "Explicitly recreated and refreshed".to_string();
        assert!(db
            .save_provider_from_automatic_import(&app, &provider)
            .unwrap());
        assert_eq!(
            db.get_all_providers(&app).unwrap()["native"].name,
            provider.name
        );
    }

    #[test]
    #[serial_test::serial]
    fn automatic_provider_import_respects_global_unconsumed_cleanup() {
        let _home = crate::test_support::TestHome::new();
        let mut settings = automatic_import_settings();
        let scope = super::super::webdav_sync_v3::scope_key(&settings).unwrap();
        let db = Database::memory().unwrap();
        let app = crate::app_config::AppType::Pi;
        let provider = crate::provider::Provider::with_id(
            "native".to_string(),
            "Native".to_string(),
            json!({}),
            None,
        );
        db.save_provider(&app, &provider).unwrap();
        let before = capture_local(&db).unwrap();
        let mut target = before.clone();
        target
            .document
            .entities
            .get_mut("providers")
            .unwrap()
            .clear();
        prepare_transaction(&db, &scope, "delete", &before.document, &target).unwrap();
        mark_remote_committed(&db, &scope, "delete").unwrap();
        apply_transaction(&db, &scope, "delete", None).unwrap();
        assert!(load_state(&db, &scope)
            .unwrap()
            .baseline
            .unwrap()
            .tombstones
            .is_empty());
        settings.profile = "other".to_string();
        crate::settings::set_webdav_sync_settings(Some(settings)).unwrap();
        assert!(!db
            .save_provider_from_automatic_import(&app, &provider)
            .unwrap());
        crate::settings::set_webdav_sync_settings(None).unwrap();
        assert!(!db
            .save_provider_from_automatic_import(&app, &provider)
            .unwrap());
        for entry in pending_projection_cleanup(&db).unwrap() {
            acknowledge_projection_cleanup(&db, &entry.id).unwrap();
        }
        assert!(db
            .save_provider_from_automatic_import(&app, &provider)
            .unwrap());
    }

    #[test]
    #[serial_test::serial]
    fn automatic_omo_import_suppresses_generated_ids_only_within_the_deleted_variant() {
        let _home = crate::test_support::TestHome::new();
        let settings = automatic_import_settings();
        let scope = super::super::webdav_sync_v3::scope_key(&settings).unwrap();
        let db = Database::memory().unwrap();
        let app = crate::app_config::AppType::OpenCode;
        let deleted_id = format!("omo-{}", uuid::Uuid::new_v4());
        let mut deleted = capture_local(&db).unwrap().document;
        let key = row_key(
            &TABLES[0],
            &json!({"app_type": "opencode", "id": deleted_id}),
        )
        .unwrap();
        deleted.tombstones.insert(entity_path("providers", &key));
        db.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO webdav_sync_state(scope,baseline,head) VALUES(?1,?2,'delete')",
                params![scope, serialize(&deleted).unwrap()],
            )
            .unwrap();
        let mut standard = crate::provider::Provider::with_id(
            format!("omo-{}", uuid::Uuid::new_v4()),
            "Standard".to_string(),
            json!({}),
            None,
        );
        standard.category = Some("omo".to_string());
        assert!(!db
            .save_provider_from_automatic_import(&app, &standard)
            .unwrap());
        let mut slim = standard.clone();
        slim.id = format!("omo-slim-{}", uuid::Uuid::new_v4());
        slim.category = Some("omo-slim".to_string());
        assert!(db.save_provider_from_automatic_import(&app, &slim).unwrap());
        let mut custom = standard.clone();
        custom.id = "omo-user-key".to_string();
        assert!(db
            .save_provider_from_automatic_import(&app, &custom)
            .unwrap());
        standard.category = None;
        assert!(db
            .save_provider_from_automatic_import(&app, &standard)
            .unwrap());
        db.delete_provider(&app, &standard.id).unwrap();
        standard.category = Some("omo".to_string());
        assert!(!db
            .save_provider_from_automatic_import(&app, &standard)
            .unwrap());
        db.save_provider(&app, &standard).unwrap();
        assert!(db
            .save_provider_from_automatic_import(&app, &standard)
            .unwrap());

        clear_state(&db, &scope).unwrap();
        let mut old_slim = slim.clone();
        db.delete_provider(&app, &slim.id).unwrap();
        old_slim.id = format!("omo-slim-{}", uuid::Uuid::new_v4());
        enqueue_projection_cleanup(
            &db.conn.lock().unwrap(),
            [ProjectionCleanup {
                id: "deleted-slim".to_string(),
                kind: "provider".to_string(),
                payload: json!({"object": old_slim, "app_type": "opencode", "was_current": false}),
            }],
        )
        .unwrap();
        assert!(!db.save_provider_from_automatic_import(&app, &slim).unwrap());
        standard.id = format!("omo-{}", uuid::Uuid::new_v4());
        assert!(db
            .save_provider_from_automatic_import(&app, &standard)
            .unwrap());
        assert_eq!(generated_omo_variant("omo-user-key"), None);
        assert_eq!(generated_omo_variant("omo-slim-user-key"), None);
    }

    #[test]
    #[serial_test::serial]
    fn queued_automatic_provider_import_rechecks_deletion_under_the_database_lock() {
        let _home = crate::test_support::TestHome::new();
        let settings = automatic_import_settings();
        let scope = super::super::webdav_sync_v3::scope_key(&settings).unwrap();
        let db = std::sync::Arc::new(Database::memory().unwrap());
        let app = crate::app_config::AppType::Pi;
        let provider = crate::provider::Provider::with_id(
            "native".to_string(),
            "Native".to_string(),
            json!({}),
            None,
        );
        db.save_provider(&app, &provider).unwrap();
        let mut deleted = capture_local(&db).unwrap().document;
        let key = row_key(&TABLES[0], &json!({"app_type": "pi", "id": "native"})).unwrap();
        deleted.entities.get_mut("providers").unwrap().remove(&key);
        deleted.tombstones.insert(entity_path("providers", &key));
        let mut conn = db.conn.lock().unwrap();
        let (started, waiting) = std::sync::mpsc::channel();
        let writer_db = db.clone();
        let writer = std::thread::spawn(move || {
            started.send(()).unwrap();
            writer_db
                .save_provider_from_automatic_import(&app, &provider)
                .unwrap()
        });
        waiting.recv().unwrap();
        let transaction = conn.transaction().unwrap();
        transaction
            .execute(
                "DELETE FROM providers WHERE app_type='pi' AND id='native'",
                [],
            )
            .unwrap();
        transaction
            .execute(
                "INSERT INTO webdav_sync_state(scope,baseline,head) VALUES(?1,?2,'delete')",
                params![scope, serialize(&deleted).unwrap()],
            )
            .unwrap();
        transaction.commit().unwrap();
        drop(conn);
        assert!(!writer.join().unwrap());
        assert!(!db
            .provider_exists("native", &crate::app_config::AppType::Pi)
            .unwrap());
    }

    #[test]
    #[serial_test::serial]
    fn deleted_projection_objects_are_journaled_atomically_with_local_ownership() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute("INSERT INTO mcp_servers(id,name,server_config,enabled_claude) VALUES('m','M','{\"command\":\"old\"}',1)", []).unwrap();
            conn.execute("INSERT INTO skills(id,name,directory,installed_at,enabled_claude) VALUES('s','S','one',1,1)", []).unwrap();
            conn.execute("INSERT INTO providers(id,app_type,name,settings_config,meta,is_current) VALUES('p','claude','P','{}','{\"liveConfigManaged\":true}',1)", []).unwrap();
        }
        seed_prompt(&db, "q", "native prompt");
        let root = super::super::skill::SkillService::get_ssot_dir().unwrap();
        std::fs::create_dir_all(root.join("one")).unwrap();
        std::fs::write(root.join("one/SKILL.md"), b"old skill").unwrap();
        let before = capture_local(&db).unwrap();
        let mut target = before.document.clone();
        for table in ["mcp_servers", "skills", "providers", "prompts"] {
            target.entities.get_mut(table).unwrap().clear();
        }
        let target = snapshot(target, &[]);
        prepare_transaction(&db, "scope", "delete", &before.document, &target).unwrap();
        mark_remote_committed(&db, "scope", "delete").unwrap();
        apply_transaction(&db, "scope", "delete", None).unwrap();
        let pending = pending_projection_cleanup(&db).unwrap();
        assert_eq!(pending.len(), 4);
        let task = |kind: &str| pending.iter().find(|entry| entry.kind == kind).unwrap();
        assert_eq!(task("mcp").payload["object"]["apps"]["claude"], true);
        assert_eq!(task("skill").payload["object"]["apps"]["claude"], true);
        assert!(task("skill").payload["source_hash"].is_string());
        assert_eq!(task("provider").payload["was_current"], true);
        assert_eq!(
            task("provider").payload["object"]["meta"]["liveConfigManaged"],
            true
        );
        assert_eq!(task("prompt").payload["object"]["content"], "native prompt");
        recover_interrupted_restore(&db).unwrap();
        assert_eq!(pending_projection_cleanup(&db).unwrap().len(), 4);
        acknowledge_projection_cleanup(&db, &pending[0].id).unwrap();
        acknowledge_projection_cleanup(&db, &pending[0].id).unwrap();
        assert_eq!(pending_projection_cleanup(&db).unwrap().len(), 3);
        for entry in pending {
            acknowledge_projection_cleanup(&db, &entry.id).unwrap();
        }
        assert!(pending_projection_cleanup(&db).unwrap().is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn failed_database_deletion_does_not_publish_projection_cleanup() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        seed_prompt(&db, "q", "keep");
        let before = capture_local(&db).unwrap();
        let mut target = before.clone();
        target.document.entities.get_mut("prompts").unwrap().clear();
        prepare_transaction(&db, "scope", "delete", &before.document, &target).unwrap();
        mark_remote_committed(&db, "scope", "delete").unwrap();
        db.conn.lock().unwrap().execute_batch("CREATE TRIGGER fail_delete BEFORE DELETE ON prompts BEGIN SELECT RAISE(ABORT,'injected deletion failure'); END;").unwrap();
        assert!(apply_transaction(&db, "scope", "delete", None).is_err());
        assert!(pending_projection_cleanup(&db).unwrap().is_empty());
        assert_eq!(
            db.get_prompts(&crate::app_config::AppType::Claude)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    #[serial_test::serial]
    fn restore_queues_current_deletions_and_keeps_only_current_pending_cleanup() {
        let (_home, _env) = isolated_home();
        let current = Database::memory().unwrap();
        let restored = Database::memory().unwrap();
        seed_prompt(&current, "q", "removed by restore");
        let task = |id: &str| ProjectionCleanup {
            id: id.to_string(),
            kind: "mcp".to_string(),
            payload: json!({"object": {"id": id}}),
        };
        {
            let current_conn = current.conn.lock().unwrap();
            let restored_conn = restored.conn.lock().unwrap();
            enqueue_projection_cleanup(&current_conn, [task("current-pending")]).unwrap();
            enqueue_projection_cleanup(&restored_conn, [task("backup-pending")]).unwrap();
            prepare_database_restore(&current_conn, &restored_conn).unwrap();
        }
        let pending = pending_projection_cleanup(&restored).unwrap();
        assert_eq!(pending.len(), 2);
        assert!(pending.iter().any(|entry| entry.id == "current-pending"));
        assert!(pending
            .iter()
            .any(|entry| entry.kind == "prompt" && entry.payload["object"]["id"] == "q"));
        assert!(!pending.iter().any(|entry| entry.id == "backup-pending"));
    }

    #[test]
    #[serial_test::serial]
    fn remote_new_providers_start_without_local_live_ownership() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        let before = capture_local(&db).unwrap();
        let mut target = before.clone();
        for app in ["opencode", "openclaw", "hermes"] {
            let row = json!({"id":"new","app_type":app,"name":"Remote provider","settings_config":{},"website_url":null,"category":null,"created_at":null,"sort_index":null,"notes":null,"icon":null,"icon_color":null,"meta":{}});
            target
                .document
                .entities
                .get_mut("providers")
                .unwrap()
                .insert(row_key(&TABLES[0], &row).unwrap(), row);
        }
        prepare_transaction(&db, "scope", "new", &before.document, &target).unwrap();
        mark_remote_committed(&db, "scope", "new").unwrap();
        apply_transaction(&db, "scope", "new", None).unwrap();
        for app in ["opencode", "openclaw", "hermes"] {
            let owned: bool = db.conn.lock().unwrap().query_row("SELECT json_extract(meta,'$.liveConfigManaged') FROM providers WHERE id='new' AND app_type=?1", [app], |row| row.get(0)).unwrap();
            assert!(!owned, "{app}");
        }
    }

    #[test]
    #[serial_test::serial]
    fn mcp_working_directory_stays_local_while_shared_configuration_changes() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO mcp_servers(id,name,server_config) VALUES('m','M',?1)",
                [r#"{"command":"old","cwd":"C:/device-a/private"}"#],
            )
            .unwrap();
        let before = capture_local(&db).unwrap();
        let mut target = before.clone();
        let row = target
            .document
            .entities
            .get_mut("mcp_servers")
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        assert!(row["server_config"].get("cwd").is_none());
        row["server_config"] = json!({"command":"new","args":["--shared"]});
        prepare_transaction(&db, "scope", "new", &before.document, &target).unwrap();
        mark_remote_committed(&db, "scope", "new").unwrap();
        apply_transaction(&db, "scope", "new", None).unwrap();
        let server = db.get_all_mcp_servers().unwrap().swap_remove("m").unwrap();
        assert_eq!(server.server["command"], "new");
        assert_eq!(server.server["cwd"], "C:/device-a/private");
        let mut malicious = target.document.clone();
        malicious
            .entities
            .get_mut("mcp_servers")
            .unwrap()
            .values_mut()
            .next()
            .unwrap()["server_config"]["cwd"] = json!("/device-b/private");
        assert!(validate_document(&malicious).is_err());
        let mut profile = document(&[]);
        let row = json!({"id":"q","name":"Q","payload":{"mcp":{"claude":[{"id":"m","server_config":{"cwd":"/remote"}}]}},"sort_order":0,"created_at":0,"updated_at":0});
        profile
            .entities
            .get_mut("profiles")
            .unwrap()
            .insert(row_key(&TABLES[6], &row).unwrap(), row);
        assert!(validate_document(&profile).is_err());
    }

    #[test]
    #[serial_test::serial]
    fn committed_apply_keeps_user_edits_and_advances_only_remote_baseline() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        seed_prompt(&db, "initial", "initial");
        let captured = capture_local(&db).unwrap();
        let mut target = captured.clone();
        let remote_row = document(&["remote"]).entities["prompts"].clone();
        target
            .document
            .entities
            .get_mut("prompts")
            .unwrap()
            .extend(remote_row);
        prepare_transaction(&db, "scope", "commit", &captured.document, &target).unwrap();
        seed_prompt(&db, "during-transfer", "user edit");
        mark_remote_committed(&db, "scope", "commit").unwrap();
        let applied = apply_transaction(&db, "scope", "commit", None).unwrap();
        assert!(applied.conflicts.is_empty());
        assert_eq!(applied.document.entities["prompts"].len(), 3);
        let state = load_state(&db, "scope").unwrap();
        assert_eq!(state.baseline.unwrap(), target.document);
        assert_eq!(state.head.as_deref(), Some("commit"));
        assert!(state.pending.is_none());
        let conn = db.conn.lock().unwrap();
        let remote_enabled: i64 = conn
            .query_row("SELECT enabled FROM prompts WHERE id='remote'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remote_enabled, 0);
        let user_enabled: i64 = conn
            .query_row(
                "SELECT enabled FROM prompts WHERE id='initial'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(user_enabled, 1);
    }

    #[test]
    #[serial_test::serial]
    fn application_conflict_keeps_journal_and_local_configuration() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        seed_prompt(&db, "one", "base");
        let captured = capture_local(&db).unwrap();
        let mut target = captured.clone();
        prompt(&mut target.document, "one")["content"] = json!("remote");
        prepare_transaction(&db, "scope", "commit", &captured.document, &target).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute("UPDATE prompts SET content='local' WHERE id='one'", [])
            .unwrap();
        mark_remote_committed(&db, "scope", "commit").unwrap();
        let result = apply_transaction(&db, "scope", "commit", None).unwrap();
        assert_eq!(result.conflicts.len(), 1);
        assert_eq!(
            capture_local(&db).unwrap().document.entities["prompts"]
                .values()
                .next()
                .unwrap()["content"],
            "local"
        );
        assert!(
            load_state(&db, "scope")
                .unwrap()
                .pending
                .unwrap()
                .remote_committed
        );
        let decision = ResolutionRequest {
            token: result.token,
            choices: BTreeMap::from([(result.conflicts[0].id.clone(), "remote".to_string())]),
        };
        assert!(apply_transaction(&db, "scope", "commit", Some(&decision))
            .unwrap()
            .conflicts
            .is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn database_apply_failure_rolls_skills_back_without_advancing_the_baseline() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        seed_prompt(&db, "one", "before");
        let initial = snapshot(
            capture_local(&db).unwrap().document,
            &[("one/SKILL.md", b"before")],
        );
        restore_skills_zip(&initial.skills_zip).unwrap();
        prepare_transaction(&db, "scope", "initial", &initial.document, &initial).unwrap();
        mark_remote_committed(&db, "scope", "initial").unwrap();
        apply_transaction(&db, "scope", "initial", None).unwrap();
        let generation = application_generation();
        let mut target = snapshot(initial.document.clone(), &[("one/SKILL.md", b"after")]);
        prompt(&mut target.document, "one")["content"] = json!("after");
        prepare_transaction(&db, "scope", "next", &initial.document, &target).unwrap();
        mark_remote_committed(&db, "scope", "next").unwrap();
        db.conn.lock().unwrap().execute_batch("CREATE TRIGGER fail_prompt_apply BEFORE UPDATE ON prompts WHEN NEW.content='after' BEGIN SELECT RAISE(ABORT,'injected apply failure'); END;").unwrap();
        assert!(apply_transaction(&db, "scope", "next", None).is_err());
        assert_eq!(capture_local(&db).unwrap().document, initial.document);
        let state = load_state(&db, "scope").unwrap();
        assert_eq!(state.baseline.as_ref(), Some(&initial.document));
        assert_eq!(state.head.as_deref(), Some("initial"));
        assert_eq!(state.pending.unwrap().id, "next");
        assert_eq!(application_generation(), generation);
        db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_prompt_apply")
            .unwrap();
        assert!(apply_transaction(&db, "scope", "next", None)
            .unwrap()
            .conflicts
            .is_empty());
        assert_eq!(capture_local(&db).unwrap().document, target.document);
    }

    #[test]
    #[serial_test::serial]
    fn applying_shared_fields_preserves_device_selections_ports_and_account_bindings() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute("INSERT INTO providers(id,app_type,name,settings_config,meta,is_current,in_failover_queue) VALUES('p','claude','before','{}',?1,1,1)", [r#"{"authBinding":{"accountId":"device-account"},"githubAccountId":"device-github","liveConfigManaged":true,"apiFormat":"openai_chat"}"#]).unwrap();
            conn.execute(
                "UPDATE proxy_config SET listen_port=16543,enabled=1 WHERE app_type='claude'",
                [],
            )
            .unwrap();
            conn.execute("INSERT INTO settings(key,value) VALUES('current_profile_id_claude','device-profile')", []).unwrap();
        }
        let before = capture_local(&db).unwrap();
        let mut target = before.clone();
        let provider = target
            .document
            .entities
            .get_mut("providers")
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        assert!(provider["meta"].get("authBinding").is_none());
        provider["name"] = json!("after");
        provider["meta"] = json!({"apiFormat":"openai_responses"});
        let proxy = target
            .document
            .entities
            .get_mut("proxy_config")
            .unwrap()
            .values_mut()
            .find(|row| row["app_type"] == "claude")
            .unwrap();
        proxy["max_retries"] = json!(8);
        prepare_transaction(&db, "scope", "commit", &before.document, &target).unwrap();
        mark_remote_committed(&db, "scope", "commit").unwrap();
        assert!(apply_transaction(&db, "scope", "commit", None)
            .unwrap()
            .conflicts
            .is_empty());
        let conn = db.conn.lock().unwrap();
        let (name,meta,current,queued): (String,String,bool,bool) = conn.query_row("SELECT name,meta,is_current,in_failover_queue FROM providers WHERE id='p' AND app_type='claude'", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).unwrap();
        let meta: Value = serde_json::from_str(&meta).unwrap();
        assert_eq!(name, "after");
        assert!(current && queued);
        assert_eq!(meta["authBinding"]["accountId"], "device-account");
        assert_eq!(meta["githubAccountId"], "device-github");
        assert_eq!(meta["liveConfigManaged"], true);
        assert_eq!(meta["apiFormat"], "openai_responses");
        let proxy: (i64, bool, i64) = conn
            .query_row(
                "SELECT listen_port,enabled,max_retries FROM proxy_config WHERE app_type='claude'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(proxy, (16543, true, 8));
        let profile: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key='current_profile_id_claude'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(profile, "device-profile");
    }

    #[test]
    #[serial_test::serial]
    fn damaged_baselines_rejoin_without_losing_the_known_head() {
        let _home = crate::test_support::TestHome::new();
        let db = Database::memory().unwrap();
        let mut unsupported = document(&[]);
        unsupported.schema_version = 2;
        for invalid in [
            "{broken".to_string(),
            serialize(&unsupported).unwrap(),
            serialize(&SyncDocument::default()).unwrap(),
        ] {
            db.conn.lock().unwrap().execute(
                "INSERT OR REPLACE INTO webdav_sync_state(scope,baseline,head) VALUES('scope',?1,'known-head')",
                [&invalid],
            ).unwrap();
            let state = load_state(&db, "scope").unwrap();
            assert!(state.baseline.is_none());
            assert_eq!(state.head.as_deref(), Some("known-head"));
            assert!(state.pending.is_none());
            clear_state(&db, "scope").unwrap();
            assert!(load_state(&db, "scope").unwrap().head.is_none());
        }
    }

    #[test]
    #[serial_test::serial]
    fn damaged_pending_journals_are_preserved_and_rejected_during_rejoin() {
        let _home = crate::test_support::TestHome::new();
        let db = Database::memory().unwrap();
        let valid = snapshot(document(&[]), &[]);
        let mut unsupported = valid.document.clone();
        unsupported.schema_version = 2;
        for (column, invalid) in [
            ("captured", "{broken".to_string()),
            ("target", "{broken".to_string()),
            ("captured", serialize(&unsupported).unwrap()),
            ("target", serialize(&unsupported).unwrap()),
            ("phase", "unknown-phase".to_string()),
        ] {
            db.conn
                .lock()
                .unwrap()
                .execute("DELETE FROM webdav_sync_state WHERE scope='scope'", [])
                .unwrap();
            prepare_transaction(&db, "scope", "pending", &valid.document, &valid).unwrap();
            db.conn.lock().unwrap().execute(
                &format!("UPDATE webdav_sync_state SET baseline='broken',head='known-head',{column}=?1 WHERE scope='scope'"),
                [&invalid],
            ).unwrap();
            assert!(load_state(&db, "scope").is_err());
            assert!(clear_state(&db, "scope").is_err());
            assert!(
                prepare_transaction(&db, "scope", "replacement", &valid.document, &valid).is_err()
            );
            let conn = db.conn.lock().unwrap();
            let retained: (String, String) = conn
                .query_row(
                    "SELECT pending_id,head FROM webdav_sync_state WHERE scope='scope'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(retained, ("pending".into(), "known-head".into()));
        }
    }

    #[test]
    #[serial_test::serial]
    fn clearing_connection_keeps_pending_recovery_but_clears_completed_scope() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        let snapshot = capture_local(&db).unwrap();
        prepare_transaction(&db, "scope", "commit", &snapshot.document, &snapshot).unwrap();
        clear_state(&db, "scope").unwrap();
        assert!(load_state(&db, "scope").unwrap().pending.is_some());
        discard_prepared(&db, "scope", "commit").unwrap();
        clear_state(&db, "scope").unwrap();
        assert!(load_state(&db, "scope").unwrap().head.is_none());
    }

    #[test]
    #[serial_test::serial]
    fn sql_restore_preserves_head_and_invalidates_old_baseline_and_pending() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        seed_prompt(&db, "old", "old");
        let old = db.export_sql_string().unwrap();
        let snapshot = capture_local(&db).unwrap();
        prepare_transaction(&db, "scope", "commit", &snapshot.document, &snapshot).unwrap();
        mark_remote_committed(&db, "scope", "commit").unwrap();
        apply_transaction(&db, "scope", "commit", None).unwrap();
        prepare_transaction(&db, "scope", "new", &snapshot.document, &snapshot).unwrap();
        let sync_sql = db.export_sql_string_for_sync().unwrap();
        assert!(!sync_sql.contains("INSERT INTO \"webdav_sync_state\""));
        seed_prompt(&db, "new", "new");
        db.import_sql_string(&old).unwrap();
        let restored = load_state(&db, "scope").unwrap();
        assert_eq!(restored.head.as_deref(), Some("commit"));
        assert!(restored.baseline.is_none());
        assert!(restored.pending.is_none());
        assert_eq!(
            capture_local(&db).unwrap().document.entities["prompts"].len(),
            1
        );
    }

    #[test]
    #[serial_test::serial]
    fn legacy_conversion_is_isolated_from_live_database_and_backups() {
        let (home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        seed_prompt(&db, "source", "source");
        let source = capture_local(&db).unwrap();
        let sql = db.export_sql_string_for_sync().unwrap();
        let converted = read_legacy_snapshot(sql.as_bytes(), &source.skills_zip).unwrap();
        assert_eq!(converted.document, source.document);
        assert!(!home.path().join(".cc-switch/backups").exists());
        assert!(read_legacy_snapshot(b"-- CC Switch SQLite bad", &source.skills_zip).is_err());
    }

    #[test]
    #[serial_test::serial]
    fn paired_sync_backup_restores_files_and_database_and_rejects_corruption() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        seed_prompt(&db, "one", "before");
        let root = super::super::skill::SkillService::get_ssot_dir().unwrap();
        std::fs::create_dir_all(root.join("one")).unwrap();
        std::fs::write(root.join("one/SKILL.md"), b"before file").unwrap();
        std::fs::create_dir_all(root.join("one/.git")).unwrap();
        std::fs::write(root.join("one/.git/config"), b"local history").unwrap();
        std::fs::write(root.join("one/.env"), b"local environment").unwrap();
        let before = capture_local(&db).unwrap();
        let mut target = snapshot(before.document.clone(), &[("one/SKILL.md", b"after file")]);
        prompt(&mut target.document, "one")["content"] = json!("after");
        prepare_transaction(&db, "scope", "commit", &before.document, &target).unwrap();
        mark_remote_committed(&db, "scope", "commit").unwrap();
        assert!(apply_transaction(&db, "scope", "commit", None)
            .unwrap()
            .conflicts
            .is_empty());
        let backup = Database::list_backups().unwrap().remove(0);
        let path = crate::config::get_app_config_dir()
            .join("backups")
            .join(&backup.filename);
        let sidecar = crate::database::backup::skills_backup_path(&path);
        let archive = std::fs::read(&sidecar).unwrap();
        let backup_files = read_files(&archive).unwrap();
        assert_eq!(backup_files["one/.git/config"].1, b"local history");
        assert_eq!(backup_files["one/.env"].1, b"local environment");
        assert!(backup.size_bytes > std::fs::metadata(&path).unwrap().len());
        std::fs::write(&sidecar, b"corrupt archive").unwrap();
        assert!(db.restore_from_backup(&backup.filename).is_err());
        assert_eq!(capture_local(&db).unwrap().document, target.document);
        assert_eq!(
            std::fs::read(root.join("one/SKILL.md")).unwrap(),
            b"after file"
        );
        std::fs::write(&sidecar, &archive).unwrap();
        let renamed = Database::rename_backup(&backup.filename, "paired recovery").unwrap();
        let renamed_path = path.parent().unwrap().join(&renamed);
        assert!(crate::database::backup::skills_backup_path(&renamed_path).exists());
        db.restore_from_backup(&renamed).unwrap();
        assert_eq!(capture_local(&db).unwrap().document, before.document);
        assert_eq!(
            std::fs::read(root.join("one/SKILL.md")).unwrap(),
            b"before file"
        );
        assert_eq!(
            std::fs::read(root.join("one/.git/config")).unwrap(),
            b"local history"
        );
        assert_eq!(
            std::fs::read(root.join("one/.env")).unwrap(),
            b"local environment"
        );
        let state = load_state(&db, "scope").unwrap();
        assert!(state.baseline.is_none());
        assert!(state.pending.is_none());
        assert_eq!(state.head.as_deref(), Some("commit"));
        Database::delete_backup(&renamed).unwrap();
        assert!(!crate::database::backup::skills_backup_path(&renamed_path).exists());
    }

    #[test]
    #[serial_test::serial]
    fn old_database_only_backups_preserve_the_existing_skills_tree() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        seed_prompt(&db, "before", "before");
        let backup = db.backup_database_file().unwrap().unwrap();
        seed_prompt(&db, "after", "after");
        let root = super::super::skill::SkillService::get_ssot_dir().unwrap();
        std::fs::write(root.join("kept.txt"), b"kept").unwrap();
        db.restore_from_backup(backup.file_name().unwrap().to_str().unwrap())
            .unwrap();
        assert_eq!(
            capture_local(&db).unwrap().document.entities["prompts"].len(),
            1
        );
        assert_eq!(std::fs::read(root.join("kept.txt")).unwrap(), b"kept");
    }

    #[test]
    #[serial_test::serial]
    fn interrupted_backup_restore_rolls_files_back_before_database_is_exposed() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        let before = snapshot(document(&[]), &[("one/SKILL.md", b"before")]);
        let after = snapshot(document(&[]), &[("one/SKILL.md", b"after")]);
        restore_skills_zip(&before.skills_zip).unwrap();
        begin_backup_restore(&db.conn.lock().unwrap(), &before.skills_zip).unwrap();
        restore_skills_zip(&after.skills_zip).unwrap();
        recover_interrupted_restore(&db).unwrap();
        let current = capture_local(&db).unwrap();
        assert_eq!(current.document.files, before.document.files);
        assert!(db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM webdav_sync_state WHERE phase='restoring')",
                [],
                |row| row.get::<_, bool>(0)
            )
            .unwrap());
    }

    #[test]
    #[serial_test::serial]
    fn interrupted_skills_rename_recovers_but_legitimate_empty_tree_is_preserved() {
        let (_home, _env) = isolated_home();
        let db = Database::memory().unwrap();
        let initial = snapshot(
            capture_local(&db).unwrap().document,
            &[("one/SKILL.md", b"before")],
        );
        restore_skills_zip(&initial.skills_zip).unwrap();
        let target = snapshot(initial.document.clone(), &[("one/SKILL.md", b"after")]);
        prepare_transaction(&db, "scope", "commit", &initial.document, &target).unwrap();
        mark_remote_committed(&db, "scope", "commit").unwrap();
        let root = skills_root();
        let recovery = root.parent().unwrap().join(".skills-restore-crash-test");
        std::fs::create_dir_all(recovery.join("new/one")).unwrap();
        std::fs::write(recovery.join("new/one/SKILL.md"), b"after").unwrap();
        std::fs::rename(&root, recovery.join("previous")).unwrap();
        db.conn.lock().unwrap().execute("UPDATE webdav_sync_state SET phase='applying',apply_before=?1,apply_before_zip=?2,apply_target=?3,apply_target_zip=?4,skills_transaction_path=?5 WHERE scope='scope'",params![serialize(&initial.document).unwrap(),initial.skills_zip,serialize(&target.document).unwrap(),target.skills_zip,recovery.to_string_lossy()]).unwrap();
        recover_interrupted_restore(&db).unwrap();
        assert_eq!(std::fs::read(root.join("one/SKILL.md")).unwrap(), b"after");
        assert_eq!(
            load_state(&db, "scope").unwrap().head.as_deref(),
            Some("commit")
        );
        let captured = capture_local(&db).unwrap();
        prepare_transaction(&db, "scope", "second", &captured.document, &captured).unwrap();
        mark_remote_committed(&db, "scope", "second").unwrap();
        db.conn.lock().unwrap().execute("UPDATE webdav_sync_state SET phase='applying',apply_before=?1,apply_before_zip=?2,apply_target=?1,apply_target_zip=?2 WHERE scope='scope'",params![serialize(&captured.document).unwrap(),captured.skills_zip]).unwrap();
        std::fs::remove_file(root.join("one/SKILL.md")).unwrap();
        std::fs::remove_dir(root.join("one")).unwrap();
        recover_interrupted_restore(&db).unwrap();
        assert!(capture_local(&db).unwrap().document.files.is_empty());
        assert_eq!(
            load_state(&db, "scope").unwrap().head.as_deref(),
            Some("second")
        );
    }

    #[test]
    fn endpoint_conflicts_never_expose_credentials_embedded_in_the_identity() {
        let mut base = document(&[]);
        let provider = json!({"id":"p","app_type":"claude","name":"Provider","settings_config":{},"website_url":null,"category":null,"created_at":null,"sort_index":null,"notes":null,"icon":null,"icon_color":null,"meta":{}});
        let provider_key = row_key(&TABLES[0], &provider).unwrap();
        base.entities
            .get_mut("providers")
            .unwrap()
            .insert(provider_key, provider);
        let endpoint = json!({"provider_id":"p","app_type":"claude","url":"https://user:secret@example.test/api?key=credential","added_at":1});
        let key = row_key(&TABLES[1], &endpoint).unwrap();
        base.entities
            .get_mut("provider_endpoints")
            .unwrap()
            .insert(key.clone(), endpoint);
        let mut local = base.clone();
        let mut remote = base.clone();
        local
            .entities
            .get_mut("provider_endpoints")
            .unwrap()
            .get_mut(&key)
            .unwrap()["added_at"] = json!(2);
        remote
            .entities
            .get_mut("provider_endpoints")
            .unwrap()
            .get_mut(&key)
            .unwrap()["added_at"] = json!(3);
        let result = merge_documents(Some(&base), &local, &remote, None).unwrap();
        assert_eq!(result.conflicts.len(), 1);
        let display = serialize(&result.conflicts).unwrap();
        assert!(!display.contains("secret"));
        assert!(!display.contains("credential"));
        assert!(!display.contains("example.test"));
        local
            .entities
            .get_mut("provider_endpoints")
            .unwrap()
            .clear();
        let deleted = merge_documents(Some(&base), &local, &remote, None).unwrap();
        let display = serialize(&deleted.conflicts).unwrap();
        assert!(!display.contains("secret"));
        assert!(!display.contains("credential"));
        let mut orphaned = base.clone();
        orphaned.entities.get_mut("providers").unwrap().clear();
        let message = validate_document(&orphaned).unwrap_err().to_string();
        assert!(!message.contains("secret"));
        assert!(!message.contains("example.test"));
    }
}
