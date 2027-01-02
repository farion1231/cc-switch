//! WebDAV v2 sync protocol layer with DB compatibility subdirectories.
//!
//! Implements manifest-based synchronization on top of the HTTP transport
//! primitives in [`super::webdav`]. Artifact set: `db.sql` + `skills.zip`.

use std::collections::BTreeMap;

use chrono::Utc;
use serde_json::Value;

use crate::error::AppError;
use crate::services::webdav::{
    auth_from_credentials, build_remote_url, ensure_remote_directories, get_bytes, head_etag,
    path_segments, put_bytes, test_connection, WebDavAuth,
};
use crate::settings::{update_webdav_sync_status, WebDavSyncSettings, WebDavSyncStatus};

use super::sync_protocol::{
    apply_snapshot, artifact_key, build_local_snapshot, decrypt_artifact_from_download,
    effective_db_compat_version, encrypt_artifact_for_upload, inspect_remote_encryption, localized,
    persist_sync_success_best_effort, publish, sha256_hex, validate_artifact_size_limit,
    validate_download_against_remote_encryption, validate_manifest_compat,
    validate_upload_against_remote_encryption, verify_artifact, ArtifactMeta, KnownGeneration,
    PreviousManifest, Publication, PutCondition, PutError, RemoteLayout, SnapshotRemote,
    SyncManifest, DB_COMPAT_VERSION, MAX_MANIFEST_BYTES, MAX_SYNC_DOWNLOAD_BYTES, PROTOCOL_VERSION,
    REMOTE_DB_SQL, REMOTE_MANIFEST, REMOTE_SKILLS_ZIP,
};

#[cfg(test)]
pub(crate) fn sync_mutex() -> &'static tokio::sync::Mutex<()> {
    super::sync_protocol::sync_mutex()
}

pub(crate) mod archive;

/// Content type for the manifest PUT. Some WebDAV servers (e.g. CSTCloud
/// Data Capsule) reject multi-line bodies sent as `application/json` with a
/// size-mismatch 500, while accepting the same bytes as a generic binary.
/// The bytes are unchanged, so readers of any version are unaffected.
const MANIFEST_CONTENT_TYPE: &str = "application/octet-stream";

struct RemoteSnapshot {
    layout: RemoteLayout,
    manifest: SyncManifest,
    manifest_bytes: Vec<u8>,
    manifest_etag: Option<String>,
}
// ─── Public API ──────────────────────────────────────────────

/// Check WebDAV connectivity and ensure remote directory structure.
pub async fn check_connection(settings: &WebDavSyncSettings) -> Result<(), AppError> {
    settings.validate()?;
    let auth = auth_for(settings);
    test_connection(&settings.base_url, &auth).await?;
    let dir_segs = remote_dir_segments(settings, RemoteLayout::Current);
    ensure_remote_directories(&settings.base_url, &dir_segs, &auth).await?;
    Ok(())
}

