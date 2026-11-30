//! Opt-in, manual session handoff, separate from configuration cloud sync.
//! Every revision is immutable; restoring always creates a new native session.
mod archive;
mod crypto;
mod transport;

use serde::{Deserialize, Serialize};

use crate::settings::{self, WebDavSyncSettings};
use crypto::SessionKey;
use transport::SessionStorage;

const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSession {
    pub revision: String,
    pub provider_id: String,
    pub session_id: String,
    pub title: Option<String>,
    pub project_dir: String,
    pub created_at: i64,
}

fn storage_settings() -> Result<WebDavSyncSettings, String> {
    let settings = settings::get_webdav_sync_settings()
        .ok_or("Configure WebDAV in Settings before syncing sessions")?;
    settings.validate().map_err(|e| e.to_string())?;
    Ok(settings)
}

async fn connect(passphrase: &str) -> Result<(SessionStorage, SessionKey), String> {
    if passphrase.chars().count() < 12 {
        return Err("Use a shared session passphrase of at least 12 characters".into());
    }
    let storage = SessionStorage::new(storage_settings()?)?;
    let salt = storage.salt().await?;
    let passphrase = passphrase.to_string();
    let key = tauri::async_runtime::spawn_blocking(move || SessionKey::derive(&passphrase, &salt))
        .await
        .map_err(|e| e.to_string())??;
    storage.verify_key(&key).await?;
    Ok((storage, key))
}

pub async fn upload(
    provider_id: String,
    session_id: String,
    source_path: String,
    passphrase: String,
) -> Result<RemoteSession, String> {
    let archive = tauri::async_runtime::spawn_blocking(move || {
        archive::capture(&provider_id, &session_id, &source_path)
    })
    .await
    .map_err(|e| e.to_string())??;
    let (storage, key) = connect(&passphrase).await?;
    let revisions = storage.revisions().await?;
    if revisions.len() >= 200 {
        return Err(
            "This session library has reached 200 revisions. Use another WebDAV profile".into(),
        );
    }
    let bytes = serde_json::to_vec(&archive).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err("Session archive exceeds 128 MiB".into());
    }
    let revision = super::sync_protocol::sha256_hex(&bytes);
    let encrypted = key.seal(&bytes)?;
    storage.put(&revision, encrypted).await?;
    // Verify the stored object, including servers that ignore conditional PUTs.
    let stored = key.open(&storage.get(&revision).await?)?;
    if stored != bytes {
        return Err("Remote session failed its integrity check".into());
    }
    Ok(archive.meta(revision))
}

pub async fn list(passphrase: String) -> Result<Vec<RemoteSession>, String> {
    let (storage, key) = connect(&passphrase).await?;
    let mut sessions = Vec::new();
    for revision in storage.revisions().await? {
        let bytes = key.open(&storage.get(&revision).await?)?;
        let archive = archive::decode(&bytes, &revision)?;
        sessions.push(archive.meta(revision));
    }
    sessions.sort_by_key(|session| std::cmp::Reverse(session.created_at));
    Ok(sessions)
}

pub async fn restore(
    revision: String,
    project_dir: String,
    passphrase: String,
) -> Result<String, String> {
    transport::validate_revision(&revision)?;
    let (storage, key) = connect(&passphrase).await?;
    let bytes = key.open(&storage.get(&revision).await?)?;
    let archive = archive::decode(&bytes, &revision)?;
    tauri::async_runtime::spawn_blocking(move || archive::restore(archive, &project_dir))
        .await
        .map_err(|e| e.to_string())?
}
