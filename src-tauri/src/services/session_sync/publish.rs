//! Write objects first and publish their index once per batch. Local stamps
//! are committed last so any failed batch can be retried after a restart.
use super::*;
use crate::{
    app_config::AppType,
    codex_rollout_file,
    session_manager::{
        content::{validate_source, SourceLocation},
        providers,
    },
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSession {
    pub provider_id: String,
    pub session_id: String,
    pub source_path: String,
}

pub(super) fn require_provider(provider: &str) -> Result<(), String> {
    let app = match provider {
        "claude" => AppType::Claude,
        "codex" => AppType::Codex,
        _ => return Err("Unsupported session provider".into()),
    };
    Feature::Sessions
        .require_for(&app)
        .map_err(|e| e.to_string())
}

pub(super) struct Source {
    path: std::path::PathBuf,
    root: std::path::PathBuf,
    pub(super) stamp: String,
    pub(super) restored_content: Option<String>,
}

impl Source {
    pub(super) fn read(provider: &str, source: &str) -> Result<Self, String> {
        let SourceLocation::Path { path, root } = validate_source(provider, source)?.location
        else {
            return Err("Session must be a native JSONL file".into());
        };
        Self::from_path(provider, path, root)
    }

    // Restoring changes the native UUID and cwd, so the remote revision cannot
    // tell us whether a locally compressed copy has actually been continued.
    pub(super) fn content_hash(&self) -> Result<String, String> {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let mut reader = codex_rollout_file::open_reader(&self.path)
            .map_err(|e| e.to_string())?
            .take(MAX_ARCHIVE_BYTES as u64 + 1);
        let mut hash = Sha256::new();
        let size = std::io::copy(&mut reader, &mut hash).map_err(|e| e.to_string())?;
        if size > MAX_ARCHIVE_BYTES as u64 {
            return Err("Session transcript exceeds the transfer limit".into());
        }
        Ok(format!("{:x}", hash.finalize()))
    }

    pub(super) fn from_path(
        provider: &str,
        path: std::path::PathBuf,
        root: std::path::PathBuf,
    ) -> Result<Self, String> {
        let files = archive::source_stamp(provider, &path)?;
        Ok(Self {
            path,
            root,
            restored_content: None,
            stamp: digest(&serde_json::to_vec(&files).map_err(|e| e.to_string())?),
        })
    }

    fn key(&self, destination: &str) -> String {
        format!(
            "{destination}:{}",
            codex_rollout_file::logical_path(&self.path).display()
        )
    }

    pub(super) fn origin<'a>(
        &self,
        state: &'a LocalState,
        destination: &str,
    ) -> Option<&'a SessionOrigin> {
        state
            .origins
            .get(&self.key(destination))
            // Earlier versions recorded the physical path, including any .zst suffix.
            .or_else(|| state.origins.get(self.path.to_str()?))
            .or_else(|| {
                state
                    .origins
                    .get(codex_rollout_file::sibling(&self.path)?.to_str()?)
            })
            .filter(|o| o.storage_id == destination)
    }

    pub(super) fn remember(self, state: &mut LocalState, destination: &str, meta: &RemoteSession) {
        state.origins.insert(
            self.key(destination),
            SessionOrigin {
                storage_id: destination.into(),
                provider_id: meta.provider_id.clone(),
                session_id: meta.session_id.clone(),
                revision: meta.revision.clone(),
                parent: meta.parent.clone(),
                stamp: self.stamp,
                restored_content: self.restored_content,
            },
        );
    }
}

fn encode(
    session: LocalSession,
    source: &Source,
    origin: Option<SessionOrigin>,
) -> Result<(RemoteSession, Vec<u8>), String> {
    let mut archive = archive::capture(
        &session.provider_id,
        &session.session_id,
        &source.path,
        &source.root,
    )?;
    if let Some(origin) = &origin {
        archive.reidentify(&origin.provider_id, &origin.session_id)?;
    }
    let bytes = serde_json::to_vec(&archive).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err("Session archive exceeds 128 MiB".into());
    }
    let mut meta = archive.meta(digest(&bytes));
    // Only the actual predecessor of this local copy is a parent. The newest
    // entry on the device can be an unrelated fork of the same session.
    meta.parent = origin.and_then(|o| o.predecessor(&meta.revision));
    let file = std::fs::metadata(&source.path).map_err(|e| e.to_string())?;
    meta.size = file.len();
    meta.modified_at = file
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default();
    Ok((meta, bytes))
}

