//! Three-way WebDAV synchronization with immutable snapshots and a conditional commit pointer.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::database::Database;
use crate::error::AppError;
use crate::settings::{update_webdav_sync_status, WebDavSyncSettings, WebDavSyncStatus};

use super::sync_crypto;
use super::sync_protocol::{
    decrypt_artifact_from_download, detect_system_device_name, encrypt_artifact_for_upload,
    inspect_remote_encryption, localized, sha256_hex, validate_artifact_size_limit,
    validate_download_against_remote_encryption, validate_upload_against_remote_encryption,
    verify_artifact, ArtifactMeta, SyncEncryptionMeta, SyncManifest, MAX_MANIFEST_BYTES,
    MAX_SYNC_DOWNLOAD_BYTES, PROTOCOL_FORMAT,
};
use super::webdav::{
    auth_from_credentials, build_remote_url, conditional_writes_unsupported,
    ensure_remote_directories, get_bytes, is_strong_etag, path_segments, put_bytes,
    put_bytes_conditional, test_connection, verify_conditional_writes, ConditionalPutResult,
    WebDavAuth,
};
use super::webdav_merge::{self, MergeResult, SyncDocument, SyncSnapshot};

mod blocks;

pub(crate) use super::webdav_merge::ResolutionRequest;

const VERSION: u32 = 4;
const LEGACY_VERSION: u32 = 3;
const CONFIG_FILE: &str = "config.json";
const SKILLS_FILE: &str = "skills.zip";
const SKILLS_INDEX_FILE: &str = "skills.index.json";
const MANIFEST_FILE: &str = "manifest.json";
const HEAD_FILE: &str = "head.json";
const MAX_ATTEMPTS: usize = 4;
const MAX_ANCESTORS: usize = 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Head {
    format: String,
    version: u32,
    snapshot_id: String,
    revision: u64,
    manifest_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(flatten)]
    common: SyncManifest,
    revision: u64,
    parent: Option<Head>,
}

struct Remote {
    head: Head,
    etag: String,
    manifest: Manifest,
    snapshot: Option<SyncSnapshot>,
    index: Option<blocks::Index>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Merge,
    Upload,
    Download,
}

pub(crate) fn scope_key(settings: &WebDavSyncSettings) -> Result<String, AppError> {
    let url = file_url(settings, HEAD_FILE)?;
    Ok(sha256_hex(
        format!("{}\n{}", url, settings.username.trim()).as_bytes(),
    ))
}

pub(crate) async fn check_connection(settings: &WebDavSyncSettings) -> Result<(), AppError> {
    settings.validate()?;
    let auth = auth(settings);
    test_connection(&settings.base_url, &auth).await?;
    ensure_remote_directories(&settings.base_url, &directory_segments(settings), &auth).await?;
    verify_server(settings, &auth).await
}

pub(crate) async fn synchronize(
    db: &Database,
    settings: &mut WebDavSyncSettings,
    resolution: Option<ResolutionRequest>,
) -> Result<Value, AppError> {
    synchronize_mode(db, settings, resolution, Mode::Merge, false).await
}

pub(crate) async fn overwrite_upload(
    db: &Database,
    settings: &mut WebDavSyncSettings,
    allow_plaintext_overwrite: bool,
) -> Result<Value, AppError> {
    synchronize_mode(db, settings, None, Mode::Upload, allow_plaintext_overwrite).await
}

pub(crate) async fn overwrite_download(
    db: &Database,
    settings: &mut WebDavSyncSettings,
) -> Result<Value, AppError> {
    synchronize_mode(db, settings, None, Mode::Download, false).await
}

