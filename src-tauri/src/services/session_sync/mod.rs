//! Independent, opt-in session sync. Device indexes are separate from payloads;
//! each device writes only its own index, so concurrent publishers cannot erase
//! another device's history on WebDAV servers without conditional-write support.
mod archive;
mod listing;
mod publish;
#[cfg(test)]
mod tests;
mod transport;

use crate::{
    scope::Feature,
    services::{sync_crypto, sync_protocol},
    settings,
};
use futures::{stream, StreamExt};
pub use publish::{start_worker, upload, LocalSession};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::OnceLock};
use transport::Storage;
const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;
const MAX_INDEX_BYTES: usize = 4 * 1024 * 1024;
const MAX_DEVICES: usize = 128;
const MAX_ENTRIES: usize = 2000;
const MAX_TRANSFER_BYTES: usize = MAX_ARCHIVE_BYTES + sync_crypto::ENCRYPTION_OVERHEAD;
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Webdav,
    S3,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncOptions {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auto_upload: bool,
    #[serde(default)]
    pub backend: Backend,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSession {
    pub revision: String,
    pub provider_id: String,
    pub session_id: String,
    pub title: Option<String>,
    pub project_dir: String,
    pub created_at: i64,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub modified_at: u64,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub parent: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct RemoteMessage {
    pub role: String,
    pub content: String,
}
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceIndex {
    version: u32,
    device_id: String,
    entries: Vec<RemoteSession>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionOrigin {
    provider_id: String,
    session_id: String,
    revision: String,
    #[serde(default)]
    storage_id: String,
    #[serde(default)]
    stamp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restored_content: Option<String>,
    #[serde(default)]
    parent: Option<String>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalState {
    device_id: String,
    #[serde(default)]
    restored: BTreeMap<String, String>,
    #[serde(default)]
    origins: BTreeMap<String, SessionOrigin>,
}
fn digest(bytes: &[u8]) -> String {
    sync_protocol::sha256_hex(bytes)
}
fn valid_revision(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn state_path() -> std::path::PathBuf {
    crate::config::get_app_config_dir().join("session-sync-state.json")
}
fn local_state() -> Result<LocalState, String> {
    let path = state_path();
    if path.exists() {
        let state: LocalState =
            serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if uuid::Uuid::parse_str(&state.device_id).is_err() {
            return Err("Invalid local session sync identity".into());
        }
        return Ok(state);
    }
    let state = LocalState {
        device_id: uuid::Uuid::new_v4().to_string(),
        ..Default::default()
    };
    save_local_state(&state)?;
    Ok(state)
}
fn save_local_state(state: &LocalState) -> Result<(), String> {
    crate::config::write_json_file_private(&state_path(), state).map_err(|e| e.to_string())
}
fn connect(backend: Backend) -> Result<Storage, String> {
    Feature::Sessions.require().map_err(|e| e.to_string())?;
    let options = settings::get_session_cloud_sync();
    if !options.enabled || options.backend != backend {
        return Err("Session sync is turned off".into());
    }
    Storage::load(backend)
}
async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|e| e.to_string())?
}
async fn encrypt(bytes: Vec<u8>, passphrase: &str) -> Result<Vec<u8>, String> {
    let key = passphrase.to_string();
    blocking(move || sync_crypto::encrypt(&bytes, &key)).await
}
async fn decrypt(bytes: Vec<u8>, passphrase: &str) -> Result<Vec<u8>, String> {
    let key = passphrase.to_string();
    blocking(move || sync_crypto::decrypt(&bytes, &key)).await
}
fn decode_index(bytes: &[u8], device: &str) -> Result<DeviceIndex, String> {
    if bytes.len() > MAX_INDEX_BYTES {
        return Err("Session index is too large".into());
    }
    let index: DeviceIndex = serde_json::from_slice(bytes).map_err(|_| "Invalid session index")?;
    if index.version != 1
        || index.device_id != device
        || index.entries.len() > MAX_ENTRIES
        || index.entries.iter().any(|entry| {
            entry
                .parent
                .as_ref()
                .is_some_and(|p| !valid_revision(p) || p == &entry.revision)
                || !valid_revision(&entry.revision)
                || entry.device_id != device
                || !matches!(entry.provider_id.as_str(), "claude" | "codex")
                || uuid::Uuid::parse_str(&entry.session_id).is_err()
                || entry.size > MAX_ARCHIVE_BYTES as u64
        })
    {
        return Err("Invalid or unsupported session index".into());
    }
    Ok(index)
}
async fn read_index(storage: &Storage, device: &str) -> Result<Option<DeviceIndex>, String> {
    let Some(bytes) = storage
        .get(
            &format!("indexes/{device}.bin"),
            MAX_INDEX_BYTES + sync_crypto::ENCRYPTION_OVERHEAD,
        )
        .await?
    else {
        return Ok(None);
    };
    let device = device.to_owned();
    let key = storage.passphrase().to_owned();
    blocking(move || decode_index(&sync_crypto::decrypt(&bytes, &key)?, &device).map(Some)).await
}

async fn peer_index(storage: &Storage, name: &str) -> Result<DeviceIndex, String> {
    let device = name
        .strip_suffix(".bin")
        .ok_or("Invalid session index name")?;
    read_index(storage, device)
        .await?
        .ok_or_else(|| "Session index is no longer available".into())
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionList {
    pub sessions: Vec<RemoteSession>,
    pub skipped_devices: usize,
}

async fn read_indexes(storage: &Storage) -> Result<SessionList, String> {
    let mut indexes = Vec::new();
    let mut skipped_devices = 0;
    let mut first_error = None;
    let mut reads = stream::iter(storage.indexes().await?)
        .map(|name| async move { peer_index(storage, &name).await })
        .buffered(4);
    while let Some(result) = reads.next().await {
        match result {
            Ok(index) => indexes.push(index),
            Err(error) => {
                skipped_devices += 1;
                first_error.get_or_insert(error);
            }
        }
    }
    if indexes.is_empty() {
        if let Some(error) = first_error {
            return Err(error);
        }
    }
    Ok(SessionList {
        sessions: blocking(move || Ok(collect_sessions(indexes))).await?,
        skipped_devices,
    })
}

fn collect_sessions(indexes: Vec<DeviceIndex>) -> Vec<RemoteSession> {
    let mut groups = BTreeMap::new();
    for entry in indexes.into_iter().flat_map(|i| i.entries) {
        groups
            .entry((entry.provider_id.clone(), entry.session_id.clone()))
            .or_insert_with(Vec::new)
            .push(entry);
    }
    let mut sessions = Vec::new();
    for group in groups.into_values() {
        // Peers can publish the same revision with different known parents.
        // Peel from the tips so a broken cycle never hides an entire branch.
        let mut revisions = BTreeMap::new();
        let mut children = BTreeMap::<String, usize>::new();
        for entry in group {
            let parent = entry.parent.clone();
            let (_, parents) = revisions
                .entry(entry.revision.clone())
                .or_insert_with(|| (entry, Vec::new()));
            if let Some(parent) = parent {
                *children.entry(parent.clone()).or_default() += 1;
                parents.push(parent);
            }
        }
        let mut stack: Vec<_> = revisions
            .keys()
            .filter(|id| !children.contains_key(*id))
            .collect();
        while let Some(id) = stack.pop() {
            for parent in &revisions[id].1 {
                if let Some(n) = children.get_mut(parent) {
                    *n -= 1;
                    if *n == 0 && revisions.contains_key(parent) {
                        stack.push(parent);
                    }
                }
            }
        }
        revisions.retain(|id, _| children.get(id) != Some(&0));
        let conflict = revisions.len() > 1;
        sessions.extend(revisions.into_values().map(|(mut entry, _)| {
            entry.conflict = conflict;
            entry
        }));
    }
    sessions.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    sessions
}

pub async fn list(backend: Backend) -> Result<SessionList, String> {
    read_indexes(&connect(backend)?).await
}

async fn own_index(storage: &Storage, device: &str) -> Result<DeviceIndex, String> {
    if let Some(index) = read_index(storage, device).await? {
        return Ok(index);
    }
    // A new device needs one readable peer to verify its key. Never replace
    // our own unreadable index, even when another device is readable.
    let names = storage.indexes().await?;
    if names.contains(&format!("{device}.bin")) {
        return Err("Session index is temporarily unavailable. Refresh and retry".into());
    }
    if names.len() >= MAX_DEVICES {
        return Err("Too many session sync devices".into());
    }
    let mut error = None;
    for name in names {
        match peer_index(storage, &name).await {
            Ok(_) => {
                error = None;
                break;
            }
            Err(e) => error = Some(e),
        }
    }
    if let Some(error) = error {
        return Err(error);
    }
    Ok(DeviceIndex {
        version: 1,
        device_id: device.into(),
        entries: Vec::new(),
    })
}

fn object_name(meta: &RemoteSession) -> Result<String, String> {
    if !valid_revision(&meta.revision)
        || !matches!(meta.provider_id.as_str(), "codex" | "claude")
        || uuid::Uuid::parse_str(&meta.session_id).is_err()
    {
        return Err("Invalid session reference".into());
    }
    Ok(format!(
        "objects/{}/{}/{}.bin",
        meta.provider_id, meta.session_id, meta.revision
    ))
}
async fn download(
    storage: &Storage,
    meta: &RemoteSession,
) -> Result<archive::SessionArchive, String> {
    let name = object_name(meta)?;
    let bytes = storage
        .get(&name, MAX_TRANSFER_BYTES)
        .await?
        .ok_or("Remote session is unavailable")?;
    let bytes = decrypt(bytes, storage.passphrase()).await?;
    let revision = meta.revision.clone();
    let archive = blocking(move || archive::decode(&bytes, &revision)).await?;
    let actual = archive.meta(meta.revision.clone());
    if actual.provider_id != meta.provider_id || actual.session_id != meta.session_id {
        return Err("Remote session does not match its index".into());
    }
    Ok(archive)
}
pub async fn restore(
    backend: Backend,
    meta: RemoteSession,
    project_dir: String,
) -> Result<String, String> {
    let _guard = LOCK.lock().await;
    let storage = connect(backend)?;
    publish::require_provider(&meta.provider_id)?;
    let destination = storage.identity();
    let revision = meta.revision.clone();
    let provider = meta.provider_id.clone();
    let (mut state, project, key, existing) = blocking(move || {
        let state = local_state()?;
        let project = dunce::canonicalize(project_dir)
            .map_err(|_| "Choose an existing local project directory")?;
        if !project.is_dir() {
            return Err("Choose an existing local project directory".into());
        }
        let key = format!("{destination}:{revision}:{}", project.display());
        let existing = state.restored.get(&key).and_then(|path| {
            use crate::session_manager::content::{validate_source, SourceLocation};
            let SourceLocation::Path { path, .. } = validate_source(&provider, path).ok()?.location
            else {
                return None;
            };
            path.is_file()
                .then(|| dunce::simplified(&path).to_string_lossy().into_owned())
        });
        Ok((state, project, key, existing))
    })
    .await?;
    if let Some(path) = existing {
        return Ok(path);
    }
    let archive = download(&storage, &meta).await?;
    let destination = storage.identity();
    if connect(backend)?.identity() != destination {
        return Err("Session sync settings changed".into());
    }
    blocking(move || {
        publish::require_provider(&meta.provider_id)?;
        let path = archive::restore(archive, &project)?;
        let mut source = publish::Source::read(&meta.provider_id, &path)?;
        if meta.provider_id == "codex" {
            source.restored_content = Some(source.content_hash()?);
        }
        source.remember(&mut state, &destination, &meta);
        state.restored.insert(key, path.clone());
        save_local_state(&state)?;
        Ok(path)
    })
    .await
}

pub async fn preview(backend: Backend, meta: RemoteSession) -> Result<Vec<RemoteMessage>, String> {
    publish::require_provider(&meta.provider_id)?;
    let storage = connect(backend)?;
    let archive = download(&storage, &meta).await?;
    blocking(move || archive.preview()).await
}