impl SessionOrigin {
    pub(super) fn predecessor(self, revision: &str) -> Option<String> {
        // An index may have rolled back while this source remained unchanged.
        let parent = if self.revision == revision {
            self.parent
        } else {
            Some(self.revision)
        };
        parent.filter(|p| valid_revision(p) && p != revision)
    }
}

pub(super) struct Batch<'a> {
    storage: &'a Storage,
    index: DeviceIndex,
    previous_directory: Vec<String>,
    initial: usize,
}

impl<'a> Batch<'a> {
    pub(super) fn new(storage: &'a Storage, index: DeviceIndex) -> Self {
        Self {
            storage,
            initial: index.entries.len(),
            index,
            previous_directory: Vec::new(),
        }
    }

    pub(super) async fn stage(
        &mut self,
        mut meta: RemoteSession,
        bytes: Vec<u8>,
    ) -> Result<RemoteSession, String> {
        let storage = self.storage;
        let index = &mut self.index;
        let existing_entry = index.entries.iter().find(|e| e.revision == meta.revision);
        if existing_entry.is_none() && index.entries.len() >= MAX_ENTRIES {
            return Err("This device's session index is full".into());
        }
        meta.device_id.clone_from(&index.device_id);
        let name = object_name(&meta)?;
        if let Some(existing) = storage.get(&name, MAX_TRANSFER_BYTES).await? {
            let key = storage.passphrase().to_owned();
            if blocking(move || Ok(digest(&sync_crypto::decrypt(&existing, &key)?))).await?
                != meta.revision
            {
                return Err("Remote session failed its integrity check".into());
            }
        } else {
            storage
                .put(
                    &name,
                    encrypt(bytes, storage.passphrase()).await?,
                    &mut self.previous_directory,
                )
                .await?;
        }
        // A manual re-upload can repair a missing object without rewriting the index.
        if let Some(entry) = existing_entry {
            return Ok(entry.clone());
        }
        index.entries.push(meta.clone());
        Ok(meta)
    }

    pub(super) async fn commit(mut self) -> Result<(), String> {
        let index = self.index;
        if index.entries.len() == self.initial {
            return Ok(());
        }
        let storage = self.storage;
        let name = format!("indexes/{}.bin", index.device_id);
        let key = storage.passphrase().to_owned();
        let bytes = blocking(move || {
            let bytes = serde_json::to_vec(&index).map_err(|e| e.to_string())?;
            if bytes.len() > MAX_INDEX_BYTES {
                return Err("Session index is too large".into());
            }
            sync_crypto::encrypt(&bytes, &key)
        })
        .await?;
        storage
            .put(&name, bytes, &mut self.previous_directory)
            .await
    }
}

pub async fn upload(backend: Backend, session: LocalSession) -> Result<RemoteSession, String> {
    require_provider(&session.provider_id)?;
    let storage = connect(backend)?;
    publish_batch(backend, &storage, vec![session], false)
        .await?
        .ok_or_else(|| "No session was published".into())
}

fn check_destination(backend: Backend, destination: &str, automatic: bool) -> Result<(), String> {
    if (automatic && !settings::get_session_cloud_sync().auto_upload)
        || connect(backend)?.identity() != destination
    {
        return Err("Session sync settings changed".into());
    }
    Ok(())
}