async fn synchronize_mode(
    db: &Database,
    settings: &mut WebDavSyncSettings,
    mut resolution: Option<ResolutionRequest>,
    mode: Mode,
    allow_plaintext_overwrite: bool,
) -> Result<Value, AppError> {
    settings.validate()?;
    let scope = scope_key(settings)?;
    let auth = auth(settings);
    let mut applied = false;
    let mut changed = false;

    for attempt in 0..MAX_ATTEMPTS {
        let mut state = webdav_merge::load_state(db, &scope)?;
        if let Some(pending) = state
            .pending
            .as_ref()
            .filter(|pending| pending.remote_committed)
        {
            let result =
                webdav_merge::apply_transaction(db, &scope, &pending.id, resolution.as_ref())?;
            if !result.conflicts.is_empty() {
                return Ok(conflicts(result, applied));
            }
            applied = true;
            resolution = None;
            state = webdav_merge::load_state(db, &scope)?;
        }
        let observed = read_head(settings, &auth).await?;
        if state.pending.is_none() && mode == Mode::Merge {
            if let Some((head, etag)) = observed.as_ref() {
                if state.head.as_deref() == Some(head.snapshot_id.as_str()) {
                    let local = webdav_merge::capture_local(db)?;
                    if state
                        .baseline
                        .as_ref()
                        .is_some_and(|baseline| same_local_content(baseline, &local.document))
                    {
                        let manifest = read_manifest(settings, &auth, head).await?;
                        validate_encryption_metadata(
                            &manifest.common,
                            settings.encryption_key.trim(),
                        )?;
                        validate_download_against_remote_encryption(
                            &manifest.common,
                            settings.encryption_key.trim(),
                        )?;
                        if manifest.common.encryption.is_some()
                            != settings.encryption_key.trim().is_empty()
                        {
                            persist_success(settings, head, Some(etag.clone()));
                            return Ok(
                                json!({ "status": if changed || applied { "synced" } else { "unchanged" }, "applied": applied }),
                            );
                        }
                    }
                }
            }
        }
        if let Some(pending) = state.pending {
            if pending.remote_committed
                || is_committed(
                    settings,
                    &auth,
                    observed.as_ref().map(|(head, _)| head),
                    &pending.id,
                    state.head.as_deref(),
                )
                .await?
            {
                webdav_merge::mark_remote_committed(db, &scope, &pending.id)?;
                let result =
                    webdav_merge::apply_transaction(db, &scope, &pending.id, resolution.as_ref())?;
                if !result.conflicts.is_empty() {
                    return Ok(conflicts(result, applied));
                }
                applied = true;
                resolution = None;
            } else {
                webdav_merge::discard_prepared(db, &scope, &pending.id)?;
            }
        }

        let mut remote = read_remote_at_head_for_mode(
            settings,
            &auth,
            observed,
            mode,
            allow_plaintext_overwrite,
        )
        .await?;

        let state = webdav_merge::load_state(db, &scope)?;
        if remote.is_none() && state.head.is_some() && mode != Mode::Upload {
            return Err(localized(
                "webdav.sync.remote_disappeared",
                "远端版本入口已消失，已停止同步以保护本地数据。请检查同步路径或使用明确的覆盖上传。",
                "The remote version pointer disappeared. Sync stopped to protect local data. Check the path or explicitly overwrite the remote.",
            ));
        }
        let local = webdav_merge::capture_local(db)?;
        let legacy = if remote.is_none() && state.head.is_none() {
            super::webdav_sync::read_legacy_snapshot(settings).await?
        } else {
            None
        };
        let empty = empty_snapshot(&local)?;
        let remote_snapshot = remote
            .as_ref()
            .and_then(|r| r.snapshot.as_ref())
            .or(legacy.as_ref())
            .unwrap_or(&empty);
        if mode == Mode::Download && remote.is_none() && legacy.is_none() {
            return Err(localized(
                "webdav.sync.remote_empty",
                "远端没有可下载的同步数据",
                "No downloadable sync data found on the remote.",
            ));
        }
        let mut merged = match mode {
            Mode::Merge => webdav_merge::merge_documents(
                state.baseline.as_ref(),
                &local.document,
                &remote_snapshot.document,
                resolution.as_ref(),
            )?,
            Mode::Upload => webdav_merge::merge_documents(
                Some(&remote_snapshot.document),
                &local.document,
                &remote_snapshot.document,
                None,
            )?,
            Mode::Download => webdav_merge::merge_documents(
                Some(&local.document),
                &local.document,
                &remote_snapshot.document,
                None,
            )?,
        };
        if mode == Mode::Upload {
            if let Some(baseline) = state.baseline.as_ref() {
                merged = webdav_merge::merge_documents(
                    Some(baseline),
                    &merged.document,
                    baseline,
                    None,
                )?;
            }
        }
        if !merged.conflicts.is_empty() {
            webdav_merge::preview::cache(&merged, local, remote_snapshot.clone());
            return Ok(conflicts(merged, applied));
        }
        let target_document = if mode == Mode::Download {
            remote_snapshot.document.clone()
        } else {
            merged.document
        };
        let target = webdav_merge::assemble_snapshot(target_document, &local, remote_snapshot)?;
        let publish = remote.as_ref().is_none_or(|r| {
            mode != Mode::Download
                && (r
                    .snapshot
                    .as_ref()
                    .is_none_or(|snapshot| snapshot.document != target.document)
                    || r.manifest.common.encryption.is_some()
                        == settings.encryption_key.trim().is_empty())
        });
        if !publish
            && same_local_content(&local.document, &target.document)
            && state.baseline.as_ref() == Some(&target.document)
            && state.head.as_deref() == remote.as_ref().map(|r| r.head.snapshot_id.as_str())
        {
            let current = remote.as_ref().expect("existing remote checked above");
            persist_success(settings, &current.head, Some(current.etag.clone()));
            return Ok(
                json!({ "status": if changed || applied { "synced" } else { "unchanged" }, "applied": applied }),
            );
        }

        if publish {
            ensure_remote_directories(&settings.base_url, &directory_segments(settings), &auth)
                .await?;
            verify_server(settings, &auth).await?;
            let id = uuid::Uuid::new_v4().to_string();
            webdav_merge::prepare_transaction(db, &scope, &id, &local.document, &target)?;
            let parent = remote.as_ref().map(|r| r.head.clone());
            let previous_index = remote
                .as_ref()
                .filter(|remote| {
                    remote.manifest.common.encryption.is_some()
                        != settings.encryption_key.trim().is_empty()
                })
                .and_then(|remote| remote.index.as_ref());
            let head =
                upload_snapshot(settings, &auth, &id, parent, &target, previous_index).await?;
            let bytes =
                serde_json::to_vec(&head).map_err(|source| AppError::JsonSerialize { source })?;
            let result = put_bytes_conditional(
                &file_url(settings, HEAD_FILE)?,
                &auth,
                bytes,
                remote.as_ref().map(|r| r.etag.as_str()),
            )
            .await;
            let mut superseded = false;
            match result {
                Ok(ConditionalPutResult::Written) => {}
                Ok(ConditionalPutResult::PreconditionFailed) => {
                    webdav_merge::discard_prepared(db, &scope, &id)?;
                    resolution = None;
                    tokio::time::sleep(Duration::from_millis(50 * (attempt as u64 + 1))).await;
                    continue;
                }
                Err(error) => {
                    let current = read_head(settings, &auth).await?;
                    if !is_committed(
                        settings,
                        &auth,
                        current.as_ref().map(|(h, _)| h),
                        &id,
                        remote.as_ref().map(|r| r.head.snapshot_id.as_str()),
                    )
                    .await?
                    {
                        return Err(error);
                    }
                    superseded = current
                        .as_ref()
                        .is_some_and(|(head, _)| head.snapshot_id != id);
                }
            }
            webdav_merge::mark_remote_committed(db, &scope, &id)?;
            let result = webdav_merge::apply_transaction(db, &scope, &id, resolution.as_ref())?;
            if !result.conflicts.is_empty() {
                return Ok(conflicts(result, applied));
            }
            applied |= !same_local_content(&result.document, &local.document);
            changed = true;
            resolution = None;
            persist_success(settings, &head, None);
            if (superseded || result.document != target.document) && mode == Mode::Merge {
                continue;
            }
            return Ok(json!({ "status": "synced", "applied": applied }));
        }

        let remote = remote
            .take()
            .expect("publish is true when remote is absent");
        webdav_merge::prepare_transaction(
            db,
            &scope,
            &remote.head.snapshot_id,
            &local.document,
            &target,
        )?;
        webdav_merge::mark_remote_committed(db, &scope, &remote.head.snapshot_id)?;
        let result = webdav_merge::apply_transaction(
            db,
            &scope,
            &remote.head.snapshot_id,
            resolution.as_ref(),
        )?;
        if !result.conflicts.is_empty() {
            return Ok(conflicts(result, applied));
        }
        applied |= !same_local_content(&result.document, &local.document);
        persist_success(settings, &remote.head, Some(remote.etag));
        if result.document != target.document && mode == Mode::Merge {
            resolution = None;
            continue;
        }
        return Ok(json!({ "status": "synced", "applied": applied }));
    }
    Err(localized(
        "webdav.sync.concurrent_changes",
        "同步期间配置持续变化，已保留本地修改。稍后将重新同步。",
        "Configuration kept changing during sync. Local edits are preserved and synchronization will retry later.",
    ))
}