/// Upload local snapshot (db + skills) to remote.
pub async fn upload(
    db: &crate::database::Database,
    settings: &mut WebDavSyncSettings,
    allow_plaintext_overwrite: bool,
) -> Result<Value, AppError> {
    settings.validate()?;
    let auth = auth_for(settings);
    let enc_key = settings.encryption_key.trim();

    // Check existing remote manifest before writing anything so a device without
    // the key (or with a mismatched key) never overwrites an encrypted snapshot.
    let existing_remote = fetch_remote_snapshot(settings, &auth, RemoteLayout::Current).await?;
    validate_upload_against_remote_encryption(
        existing_remote.as_ref().map(|s| &s.manifest),
        enc_key,
        allow_plaintext_overwrite,
    )?;

    let dir_segs = remote_dir_segments(settings, RemoteLayout::Current);
    ensure_remote_directories(&settings.base_url, &dir_segs, &auth).await?;

    let snapshot =
        build_local_snapshot(db, enc_key, existing_remote.as_ref().map(|s| &s.manifest))?;

    // Optionally encrypt artifacts before upload (content type becomes opaque
    // binary when encryption is active).
    let (db_bytes, db_mime) =
        encrypt_artifact_for_upload(snapshot.db_sql, "application/sql", enc_key)?;
    let (skills_bytes, skills_mime) =
        encrypt_artifact_for_upload(snapshot.skills_zip, "application/zip", enc_key)?;

    let remote = WebDavRemote {
        settings: settings.clone(),
        auth: auth.clone(),
    };
    let publication = Publication {
        generation: snapshot.generation,
        encrypted: !enc_key.is_empty(),
        artifacts: [(db_bytes, db_mime), (skills_bytes, skills_mime)],
        manifest_bytes: snapshot.manifest_bytes,
        previous: existing_remote.as_ref().map(|remote| PreviousManifest {
            manifest: &remote.manifest,
            bytes: &remote.manifest_bytes,
            etag: remote.manifest_etag.as_deref(),
        }),
    };
    let mut known = settings.status.known_generations.clone();
    let published = publish(&remote, publication, &mut known).await;
    settings.status.known_generations = known;
    let warning = published?;

    let manifest_url = remote_file_url(settings, RemoteLayout::Current, REMOTE_MANIFEST)?;
    // Fetch etag (best-effort, don't fail the upload)
    let etag = match head_etag(&manifest_url, &auth).await {
        Ok(e) => e,
        Err(e) => {
            log::debug!("[WebDAV] Failed to fetch ETag after upload: {e}");
            None
        }
    };

    let _persisted = persist_sync_success_best_effort(
        settings,
        snapshot.manifest_hash,
        etag,
        persist_sync_success,
    );
    let mut result = serde_json::json!({ "status": "uploaded" });
    if let Some(warning) = warning {
        result["warning"] = warning.into();
    }
    Ok(result)
}

/// Download remote snapshot and apply to local database + skills.
pub async fn download(
    db: &crate::database::Database,
    settings: &mut WebDavSyncSettings,
) -> Result<Value, AppError> {
    settings.validate()?;
    let auth = auth_for(settings);
    let snapshot = find_remote_snapshot(settings, &auth)
        .await?
        .ok_or_else(|| {
            localized(
                "webdav.sync.remote_empty",
                "远端没有可下载的同步数据",
                "No downloadable sync data found on the remote.",
            )
        })?;

    validate_manifest_compat(&snapshot.manifest, snapshot.layout)?;
    validate_download_against_remote_encryption(
        &snapshot.manifest,
        settings.encryption_key.trim(),
    )?;

    // Download and verify artifacts
    let db_sql = download_and_verify(
        settings,
        &auth,
        snapshot.layout,
        REMOTE_DB_SQL,
        &snapshot.manifest.artifacts,
        snapshot.manifest.generation,
    )
    .await?;
    let skills_zip = download_and_verify(
        settings,
        &auth,
        snapshot.layout,
        REMOTE_SKILLS_ZIP,
        &snapshot.manifest.artifacts,
        snapshot.manifest.generation,
    )
    .await?;

    // Apply snapshot
    apply_snapshot(db, &db_sql, &skills_zip)?;

    let manifest_hash = sha256_hex(&snapshot.manifest_bytes);
    let _persisted = persist_sync_success_best_effort(
        settings,
        manifest_hash,
        snapshot.manifest_etag,
        persist_sync_success,
    );
    Ok(serde_json::json!({
        "status": "downloaded",
        "sourceLayout": snapshot.layout.as_str(),
        "sourcePath": remote_dir_display(settings, snapshot.layout),
    }))
}