async fn publish_batch(
    backend: Backend,
    storage: &Storage,
    sessions: Vec<LocalSession>,
    automatic: bool,
) -> Result<Option<RemoteSession>, String> {
    let _guard = LOCK.lock().await;
    let destination = storage.identity();
    check_destination(backend, &destination, automatic)?;
    let mut state = blocking(local_state).await?;
    let mut batch: Option<Batch> = None;
    let mut published = None;
    let mut uploaded = 0;
    let mut changed = false;
    for session in sessions {
        check_destination(backend, &destination, automatic)?;
        require_provider(&session.provider_id)?;
        let provider = session.provider_id.clone();
        let path = session.source_path.clone();
        let prepared = async {
            let source = blocking(move || Source::read(&provider, &path)).await?;
            let origin = source.origin(&state, &destination).cloned();
            if automatic && origin.as_ref().is_some_and(|o| o.stamp == source.stamp) {
                return Ok(None);
            }
            let saved = origin
                .as_ref()
                .filter(|_| automatic)
                .and_then(|o| o.restored_content.clone());
            let (source, unchanged) = if let Some(saved) = saved {
                blocking(move || {
                    let matches = source.content_hash()? == saved;
                    Ok((source, matches))
                })
                .await?
            } else {
                (source, false)
            };
            if unchanged {
                if let Some(saved) = state.origins.get_mut(&source.key(&destination)) {
                    saved.stamp = source.stamp;
                    changed = true;
                }
                return Ok(None);
            }
            blocking(move || {
                let (meta, bytes) = encode(session, &source, origin)?;
                Ok(Some((source, meta, bytes)))
            })
            .await
        }
        .await;
        match prepared {
            Ok(Some((source, meta, bytes))) => {
                check_destination(backend, &destination, automatic)?;
                require_provider(&meta.provider_id)?;
                let batch = match &mut batch {
                    Some(batch) => batch,
                    None => batch.insert(Batch::new(
                        storage,
                        own_index(storage, &state.device_id).await?,
                    )),
                };
                let result = batch.stage(meta, bytes).await?;
                source.remember(&mut state, &destination, &result);
                published = Some(result);
                uploaded += 1;
                if automatic && (batch.index.entries.len() >= MAX_ENTRIES || uploaded == 8) {
                    break;
                }
            }
            Ok(None) => {}
            Err(error) if automatic => log::debug!("[SessionSync] Skipped a session: {error}"),
            Err(error) => return Err(error),
        }
    }
    if let Some(batch) = batch {
        check_destination(backend, &destination, automatic)?;
        batch.commit().await?;
        changed = true;
    }
    if changed {
        blocking(move || save_local_state(&state)).await?;
    }
    Ok(published)
}

fn pending_uploads(state: &LocalState, destination: &str) -> Vec<LocalSession> {
    let mut sessions = Vec::new();
    if Feature::Sessions.enabled_for(&AppType::Codex) {
        sessions.extend(providers::codex::scan_sessions());
    }
    if Feature::Sessions.enabled_for(&AppType::Claude) {
        sessions.extend(providers::claude::scan_sessions());
    }
    sessions.sort_unstable_by_key(|s| std::cmp::Reverse(s.last_active_at.or(s.created_at)));
    sessions
        .into_iter()
        .filter_map(|s| {
            let path = s.source_path?;
            let source = Source::read(&s.provider_id, &path).ok()?;
            if source
                .origin(state, destination)
                .is_some_and(|o| o.stamp == source.stamp)
            {
                return None;
            }
            Some(LocalSession {
                provider_id: s.provider_id,
                session_id: s.session_id,
                source_path: path,
            })
        })
        .collect()
}

async fn upload_changes(backend: Backend) -> Result<(), String> {
    let storage = connect(backend)?;
    let destination = storage.identity();
    let state = {
        let _guard = LOCK.lock().await;
        blocking(local_state).await?
    };
    let pending = blocking(move || Ok(pending_uploads(&state, &destination))).await?;
    if !pending.is_empty() {
        publish_batch(backend, &storage, pending, true).await?;
    }
    Ok(())
}

pub fn start_worker() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    tauri::async_runtime::spawn(async {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let options = settings::get_session_cloud_sync();
            if options.enabled && options.auto_upload && Feature::Sessions.enabled() {
                if let Err(error) = upload_changes(options.backend).await {
                    log::warn!("[SessionSync] Automatic upload stopped: {error}");
                    tokio::time::sleep(std::time::Duration::from_secs(240)).await;
                }
            }
        }
    });
}