fn same_local_content(left: &SyncDocument, right: &SyncDocument) -> bool {
    left.schema_version == right.schema_version
        && left.entities == right.entities
        && left.files == right.files
}

fn conflicts(result: MergeResult, applied: bool) -> Value {
    json!({ "status": "conflicts", "token": result.token, "conflicts": result.conflicts, "applied": applied })
}

fn empty_snapshot(local: &SyncSnapshot) -> Result<SyncSnapshot, AppError> {
    let mut document = local.document.clone();
    for rows in document.entities.values_mut() {
        rows.clear();
    }
    document.files.clear();
    document.tombstones.clear();
    let skills_zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()))
        .finish()
        .map_err(|error| AppError::Config(error.to_string()))?
        .into_inner();
    Ok(SyncSnapshot {
        document,
        skills_zip,
    })
}

async fn upload_snapshot(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    id: &str,
    parent: Option<Head>,
    snapshot: &SyncSnapshot,
    previous_index: Option<&blocks::Index>,
) -> Result<Head, AppError> {
    webdav_merge::validate_snapshot(snapshot)?;
    let config = serde_json::to_vec(&snapshot.document)
        .map_err(|source| AppError::JsonSerialize { source })?;
    validate_artifact_size_limit(CONFIG_FILE, config.len() as u64)?;
    let index = blocks::upload(settings, auth, &snapshot.skills_zip, previous_index).await?;
    let mut artifacts = BTreeMap::new();
    for (name, bytes) in [(CONFIG_FILE, &config), (SKILLS_INDEX_FILE, &index)] {
        validate_artifact_size_limit(name, bytes.len() as u64)?;
        artifacts.insert(
            name.to_string(),
            ArtifactMeta {
                sha256: sha256_hex(bytes),
                size: bytes.len() as u64,
            },
        );
    }
    let key = settings.encryption_key.trim();
    let encryption = if key.is_empty() {
        None
    } else {
        let (salt, key_check) = sync_crypto::compute_key_check(key).map_err(AppError::Config)?;
        Some(SyncEncryptionMeta {
            version: sync_crypto::FORMAT_VERSION,
            salt,
            key_check,
        })
    };
    let revision = parent
        .as_ref()
        .map_or(Some(1), |p| p.revision.checked_add(1))
        .ok_or_else(invalid_remote)?;
    let manifest = Manifest {
        common: SyncManifest {
            format: PROTOCOL_FORMAT.to_string(),
            version: VERSION,
            db_compat_version: None,
            device_name: detect_system_device_name().unwrap_or_else(|| "Unknown Device".into()),
            created_at: Utc::now().to_rfc3339(),
            artifacts,
            snapshot_id: id.to_string(),
            encryption,
        },
        revision,
        parent,
    };
    let manifest_bytes =
        serde_json::to_vec(&manifest).map_err(|source| AppError::JsonSerialize { source })?;
    let mut directories = directory_segments(settings);
    directories.extend(["snapshots".to_string(), id.to_string()]);
    ensure_remote_directories(&settings.base_url, &directories, auth).await?;
    for (name, bytes, mime) in [
        (CONFIG_FILE, config, "application/json"),
        (SKILLS_INDEX_FILE, index, "application/json"),
    ] {
        let (bytes, mime) = encrypt_artifact_for_upload(bytes, mime, key)?;
        put_bytes(&snapshot_url(settings, id, name)?, auth, bytes, mime).await?;
    }
    put_bytes(
        &snapshot_url(settings, id, MANIFEST_FILE)?,
        auth,
        manifest_bytes.clone(),
        "application/octet-stream",
    )
    .await?;
    Ok(Head {
        format: PROTOCOL_FORMAT.into(),
        version: VERSION,
        snapshot_id: id.into(),
        revision,
        manifest_sha256: sha256_hex(&manifest_bytes),
    })
}