/// Fetch remote manifest info without downloading artifacts.
pub async fn fetch_remote_info(settings: &WebDavSyncSettings) -> Result<Option<Value>, AppError> {
    settings.validate()?;
    let auth = auth_for(settings);
    let Some(snapshot) = find_remote_snapshot(settings, &auth).await? else {
        return Ok(None);
    };
    let compatible = validate_manifest_compat(&snapshot.manifest, snapshot.layout).is_ok();
    let db_compat_version = effective_db_compat_version(&snapshot.manifest, snapshot.layout);
    let encryption_status =
        inspect_remote_encryption(Some(&snapshot.manifest), settings.encryption_key.trim());

    let payload = serde_json::json!({
        "deviceName": snapshot.manifest.device_name,
        "createdAt": snapshot.manifest.created_at,
        "snapshotId": snapshot.manifest.snapshot_id,
        "version": snapshot.manifest.version,
        "protocolVersion": snapshot.manifest.version,
        "dbCompatVersion": db_compat_version,
        "compatible": compatible,
        "artifacts": snapshot.manifest.artifacts.keys().collect::<Vec<_>>(),
        "artifactSizes": snapshot.manifest.artifacts.iter().map(|(name, meta)| (name, meta.size)).collect::<BTreeMap<_, _>>(),
        "layout": snapshot.layout.as_str(),
        "remotePath": remote_dir_display(settings, snapshot.layout),
        "encrypted": snapshot.manifest.encryption.is_some(),
        "encryptionStatus": encryption_status.as_str(),
    });

    Ok(Some(payload))
}

// ─── Publishing ──────────────────────────────────────────────

/// Owns its settings so the caller can update the sync status meanwhile.
struct WebDavRemote {
    settings: WebDavSyncSettings,
    auth: WebDavAuth,
}

impl SnapshotRemote for WebDavRemote {
    const NAME: &'static str = "WebDAV";
    const MANIFEST_CONTENT_TYPE: &'static str = MANIFEST_CONTENT_TYPE;

    async fn put(
        &self,
        name: &str,
        bytes: bytes::Bytes,
        content_type: &str,
        condition: PutCondition<'_>,
    ) -> Result<(), PutError> {
        let url = remote_file_url(&self.settings, RemoteLayout::Current, name)?;
        put_bytes(&url, &self.auth, bytes, content_type, condition).await
    }

    async fn get_manifest(&self) -> Result<Option<Vec<u8>>, AppError> {
        let url = remote_file_url(&self.settings, RemoteLayout::Current, REMOTE_MANIFEST)?;
        let found = get_bytes(&url, &self.auth, MAX_MANIFEST_BYTES).await?;
        Ok(found.map(|(bytes, _)| bytes))
    }

    async fn delete(&self, name: &str) -> Result<(), AppError> {
        let url = remote_file_url(&self.settings, RemoteLayout::Current, name)?;
        super::webdav::delete_artifact(&url, &self.auth).await
    }

    async fn list(&self) -> Result<String, AppError> {
        let url = remote_file_url(&self.settings, RemoteLayout::Current, "")?;
        super::webdav::list_directory(&url, &self.auth).await
    }

    async fn read_start(&self, name: &str, len: usize) -> Result<Option<Vec<u8>>, AppError> {
        let url = remote_file_url(&self.settings, RemoteLayout::Current, name)?;
        super::webdav::get_start(&url, &self.auth, len).await
    }

    fn save_known(&self, known: &[KnownGeneration]) {
        let mut status = self.settings.status.clone();
        status.known_generations = known.to_vec();
        if let Err(err) = update_webdav_sync_status(status) {
            log::warn!("[WebDAV] Failed to record remote generations: {err}");
        }
    }
}

// ─── Sync status persistence ─────────────────────────────────

fn persist_sync_success(
    settings: &mut WebDavSyncSettings,
    manifest_hash: String,
    etag: Option<String>,
) -> Result<(), AppError> {
    let status = WebDavSyncStatus {
        last_sync_at: Some(Utc::now().timestamp()),
        last_error: None,
        last_error_source: None,
        last_local_manifest_hash: Some(manifest_hash.clone()),
        last_remote_manifest_hash: Some(manifest_hash),
        last_remote_etag: etag,
        known_generations: settings.status.known_generations.clone(),
    };
    settings.status = status.clone();
    update_webdav_sync_status(status)
}

async fn find_remote_snapshot(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
) -> Result<Option<RemoteSnapshot>, AppError> {
    if let Some(snapshot) = fetch_remote_snapshot(settings, auth, RemoteLayout::Current).await? {
        return Ok(Some(snapshot));
    }
    fetch_remote_snapshot(settings, auth, RemoteLayout::Legacy).await
}

