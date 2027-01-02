//! S3 v2 sync protocol layer.
//!
//! Implements manifest-based synchronization on top of the S3 transport
//! primitives in [`super::s3`]. Artifact set: `db.sql` + `skills.zip`.

use std::collections::BTreeMap;

use chrono::Utc;
use serde_json::Value;

use crate::error::AppError;
use crate::services::s3::{self, S3Credentials};
use crate::settings::{update_s3_sync_status, S3SyncSettings, WebDavSyncStatus};

use super::sync_protocol::{
    apply_snapshot, artifact_key, build_local_snapshot, decrypt_artifact_from_download,
    encrypt_artifact_for_upload, inspect_remote_encryption, localized,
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

// ─── Public API ──────────────────────────────────────────────

/// Check S3 connectivity by issuing a HEAD request against the bucket.
pub async fn check_connection(settings: &S3SyncSettings) -> Result<(), AppError> {
    settings.validate()?;
    let creds = creds_for(settings);
    s3::test_connection(&creds).await
}

/// Upload local snapshot (db + skills) to remote S3.
pub async fn upload(
    db: &crate::database::Database,
    settings: &mut S3SyncSettings,
    allow_plaintext_overwrite: bool,
) -> Result<Value, AppError> {
    settings.validate()?;
    let creds = creds_for(settings);
    let enc_key = settings.encryption_key.trim();

    // Check existing remote manifest before uploading so a device without
    // the key (or with a mismatched key) never overwrites an encrypted snapshot.
    let manifest_key = s3_key(settings, REMOTE_MANIFEST);
    let existing: Option<(SyncManifest, Vec<u8>, Option<String>)> =
        match s3::get_object(&creds, &manifest_key, MAX_MANIFEST_BYTES).await? {
            Some((bytes, etag)) => {
                let manifest = serde_json::from_slice(&bytes).map_err(|e| AppError::Json {
                    path: REMOTE_MANIFEST.to_string(),
                    source: e,
                })?;
                Some((manifest, bytes, etag))
            }
            None => None,
        };
    let existing_manifest = existing.as_ref().map(|(manifest, ..)| manifest);
    validate_upload_against_remote_encryption(
        existing_manifest,
        enc_key,
        allow_plaintext_overwrite,
    )?;

    let snapshot = build_local_snapshot(db, enc_key, existing_manifest)?;

    // Optionally encrypt artifacts before upload (content type becomes opaque
    // binary when encryption is active).
    let (db_bytes, db_mime) =
        encrypt_artifact_for_upload(snapshot.db_sql, "application/sql", enc_key)?;
    let (skills_bytes, skills_mime) =
        encrypt_artifact_for_upload(snapshot.skills_zip, "application/zip", enc_key)?;

    let remote = S3Remote {
        settings: settings.clone(),
        creds: creds_for(settings),
    };
    let publication = Publication {
        generation: snapshot.generation,
        encrypted: !enc_key.is_empty(),
        artifacts: [(db_bytes, db_mime), (skills_bytes, skills_mime)],
        manifest_bytes: snapshot.manifest_bytes,
        previous: existing
            .as_ref()
            .map(|(manifest, bytes, etag)| PreviousManifest {
                manifest,
                bytes,
                etag: etag.as_deref(),
            }),
    };
    let mut known = settings.status.known_generations.clone();
    let published = publish(&remote, publication, &mut known).await;
    settings.status.known_generations = known;
    let warning = published?;

    // Fetch etag (best-effort, don't fail the upload)
    let etag = match s3::head_object(&creds, &manifest_key).await {
        Ok(e) => e,
        Err(e) => {
            log::debug!("[S3] Failed to fetch ETag after upload: {e}");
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
    settings: &mut S3SyncSettings,
) -> Result<Value, AppError> {
    settings.validate()?;
    let creds = creds_for(settings);

    let manifest_key = s3_key(settings, REMOTE_MANIFEST);
    let (manifest_bytes, etag) = s3::get_object(&creds, &manifest_key, MAX_MANIFEST_BYTES)
        .await?
        .ok_or_else(|| {
            localized(
                "s3.sync.remote_empty",
                "远端没有可下载的同步数据",
                "No downloadable sync data found on the remote.",
            )
        })?;

    let manifest: SyncManifest =
        serde_json::from_slice(&manifest_bytes).map_err(|e| AppError::Json {
            path: REMOTE_MANIFEST.to_string(),
            source: e,
        })?;

    validate_manifest_compat(&manifest, RemoteLayout::Current)?;
    validate_download_against_remote_encryption(&manifest, settings.encryption_key.trim())?;

    // Download and verify artifacts
    let db_sql = download_and_verify(
        settings,
        &creds,
        REMOTE_DB_SQL,
        &manifest.artifacts,
        manifest.generation,
    )
    .await?;
    let skills_zip = download_and_verify(
        settings,
        &creds,
        REMOTE_SKILLS_ZIP,
        &manifest.artifacts,
        manifest.generation,
    )
    .await?;

    // Apply snapshot
    apply_snapshot(db, &db_sql, &skills_zip)?;

    let manifest_hash = sha256_hex(&manifest_bytes);
    let _persisted =
        persist_sync_success_best_effort(settings, manifest_hash, etag, persist_sync_success);
    Ok(serde_json::json!({ "status": "downloaded" }))
}

/// Fetch remote manifest info without downloading artifacts.
pub async fn fetch_remote_info(settings: &S3SyncSettings) -> Result<Option<Value>, AppError> {
    settings.validate()?;
    let creds = creds_for(settings);
    let manifest_key = s3_key(settings, REMOTE_MANIFEST);

    let Some((bytes, _)) = s3::get_object(&creds, &manifest_key, MAX_MANIFEST_BYTES).await? else {
        return Ok(None);
    };

    let manifest: SyncManifest = serde_json::from_slice(&bytes).map_err(|e| AppError::Json {
        path: REMOTE_MANIFEST.to_string(),
        source: e,
    })?;

    let compatible = validate_manifest_compat(&manifest, RemoteLayout::Current).is_ok();
    let encryption_status =
        inspect_remote_encryption(Some(&manifest), settings.encryption_key.trim());

    let payload = serde_json::json!({
        "deviceName": manifest.device_name,
        "createdAt": manifest.created_at,
        "snapshotId": manifest.snapshot_id,
        "version": manifest.version,
        "protocolVersion": manifest.version,
        "dbCompatVersion": manifest.db_compat_version,
        "compatible": compatible,
        "artifacts": manifest.artifacts.keys().collect::<Vec<_>>(),
        "artifactSizes": manifest.artifacts.iter().map(|(name, meta)| (name, meta.size)).collect::<BTreeMap<_, _>>(),
        "layout": RemoteLayout::Current.as_str(),
        "remotePath": s3_dir_display(settings),
        "encrypted": manifest.encryption.is_some(),
        "encryptionStatus": encryption_status.as_str(),
    });

    Ok(Some(payload))
}

// ─── Publishing ──────────────────────────────────────────────

/// Owns its settings so the caller can update the sync status meanwhile.
struct S3Remote {
    settings: S3SyncSettings,
    creds: S3Credentials,
}

impl SnapshotRemote for S3Remote {
    const NAME: &'static str = "S3";
    const MANIFEST_CONTENT_TYPE: &'static str = "application/json";

    async fn put(
        &self,
        name: &str,
        bytes: bytes::Bytes,
        content_type: &str,
        condition: PutCondition<'_>,
    ) -> Result<(), PutError> {
        let key = s3_key(&self.settings, name);
        s3::put_object(&self.creds, &key, bytes, content_type, condition).await
    }

    async fn get_manifest(&self) -> Result<Option<Vec<u8>>, AppError> {
        let key = s3_key(&self.settings, REMOTE_MANIFEST);
        let found = s3::get_object(&self.creds, &key, MAX_MANIFEST_BYTES).await?;
        Ok(found.map(|(bytes, _)| bytes))
    }

    async fn delete(&self, name: &str) -> Result<(), AppError> {
        s3::delete_artifact(&self.creds, &s3_key(&self.settings, name)).await
    }

    async fn list(&self) -> Result<String, AppError> {
        s3::list_objects(&self.creds, &s3_key(&self.settings, "")).await
    }

    async fn read_start(&self, name: &str, len: usize) -> Result<Option<Vec<u8>>, AppError> {
        s3::get_start(&self.creds, &s3_key(&self.settings, name), len).await
    }

    fn save_known(&self, known: &[KnownGeneration]) {
        let mut status = self.settings.status.clone();
        status.known_generations = known.to_vec();
        if let Err(err) = update_s3_sync_status(status) {
            log::warn!("[S3] Failed to record remote generations: {err}");
        }
    }
}

// ─── Sync status persistence ─────────────────────────────────

fn persist_sync_success(
    settings: &mut S3SyncSettings,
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
    update_s3_sync_status(status)
}

// ─── Download & verify ───────────────────────────────────────

async fn download_and_verify(
    settings: &S3SyncSettings,
    creds: &S3Credentials,
    artifact_name: &str,
    artifacts: &BTreeMap<String, ArtifactMeta>,
    generation: Option<uuid::Uuid>,
) -> Result<Vec<u8>, AppError> {
    let meta = artifacts.get(artifact_name).ok_or_else(|| {
        localized(
            "s3.sync.manifest_missing_artifact",
            format!("manifest 中缺少 artifact: {artifact_name}"),
            format!("Manifest missing artifact: {artifact_name}"),
        )
    })?;
    validate_artifact_size_limit(artifact_name, meta.size)?;

    let key = s3_key(settings, &artifact_key(generation, artifact_name));
    let (bytes, _) = s3::get_object(creds, &key, MAX_SYNC_DOWNLOAD_BYTES)
        .await?
        .ok_or_else(|| {
            localized(
                "s3.sync.remote_missing_artifact",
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

// ─── S3 key helpers ──────────────────────────────────────────

/// Build the S3 object key for a given artifact.
///
/// Format: `{remote_root}/v{PROTOCOL_VERSION}/db-v{DB_COMPAT_VERSION}/{profile}/{artifact}`
/// Example: `cc-switch-sync/v2/db-v6/default/manifest.json`
fn s3_key(settings: &S3SyncSettings, artifact: &str) -> String {
    format!(
        "{}/v{}/db-v{}/{}/{}",
        settings.remote_root, PROTOCOL_VERSION, DB_COMPAT_VERSION, settings.profile, artifact
    )
}

fn s3_dir_display(settings: &S3SyncSettings) -> String {
    format!(
        "{}/v{}/db-v{}/{}",
        settings.remote_root, PROTOCOL_VERSION, DB_COMPAT_VERSION, settings.profile
    )
}

fn creds_for(settings: &S3SyncSettings) -> S3Credentials {
    S3Credentials {
        access_key_id: settings.access_key_id.clone(),
        secret_access_key: settings.secret_access_key.clone(),
        region: settings.region.clone(),
        bucket: settings.bucket.clone(),
        endpoint: settings.endpoint.clone(),
    }
}

// ─── Tests ───────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn test_settings() -> S3SyncSettings {
        S3SyncSettings {
            remote_root: "cc-switch-sync".to_string(),
            profile: "default".to_string(),
            ..S3SyncSettings::default()
        }
    }

    #[test]
    fn s3_key_uses_v2_and_correct_format() {
        let settings = test_settings();
        let key = s3_key(&settings, "manifest.json");
        assert_eq!(key, "cc-switch-sync/v2/db-v6/default/manifest.json");
    }

    #[test]
    fn s3_key_with_custom_profile() {
        let settings = S3SyncSettings {
            remote_root: "my-root".to_string(),
            profile: "work".to_string(),
            ..S3SyncSettings::default()
        };
        assert_eq!(s3_key(&settings, "db.sql"), "my-root/v2/db-v6/work/db.sql");
    }

    #[test]
    fn s3_key_matches_expected_pattern() {
        let settings = test_settings();
        let key = s3_key(&settings, "skills.zip");
        // Should follow {remote_root}/v{version}/db-v{db}/{profile}/{artifact}
        let parts: Vec<&str> = key.splitn(5, '/').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0], "cc-switch-sync");
        assert_eq!(parts[1], "v2");
        assert_eq!(parts[2], "db-v6");
        assert_eq!(parts[3], "default");
        assert_eq!(parts[4], "skills.zip");
    }

    #[test]
    fn sync_mutex_is_singleton() {
        let m1 = sync_mutex();
        let m2 = sync_mutex();
        assert!(
            std::ptr::eq(m1, m2),
            "sync_mutex must return the same instance"
        );
    }

    #[test]
    fn creds_for_maps_all_fields() {
        let settings = S3SyncSettings {
            access_key_id: "AKID".to_string(),
            secret_access_key: "SECRET".to_string(),
            region: "us-west-2".to_string(),
            bucket: "my-bucket".to_string(),
            endpoint: "minio.local:9000".to_string(),
            ..S3SyncSettings::default()
        };
        let creds = creds_for(&settings);
        assert_eq!(creds.access_key_id, "AKID");
        assert_eq!(creds.secret_access_key, "SECRET");
        assert_eq!(creds.region, "us-west-2");
        assert_eq!(creds.bucket, "my-bucket");
        assert_eq!(creds.endpoint, "minio.local:9000");
    }
}
