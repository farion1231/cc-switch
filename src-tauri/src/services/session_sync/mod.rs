//! Independent, opt-in session sync. Device indexes are separate from payloads;
//! each device writes only its own index, so concurrent publishers cannot erase
//! another device's history on WebDAV servers without conditional-write support.
mod archive;
pub(crate) mod listing;
#[cfg(test)]
mod tests;
mod transport;

use crate::services::{sync_crypto, sync_protocol};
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
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionOrigin {
    provider_id: String,
    session_id: String,
    revision: String,
    #[serde(default)]
    storage_id: String,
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
    if !crate::settings::get_settings().session_cloud_sync.enabled {
        return Err("Session sync is turned off".into());
    }
    Storage::load(backend)
}
async fn encrypt(bytes: Vec<u8>, passphrase: &str) -> Result<Vec<u8>, String> {
    let key = passphrase.to_string();
    tauri::async_runtime::spawn_blocking(move || sync_crypto::encrypt(&bytes, &key))
        .await
        .map_err(|e| e.to_string())?
}
async fn decrypt(bytes: Vec<u8>, passphrase: &str) -> Result<Vec<u8>, String> {
    let key = passphrase.to_string();
    tauri::async_runtime::spawn_blocking(move || sync_crypto::decrypt(&bytes, &key))
        .await
        .map_err(|e| e.to_string())?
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
async fn read_index(storage: &Storage, name: &str) -> Result<DeviceIndex, String> {
    let bytes = storage
        .get(
            &format!("indexes/{name}"),
            MAX_INDEX_BYTES + sync_crypto::ENCRYPTION_OVERHEAD,
        )
        .await?
        .ok_or("Session index is no longer available")?;
    let device = name
        .strip_suffix(".bin")
        .ok_or("Invalid session index name")?;
    decode_index(&decrypt(bytes, storage.passphrase()).await?, device)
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
    for name in storage.indexes().await? {
        match read_index(storage, &name).await {
            Ok(index) => indexes.push(index),
            Err(error) => {
                log::warn!("[SessionSync] Skipped unreadable device index {name}");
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
        sessions: collect_sessions(indexes),
        skipped_devices,
    })
}
fn collect_sessions(indexes: Vec<DeviceIndex>) -> Vec<RemoteSession> {
    let mut entries = BTreeMap::new();
    let mut parents = std::collections::BTreeSet::new();
    for index in indexes {
        for entry in index.entries {
            // A peer may have published the same content without knowing its parent.
            if let Some(parent) = &entry.parent {
                parents.insert((
                    entry.provider_id.clone(),
                    entry.session_id.clone(),
                    parent.clone(),
                ));
            }
            entries
                .entry((
                    entry.provider_id.clone(),
                    entry.session_id.clone(),
                    entry.revision.clone(),
                ))
                .or_insert(entry);
        }
    }
    let mut entries: Vec<_> = entries
        .into_iter()
        .filter(|(key, _)| !parents.contains(key))
        .map(|(_, entry)| entry)
        .collect();
    let mut counts = BTreeMap::<(String, String), usize>::new();
    for entry in &entries {
        *counts
            .entry((entry.provider_id.clone(), entry.session_id.clone()))
            .or_default() += 1;
    }
    for entry in &mut entries {
        entry.conflict = counts[&(entry.provider_id.clone(), entry.session_id.clone())] > 1;
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    entries
}

pub async fn list(backend: Backend) -> Result<SessionList, String> {
    let _guard = LOCK.lock().await;
    let storage = connect(backend)?;
    read_indexes(&storage).await
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSession {
    pub provider_id: String,
    pub session_id: String,
    pub source_path: String,
}
pub async fn upload(backend: Backend, session: LocalSession) -> Result<RemoteSession, String> {
    let _guard = LOCK.lock().await;
    let storage = connect(backend)?;
    upload_locked(&storage, session).await
}

async fn upload_locked(storage: &Storage, session: LocalSession) -> Result<RemoteSession, String> {
    let state = local_state()?;
    let mut index = own_index(storage, &state.device_id).await?;
    let canonical = std::fs::canonicalize(&session.source_path)
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .to_string();
    let origin = state.origins.get(&canonical);
    let result = publish(storage, &mut index, session, origin).await?;
    let mut state = state;
    state.origins.insert(
        canonical,
        SessionOrigin {
            provider_id: result.provider_id.clone(),
            session_id: result.session_id.clone(),
            revision: result.revision.clone(),
            storage_id: storage.identity(),
        },
    );
    save_local_state(&state)?;
    Ok(result)
}
async fn own_index(storage: &Storage, device: &str) -> Result<DeviceIndex, String> {
    match storage
        .get(
            &format!("indexes/{device}.bin"),
            MAX_INDEX_BYTES + sync_crypto::ENCRYPTION_OVERHEAD,
        )
        .await?
    {
        Some(bytes) => decode_index(&decrypt(bytes, storage.passphrase()).await?, device),
        None => {
            // A newly joined device must verify the shared key before writing
            // its first index, or a typo would poison listings for every peer.
            if let Some(name) = storage.indexes().await?.first() {
                read_index(storage, name).await?;
            }
            Ok(DeviceIndex {
                version: 1,
                device_id: device.into(),
                entries: Vec::new(),
            })
        }
    }
}
async fn publish(
    storage: &Storage,
    index: &mut DeviceIndex,
    session: LocalSession,
    origin: Option<&SessionOrigin>,
) -> Result<RemoteSession, String> {
    let source = session.source_path.clone();
    let mut archive = tauri::async_runtime::spawn_blocking(move || {
        archive::capture(
            &session.provider_id,
            &session.session_id,
            &session.source_path,
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    if let Some(origin) = origin {
        archive.reidentify(&origin.provider_id, &origin.session_id)?;
    }
    let bytes = serde_json::to_vec(&archive).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err("Session archive exceeds 128 MiB".into());
    }
    let revision = digest(&bytes);
    if let Some(existing) = index.entries.iter().find(|e| e.revision == revision) {
        return Ok(existing.clone());
    }
    if index.entries.len() >= MAX_ENTRIES {
        return Err("This device's session index is full".into());
    }
    let mut meta = archive.meta(revision);
    meta.parent = origin
        .filter(|o| o.storage_id == storage.identity())
        .map(|o| o.revision.clone())
        .or_else(|| {
            index
                .entries
                .iter()
                .rev()
                .find(|e| e.provider_id == meta.provider_id && e.session_id == meta.session_id)
                .map(|e| e.revision.clone())
        });
    let file = std::fs::metadata(&source).map_err(|e| e.to_string())?;
    meta.device_id = index.device_id.clone();
    meta.size = file.len();
    meta.modified_at = file
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default();
    let name = object_name(&meta)?;
    if let Some(existing) = storage.get(&name, MAX_TRANSFER_BYTES).await? {
        let existing = decrypt(existing, storage.passphrase()).await?;
        if digest(&existing) != meta.revision {
            return Err("Remote session failed its integrity check".into());
        }
    } else {
        storage
            .put(&name, encrypt(bytes, storage.passphrase()).await?)
            .await?;
    }
    index.entries.push(meta.clone());
    let encoded = serde_json::to_vec(index).map_err(|e| e.to_string())?;
    if encoded.len() > MAX_INDEX_BYTES {
        return Err("Session index is too large".into());
    }
    storage
        .put(
            &format!("indexes/{}.bin", index.device_id),
            encrypt(encoded, storage.passphrase()).await?,
        )
        .await?;
    Ok(meta)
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
    let archive = archive::decode(&bytes, &meta.revision)?;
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
    let mut local = local_state()?;
    let project_dir = dunce::canonicalize(project_dir)
        .map_err(|_| "Choose an existing local project directory")?
        .to_string_lossy()
        .to_string();
    let key = format!("{}:{}:{}", storage.identity(), meta.revision, project_dir);
    if let Some(path) = local
        .restored
        .get(&key)
        .filter(|p| std::path::Path::new(p).is_file())
    {
        return Ok(path.clone());
    }
    let archive = download(&storage, &meta).await?;
    let path =
        tauri::async_runtime::spawn_blocking(move || archive::restore(archive, &project_dir))
            .await
            .map_err(|e| e.to_string())??;
    let canonical = std::fs::canonicalize(&path)
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .to_string();
    local.origins.insert(
        canonical,
        SessionOrigin {
            provider_id: meta.provider_id,
            session_id: meta.session_id,
            revision: meta.revision,
            storage_id: storage.identity(),
        },
    );
    local.restored.insert(key, path.clone());
    save_local_state(&local)?;
    Ok(path)
}
pub async fn preview(backend: Backend, meta: RemoteSession) -> Result<Vec<RemoteMessage>, String> {
    let _guard = LOCK.lock().await;
    let storage = connect(backend)?;
    let archive = download(&storage, &meta).await?;
    tauri::async_runtime::spawn_blocking(move || archive.preview())
        .await
        .map_err(|e| e.to_string())?
}

type KnownSources = BTreeMap<String, archive::SourceStamp>;

fn pending_uploads(
    sessions: Vec<crate::session_manager::SessionMeta>,
    mut known: KnownSources,
) -> (KnownSources, Vec<(LocalSession, archive::SourceStamp)>) {
    let mut unchanged = KnownSources::new();
    let mut pending = Vec::new();
    for session in sessions {
        let Some(source_path) = session.source_path else {
            continue;
        };
        let Ok(stamp) =
            archive::source_stamp(&session.provider_id, std::path::Path::new(&source_path))
        else {
            continue;
        };
        if known.remove(&source_path).as_ref() == Some(&stamp) {
            unchanged.insert(source_path, stamp);
        } else {
            pending.push((
                LocalSession {
                    provider_id: session.provider_id,
                    session_id: session.session_id,
                    source_path,
                },
                stamp,
            ));
        }
    }
    (unchanged, pending)
}

/// Independent opt-in publisher. Never changes native sessions or downloads
/// payloads in the background; unsupported/busy sessions are skipped.
pub fn start_worker() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    tauri::async_runtime::spawn(async {
        let mut known = BTreeMap::new();
        let mut destination = String::new();
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let options = crate::settings::get_settings().session_cloud_sync;
            if !options.enabled || !options.auto_upload {
                known.clear();
                continue;
            }
            let Ok(storage) = Storage::load(options.backend) else {
                continue;
            };
            let identity = storage.identity();
            if destination != identity {
                known.clear();
                destination = identity;
            }
            let (unchanged, pending) = tauri::async_runtime::spawn_blocking(move || {
                let mut sessions = crate::session_manager::providers::codex::scan_sessions();
                sessions.extend(crate::session_manager::providers::claude::scan_sessions());
                pending_uploads(sessions, known)
            })
            .await
            .unwrap_or_default();
            known = unchanged;
            for (session, stamp) in pending {
                // A manual restore can hold the lock while the user changes destinations.
                let _guard = LOCK.lock().await;
                let current = crate::settings::get_settings().session_cloud_sync;
                if !current.enabled || !current.auto_upload || current.backend != options.backend {
                    break;
                }
                let Ok(current_storage) = Storage::load(current.backend) else {
                    break;
                };
                if current_storage.identity() != destination {
                    break;
                }
                let source = session.source_path.clone();
                match upload_locked(&current_storage, session).await {
                    Ok(_) => {
                        known.insert(source, stamp);
                    }
                    Err(error) => log::debug!("[SessionSync] Skipped a session: {error}"),
                }
            }
        }
    });
}