async fn read_head(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
) -> Result<Option<(Head, String)>, AppError> {
    let Some((bytes, etag)) =
        get_bytes(&file_url(settings, HEAD_FILE)?, auth, MAX_MANIFEST_BYTES).await?
    else {
        return Ok(None);
    };
    let head: Head = serde_json::from_slice(&bytes).map_err(|source| AppError::Json {
        path: HEAD_FILE.into(),
        source,
    })?;
    validate_head(&head)?;
    let etag = etag
        .filter(|value| is_strong_etag(value))
        .ok_or_else(conditional_writes_unsupported)?;
    Ok(Some((head, etag)))
}

async fn read_manifest(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    head: &Head,
) -> Result<Manifest, AppError> {
    validate_head(head)?;
    let (bytes, _) = get_bytes(
        &snapshot_url(settings, &head.snapshot_id, MANIFEST_FILE)?,
        auth,
        MAX_MANIFEST_BYTES,
    )
    .await?
    .ok_or_else(invalid_remote)?;
    if sha256_hex(&bytes) != head.manifest_sha256 {
        return Err(invalid_remote());
    }
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|source| AppError::Json {
        path: MANIFEST_FILE.into(),
        source,
    })?;
    if manifest.common.format != PROTOCOL_FORMAT
        || manifest.common.version != head.version
        || manifest.common.snapshot_id != head.snapshot_id
        || manifest.revision != head.revision
        || manifest.common.artifacts.len() != 2
        || !manifest.common.artifacts.contains_key(CONFIG_FILE)
        || !manifest
            .common
            .artifacts
            .contains_key(if head.version == LEGACY_VERSION {
                SKILLS_FILE
            } else {
                SKILLS_INDEX_FILE
            })
    {
        return Err(invalid_remote());
    }
    if let Some(parent) = manifest.parent.as_ref() {
        validate_head(parent)?;
        if parent.revision.checked_add(1) != Some(head.revision) {
            return Err(invalid_remote());
        }
    } else if head.revision != 1 {
        return Err(invalid_remote());
    }
    for (name, meta) in &manifest.common.artifacts {
        if name == SKILLS_INDEX_FILE && meta.size > MAX_MANIFEST_BYTES as u64 {
            return Err(invalid_remote());
        }
        if meta.sha256.len() != 64 || !meta.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid_remote());
        }
        validate_artifact_size_limit(name, meta.size)?;
    }
    Ok(manifest)
}

