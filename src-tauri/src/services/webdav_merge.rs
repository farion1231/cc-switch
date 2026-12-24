//! Shared configuration merge and durable local half of WebDAV transactions.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Write};

use rusqlite::{params, types::ValueRef, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zip::write::SimpleFileOptions;

use super::skill::{skill_state_read_guard, skill_state_write_guard};
use super::sync_protocol::{sha256_hex, MAX_SYNC_ARTIFACT_BYTES};
use super::webdav_sync::archive::{backup_current_skills, restore_skills_zip, zip_skills_ssot};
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
    zip_skills_ssot(&path)?;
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
            if table == "settings" && !shared_setting(row["key"].as_str().unwrap_or("")) {
                return Err(error("Device-local setting in shared configuration"));
            }
            if table == "skills" {
                validate_relative_path(
                    row["directory"]
                        .as_str()
                        .ok_or_else(|| error("Invalid Skill directory"))?,
                )?;
            }
        }
    }
    if document.entities.len() != TABLES.len() {
        return Err(error("Incomplete shared configuration document"));
    }
    for (key, endpoint) in &document.entities["provider_endpoints"] {
        let provider = serialize(&vec![
            endpoint["app_type"].clone(),
            endpoint["provider_id"].clone(),
        ])?;
        if !document.entities["providers"].contains_key(&provider) {
            return Err(error(format!(
                "Provider endpoint references absent provider: {key}"
            )));
        }
    }
    let mut folded = BTreeSet::new();
    for (path, meta) in &document.files {
        validate_relative_path(path)?;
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
                    entity: path.to_string(),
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
                let value = if l == r {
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
    let mut merged = SyncDocument::default();
    merged.tombstones = remote
        .tombstones
        .union(&local.tombstones)
        .cloned()
        .chain(
            base.into_iter()
                .flat_map(|base| base.tombstones.iter().cloned()),
        )
        .collect();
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
        apply_before TEXT, apply_before_zip BLOB, apply_target TEXT, apply_target_zip BLOB
    );",
    )?;
    Ok(())
}

fn load_state_from_connection(conn: &Connection, scope: &str) -> Result<LocalSyncState, AppError> {
    let row = conn.query_row("SELECT baseline,head,pending_id,captured,target,target_zip,phase FROM webdav_sync_state WHERE scope=?1", [scope], |row| {
        Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, Option<String>>(3)?, row.get::<_, Option<String>>(4)?, row.get::<_, Option<Vec<u8>>>(5)?, row.get::<_, Option<String>>(6)?))
    }).optional()?;
    let Some((baseline, head, id, captured, target, zip, phase)) = row else {
        return Ok(LocalSyncState::default());
    };
    let baseline = baseline.map(|value| deserialize(&value)).transpose()?;
    let pending = if let Some(id) = id {
        Some(PendingTransaction {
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
        })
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
    conn.execute("UPDATE webdav_sync_state SET pending_id=NULL,captured=NULL,target=NULL,target_zip=NULL,phase=NULL,apply_before=NULL,apply_before_zip=NULL,apply_target=NULL,apply_target_zip=NULL WHERE scope=?1 AND pending_id=?2", params![scope,id])?;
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
                if let (Some(local), Some(meta)) = (
                    local_meta.and_then(|raw| serde_json::from_str::<Value>(&raw).ok()),
                    row.get_mut("meta").and_then(Value::as_object_mut),
                ) {
                    for field in ["authBinding", "githubAccountId", "liveConfigManaged"] {
                        if let Some(value) = local.get(field) {
                            meta.insert(field.to_string(), value.clone());
                        }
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
    let saved: Option<(Vec<u8>,String)> = conn.query_row("SELECT apply_before_zip,apply_target FROM webdav_sync_state WHERE phase='applying' AND apply_before_zip IS NOT NULL LIMIT 1", [], |row| Ok((row.get(0)?,row.get(1)?))).optional()?;
    let Some((archive, target)) = saved else {
        return Ok(());
    };
    let target: SyncDocument = deserialize(&target)?;
    // Resolve without creating the missing live directory, which is the interrupted rename signal.
    let ssot = match crate::settings::get_skill_storage_location() {
        super::skill::SkillStorageLocation::CcSwitch => {
            crate::config::get_app_config_dir().join("skills")
        }
        super::skill::SkillStorageLocation::Unified => {
            crate::config::get_home_dir().join(".agents").join("skills")
        }
    };
    let absent_or_empty = !ssot.exists()
        || std::fs::read_dir(&ssot)
            .map_err(|e| AppError::io(&ssot, e))?
            .next()
            .is_none();
    if absent_or_empty && !target.files.is_empty() {
        restore_skills_zip(&archive)?;
    }
    Ok(())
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
        return Ok(result);
    }
    let applied = assemble_snapshot(result.document.clone(), &current, &desired)?;
    let _backup = Database::backup_database_file_from_conn(&backup_guard, &conn, &[])?;
    // This image survives process death between moving the old Skills tree and installing the new one.
    conn.execute("UPDATE webdav_sync_state SET phase='applying',apply_before=?1,apply_before_zip=?2,apply_target=?3,apply_target_zip=?4 WHERE scope=?5 AND pending_id=?6", params![serialize(&current.document)?,current.skills_zip,serialize(&applied.document)?,applied.skills_zip,scope,id])?;
    let skills_backup = backup_current_skills()?;
    let transaction = conn.transaction()?;
    let apply_result = (|| {
        apply_entities(&transaction, &current.document, &applied.document)?;
        restore_skills_zip(&applied.skills_zip)?;
        transaction.execute("UPDATE webdav_sync_state SET baseline=?1,head=?2,pending_id=NULL,captured=NULL,target=NULL,target_zip=NULL,phase=NULL,apply_before=NULL,apply_before_zip=NULL,apply_target=NULL,apply_target_zip=NULL WHERE scope=?3 AND pending_id=?2", params![serialize(&pending.target.document)?,id,scope])?;
        transaction.commit()?;
        Ok::<_, AppError>(())
    })();
    if let Err(error) = apply_result {
        return Err(skills_backup.rollback_after_import_error(error));
    }
    db.read_cache.invalidate_all();
    Ok(result)
}

/// A user restore rejoins cautiously and never imports another device's pending work.
pub(crate) fn prepare_database_restore(
    current: &Connection,
    staging: &Connection,
) -> Result<(), AppError> {
    recover_missing_skills(current)?;
    staging.execute("DELETE FROM webdav_sync_state", [])?;
    let mut statement = current.prepare("SELECT scope,head FROM webdav_sync_state")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        staging.execute(
            "INSERT INTO webdav_sync_state(scope,head) VALUES(?1,?2)",
            params![row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(names: &[&str]) -> SyncDocument {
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

    fn prompt<'a>(document: &'a mut SyncDocument, name: &str) -> &'a mut Value {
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
        let result = merge_documents(Some(&base), &local, &remote, None).unwrap();
        let merged = result.document.entities["prompts"].values().next().unwrap();
        assert!(result.conflicts.is_empty());
        assert_eq!(merged["name"], "renamed");
        assert_eq!(merged["content"], "remote content");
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

    fn snapshot(mut document: SyncDocument, entries: &[(&str, &[u8])]) -> SyncSnapshot {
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
}