async fn fetch_remote_snapshot(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    layout: RemoteLayout,
) -> Result<Option<RemoteSnapshot>, AppError> {
    let manifest_url = remote_file_url(settings, layout, REMOTE_MANIFEST)?;
    let Some((manifest_bytes, manifest_etag)) =
        get_bytes(&manifest_url, auth, MAX_MANIFEST_BYTES).await?
    else {
        return Ok(None);
    };

    let manifest: SyncManifest =
        serde_json::from_slice(&manifest_bytes).map_err(|e| AppError::Json {
            path: REMOTE_MANIFEST.to_string(),
            source: e,
        })?;

    Ok(Some(RemoteSnapshot {
        layout,
        manifest,
        manifest_bytes,
        manifest_etag,
    }))
}
// ─── Download & verify ───────────────────────────────────────

async fn download_and_verify(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    layout: RemoteLayout,
    artifact_name: &str,
    artifacts: &BTreeMap<String, ArtifactMeta>,
    generation: Option<uuid::Uuid>,
) -> Result<Vec<u8>, AppError> {
    let meta = artifacts.get(artifact_name).ok_or_else(|| {
        localized(
            "webdav.sync.manifest_missing_artifact",
            format!("manifest 中缺少 artifact: {artifact_name}"),
            format!("Manifest missing artifact: {artifact_name}"),
        )
    })?;
    validate_artifact_size_limit(artifact_name, meta.size)?;

    let url = remote_file_url(settings, layout, &artifact_key(generation, artifact_name))?;
    let (bytes, _) = get_bytes(&url, auth, MAX_SYNC_DOWNLOAD_BYTES)
        .await?
        .ok_or_else(|| {
            localized(
                "webdav.sync.remote_missing_artifact",
                format!("远端缺少 artifact 文件: {artifact_name}"),
                format!("Remote artifact file missing: {artifact_name}"),
            )
        })?;

    // Decrypt if encrypted and key is configured
    let bytes =
        decrypt_artifact_from_download(bytes, settings.encryption_key.trim(), artifact_name)?;

    verify_artifact(&bytes, artifact_name, meta)?;
    Ok(bytes)
}

// ─── Remote path helpers ─────────────────────────────────────

fn remote_dir_segments(settings: &WebDavSyncSettings, layout: RemoteLayout) -> Vec<String> {
    let mut segs = Vec::new();
    segs.extend(path_segments(&settings.remote_root).map(str::to_string));
    segs.push(format!("v{PROTOCOL_VERSION}"));
    if layout == RemoteLayout::Current {
        segs.push(format!("db-v{DB_COMPAT_VERSION}"));
    }
    segs.extend(path_segments(&settings.profile).map(str::to_string));
    segs
}

fn remote_file_url(
    settings: &WebDavSyncSettings,
    layout: RemoteLayout,
    file_name: &str,
) -> Result<String, AppError> {
    let mut segs = remote_dir_segments(settings, layout);
    segs.extend(path_segments(file_name).map(str::to_string));
    build_remote_url(&settings.base_url, &segs)
}

fn remote_dir_display(settings: &WebDavSyncSettings, layout: RemoteLayout) -> String {
    let segs = remote_dir_segments(settings, layout);
    format!("/{}", segs.join("/"))
}

fn auth_for(settings: &WebDavSyncSettings) -> WebDavAuth {
    auth_from_credentials(&settings.username, &settings.password)
}

// ─── Tests ───────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_dir_segments_uses_current_layout() {
        let settings = WebDavSyncSettings {
            remote_root: "cc-switch-sync".to_string(),
            profile: "default".to_string(),
            ..WebDavSyncSettings::default()
        };
        let segs = remote_dir_segments(&settings, RemoteLayout::Current);
        assert_eq!(segs, vec!["cc-switch-sync", "v2", "db-v6", "default"]);
    }

    #[test]
    fn remote_dir_segments_uses_legacy_layout() {
        let settings = WebDavSyncSettings {
            remote_root: "cc-switch-sync".to_string(),
            profile: "default".to_string(),
            ..WebDavSyncSettings::default()
        };
        let segs = remote_dir_segments(&settings, RemoteLayout::Legacy);
        assert_eq!(segs, vec!["cc-switch-sync", "v2", "default"]);
    }
}