fn validate_encryption_metadata(manifest: &SyncManifest, local_key: &str) -> Result<(), AppError> {
    if local_key.is_empty()
        && manifest.encryption.as_ref().is_some_and(|encryption| {
            sync_crypto::verify_key_check(
                "",
                encryption.version,
                &encryption.salt,
                &encryption.key_check,
            ) == sync_crypto::KeyCheckResult::MalformedMetadata
        })
    {
        return Err(localized(
            "sync.encryption.invalid_metadata",
            "远端 manifest 中的加密校验信息无效，已停止同步。",
            "Remote manifest contains invalid encryption metadata. Synchronization stopped.",
        ));
    }
    Ok(())
}

#[cfg(test)]
async fn read_remote(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
) -> Result<Option<Remote>, AppError> {
    read_remote_at_head_for_mode(
        settings,
        auth,
        read_head(settings, auth).await?,
        Mode::Merge,
        false,
    )
    .await
}

async fn read_remote_at_head_for_mode(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    observed: Option<(Head, String)>,
    mode: Mode,
    allow_plaintext_overwrite: bool,
) -> Result<Option<Remote>, AppError> {
    let Some((head, etag)) = observed else {
        return Ok(None);
    };
    let manifest = read_manifest(settings, auth, &head).await?;
    let key = settings.encryption_key.trim();
    validate_encryption_metadata(&manifest.common, key)?;
    let (snapshot, index) = if mode == Mode::Upload {
        validate_upload_against_remote_encryption(
            Some(&manifest.common),
            key,
            allow_plaintext_overwrite,
        )?;
        if manifest.common.encryption.is_some() && key.is_empty() {
            (None, None)
        } else {
            match read_snapshot_at_head(settings, auth, &head, &manifest).await {
                Ok((snapshot, index)) => (Some(snapshot), index),
                Err(_) => {
                    log::warn!("[WebDAV] Explicit overwrite could not read remote artifacts. Only locally known deletion history will be retained.");
                    (None, None)
                }
            }
        }
    } else {
        validate_download_against_remote_encryption(&manifest.common, key)?;
        let (snapshot, index) = read_snapshot_at_head(settings, auth, &head, &manifest).await?;
        (Some(snapshot), index)
    };
    Ok(Some(Remote {
        head,
        etag,
        manifest,
        snapshot,
        index,
    }))
}

async fn read_snapshot_at_head(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    head: &Head,
    manifest: &Manifest,
) -> Result<(SyncSnapshot, Option<blocks::Index>), AppError> {
    let config = read_artifact(settings, auth, head, manifest, CONFIG_FILE).await?;
    let (skills_zip, index) = if head.version == LEGACY_VERSION {
        (
            read_artifact(settings, auth, head, manifest, SKILLS_FILE).await?,
            None,
        )
    } else {
        let bytes = read_artifact(settings, auth, head, manifest, SKILLS_INDEX_FILE).await?;
        let index = blocks::Index::parse(&bytes)?;
        let archive =
            blocks::download(settings, auth, &index, manifest.common.encryption.is_some()).await?;
        (archive, Some(index))
    };
    let document: SyncDocument =
        serde_json::from_slice(&config).map_err(|source| AppError::Json {
            path: CONFIG_FILE.into(),
            source,
        })?;
    let snapshot = SyncSnapshot {
        document,
        skills_zip,
    };
    webdav_merge::validate_snapshot(&snapshot)?;
    Ok((snapshot, index))
}

async fn read_artifact(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    head: &Head,
    manifest: &Manifest,
    name: &str,
) -> Result<Vec<u8>, AppError> {
    let meta = manifest
        .common
        .artifacts
        .get(name)
        .ok_or_else(invalid_remote)?;
    validate_artifact_size_limit(name, meta.size)?;
    let (bytes, _) = get_bytes(
        &snapshot_url(settings, &head.snapshot_id, name)?,
        auth,
        if name == SKILLS_INDEX_FILE {
            MAX_MANIFEST_BYTES + sync_crypto::ENCRYPTION_OVERHEAD
        } else {
            MAX_SYNC_DOWNLOAD_BYTES
        },
    )
    .await?
    .ok_or_else(invalid_remote)?;
    if sync_crypto::is_encrypted(&bytes) != manifest.common.encryption.is_some() {
        return Err(invalid_remote());
    }
    let bytes = decrypt_artifact_from_download(bytes, settings.encryption_key.trim(), name)?;
    verify_artifact(&bytes, name, meta)?;
    Ok(bytes)
}

async fn is_committed(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    head: Option<&Head>,
    id: &str,
    stop_at: Option<&str>,
) -> Result<bool, AppError> {
    let mut current = head.cloned();
    for _ in 0..MAX_ANCESTORS {
        let Some(head) = current else {
            return Ok(false);
        };
        if head.snapshot_id == id {
            return Ok(true);
        }
        if stop_at == Some(head.snapshot_id.as_str()) {
            return Ok(false);
        }
        current = read_manifest(settings, auth, &head).await?.parent;
    }
    Err(localized(
        "webdav.sync.recovery_history_limit",
        "远端历史过长，暂时无法确认上次提交，已保留恢复事务。",
        "Remote history is too long to confirm the previous commit. The recovery transaction has been retained.",
    ))
}

fn validate_head(head: &Head) -> Result<(), AppError> {
    if head.format != PROTOCOL_FORMAT
        || !matches!(head.version, LEGACY_VERSION | VERSION)
        || head.revision == 0
        || uuid::Uuid::parse_str(&head.snapshot_id).is_err()
        || head.manifest_sha256.len() != 64
        || !head.manifest_sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(invalid_remote());
    }
    Ok(())
}

fn invalid_remote() -> AppError {
    localized(
        "webdav.sync.invalid_snapshot",
        "远端同步快照不完整或格式无效，已停止应用。",
        "The remote sync snapshot is incomplete or invalid. No data was applied.",
    )
}

async fn verify_server(settings: &WebDavSyncSettings, auth: &WebDavAuth) -> Result<(), AppError> {
    static VERIFIED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let scope = scope_key(settings)?;
    if VERIFIED
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| conditional_writes_unsupported())?
        .contains(&scope)
    {
        return Ok(());
    }
    let probe = format!(".conditional-probe-{}", uuid::Uuid::new_v4());
    verify_conditional_writes(&file_url(settings, &probe)?, auth).await?;
    VERIFIED
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| conditional_writes_unsupported())?
        .insert(scope);
    Ok(())
}

fn persist_success(settings: &mut WebDavSyncSettings, head: &Head, etag: Option<String>) {
    webdav_merge::preview::clear();
    let status = WebDavSyncStatus {
        last_sync_at: Some(Utc::now().timestamp()),
        last_error: None,
        last_error_source: None,
        last_remote_etag: etag,
        last_local_manifest_hash: Some(head.manifest_sha256.clone()),
        last_remote_manifest_hash: Some(head.manifest_sha256.clone()),
    };
    settings.status = status.clone();
    if let Err(error) = update_webdav_sync_status(status) {
        log::warn!("[WebDAV] Sync succeeded but status could not be saved: {error}");
    }
}

pub(crate) async fn fetch_remote_info(
    settings: &WebDavSyncSettings,
) -> Result<Option<Value>, AppError> {
    settings.validate()?;
    let auth = auth(settings);
    let Some((head, _)) = read_head(settings, &auth).await? else {
        return super::webdav_sync::fetch_remote_info(settings).await;
    };
    let manifest = read_manifest(settings, &auth, &head).await?;
    let encryption_status =
        inspect_remote_encryption(Some(&manifest.common), settings.encryption_key.trim());
    Ok(Some(json!({
        "deviceName": manifest.common.device_name, "createdAt": manifest.common.created_at,
        "snapshotId": head.snapshot_id, "version": head.version, "protocolVersion": head.version,
        "compatible": true, "artifacts": manifest.common.artifacts.keys().collect::<Vec<_>>(), "layout": "v3",
        "remotePath": format!("/{}", directory_segments(settings).join("/")),
        "encrypted": manifest.common.encryption.is_some(), "encryptionStatus": encryption_status.as_str(),
        "revision": head.revision,
    })))
}

fn auth(settings: &WebDavSyncSettings) -> WebDavAuth {
    auth_from_credentials(&settings.username, &settings.password)
}

fn directory_segments(settings: &WebDavSyncSettings) -> Vec<String> {
    path_segments(&settings.remote_root)
        .chain(std::iter::once("v3"))
        .chain(path_segments(&settings.profile))
        .map(str::to_owned)
        .collect()
}

fn file_url(settings: &WebDavSyncSettings, name: &str) -> Result<String, AppError> {
    let mut segments = directory_segments(settings);
    segments.push(name.to_owned());
    build_remote_url(&settings.base_url, &segments)
}

fn snapshot_url(settings: &WebDavSyncSettings, id: &str, name: &str) -> Result<String, AppError> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Err(invalid_remote());
    }
    let mut segments = directory_segments(settings);
    segments.extend(["snapshots".to_owned(), id.to_owned(), name.to_owned()]);
    build_remote_url(&settings.base_url, &segments)
}

#[cfg(test)]
mod tests;
