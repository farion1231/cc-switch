//! Publish one snapshot to a remote, shared by WebDAV and S3.
//!
//! Each upload writes its artifacts under a new generation id and then commits
//! them with a single manifest PUT, so an interrupted upload never damages the
//! snapshot the remote manifest points at.

use std::collections::BTreeSet;
use std::future::Future;

use bytes::Bytes;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    artifact_key, localized, manifest_condition, SyncManifest, REMOTE_DB_SQL, REMOTE_MANIFEST,
    REMOTE_SKILLS_ZIP,
};
use crate::error::AppError;
use crate::services::sync_crypto;

const ARTIFACT_NAMES: [&str; 2] = [REMOTE_DB_SQL, REMOTE_SKILLS_ZIP];
/// Bounds the local record when a server never allows deletion.
const MAX_KNOWN_GENERATIONS: usize = 50;
/// Enough to recognize the encryption header.
const ARTIFACT_START_BYTES: usize = 64;

pub(crate) type PutCondition<'a> = Option<(&'static str, &'a str)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PutFailure {
    /// The server does not implement the conditional header that was sent.
    ConditionUnsupported,
    /// The server definitely did not store the object.
    Rejected,
    /// No usable answer: the object may have been stored.
    Unknown,
}

#[derive(Debug)]
pub(crate) struct PutError {
    pub failure: PutFailure,
    pub error: AppError,
}

impl PutError {
    /// A PUT that got no HTTP response.
    pub(crate) fn transport(not_sent: bool, error: AppError) -> Self {
        let failure = if not_sent {
            PutFailure::Rejected
        } else {
            PutFailure::Unknown
        };
        Self { failure, error }
    }

    /// A PUT answered with an error status. Gateway and server errors can arrive
    /// after the object was stored; 501 and client errors cannot.
    pub(crate) fn status(
        status: reqwest::StatusCode,
        condition_unsupported: bool,
        error: AppError,
    ) -> Self {
        let failure = if condition_unsupported {
            PutFailure::ConditionUnsupported
        } else if status == reqwest::StatusCode::REQUEST_TIMEOUT
            || (status.is_server_error() && status != reqwest::StatusCode::NOT_IMPLEMENTED)
        {
            PutFailure::Unknown
        } else {
            PutFailure::Rejected
        };
        Self { failure, error }
    }
}

impl From<AppError> for PutError {
    /// Errors raised before a request is sent.
    fn from(error: AppError) -> Self {
        Self::transport(true, error)
    }
}

/// A generation this device wrote or saw, kept in the local sync status until
/// its objects are deleted. An older client's manifest carries no generation
/// ids, so the remote alone cannot tell which objects became unreferenced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownGeneration {
    pub id: Uuid,
    #[serde(default)]
    pub plaintext: bool,
}

pub(crate) trait SnapshotRemote: Sync {
    const NAME: &'static str;
    const MANIFEST_CONTENT_TYPE: &'static str;

    fn put(
        &self,
        name: &str,
        bytes: Bytes,
        content_type: &str,
        condition: PutCondition<'_>,
    ) -> impl Future<Output = Result<(), PutError>> + Send;
    fn get_manifest(&self) -> impl Future<Output = Result<Option<Vec<u8>>, AppError>> + Send;
    fn delete(&self, name: &str) -> impl Future<Output = Result<(), AppError>> + Send;
    /// The raw listing of the snapshot directory, naming every object in it.
    fn list(&self) -> impl Future<Output = Result<String, AppError>> + Send;
    /// At least the first `len` bytes of an object, or all of a shorter one.
    /// `None` if it does not exist.
    fn read_start(
        &self,
        name: &str,
        len: usize,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, AppError>> + Send;
    /// Persist the known generations so a crash mid-upload can still be cleaned up.
    fn save_known(&self, known: &[KnownGeneration]);
}

pub(crate) struct PreviousManifest<'a> {
    pub manifest: &'a SyncManifest,
    pub bytes: &'a [u8],
    pub etag: Option<&'a str>,
}

pub(crate) struct Publication<'a> {
    pub generation: Uuid,
    pub encrypted: bool,
    /// Final (possibly encrypted) `(bytes, content type)` of db.sql and skills.zip.
    pub artifacts: [(Vec<u8>, &'static str); 2],
    pub manifest_bytes: Vec<u8>,
    pub previous: Option<PreviousManifest<'a>>,
}

/// Publish a snapshot, then refresh the fixed-name copies and delete generations
/// nothing refers to any more.
///
/// Returns a warning for the user when the encrypted snapshot is published but
/// plaintext data is, or may be, left on the remote.
pub(crate) async fn publish<R: SnapshotRemote>(
    remote: &R,
    publication: Publication<'_>,
    known: &mut Vec<KnownGeneration>,
) -> Result<Option<String>, AppError> {
    let Publication {
        generation,
        encrypted,
        artifacts,
        manifest_bytes,
        previous,
    } = publication;
    let artifacts = artifacts.map(|(bytes, content_type)| (Bytes::from(bytes), content_type));

    known.push(KnownGeneration {
        id: generation,
        plaintext: !encrypted,
    });
    let overflow = known.len().saturating_sub(MAX_KNOWN_GENERATIONS);
    known.drain(..overflow);
    remote.save_known(known);

    for (name, (bytes, content_type)) in ARTIFACT_NAMES.into_iter().zip(&artifacts) {
        let key = artifact_key(Some(generation), name);
        if let Err(err) = remote.put(&key, bytes.clone(), content_type, None).await {
            // After an unclear answer the object may still appear later, so the
            // record stays and the next upload deletes it again.
            discard(
                remote,
                generation,
                known,
                err.failure == PutFailure::Unknown,
            )
            .await;
            return Err(err.error);
        }
    }

    if let Err((error, may_be_published)) =
        publish_manifest(remote, manifest_bytes.into(), previous.as_ref()).await
    {
        // Deleting objects a manifest may point at would break the snapshot.
        // The next upload removes them if they turn out to be unreferenced.
        if !may_be_published {
            discard(remote, generation, known, false).await;
        }
        return Err(error);
    }

    let mut plaintext_left = refresh_fixed_names(remote, &artifacts, encrypted).await;
    let retired_left = retire_generations(
        remote,
        generation,
        encrypted,
        previous.map(|p| p.manifest),
        known,
    )
    .await;
    remote.save_known(known);
    if !encrypted {
        return Ok(None);
    }

    let mut unchecked = false;
    match remove_unreferenced_plaintext(remote, generation, known).await {
        Ok(left) => plaintext_left.extend(left),
        Err(err) => {
            log::warn!("[{}] Failed to check for plaintext: {err}", R::NAME);
            plaintext_left.extend(retired_left);
            unchecked = true;
        }
    }
    if plaintext_left.is_empty() {
        return Ok(unchecked.then(|| {
            localized(
                "sync.plaintext_check_failed",
                "加密快照已上传，但无法检查云端是否还有其他设备留下的明文数据，其中可能包含 API Key。请确认账号有列出目录的权限（S3 为 ListBucket），或到云端检查并删除以 -db.sql、-skills.zip 结尾的旧文件",
                "The encrypted snapshot was uploaded, but the remote could not be checked for plaintext data left by other devices. It may contain API keys. Make sure the account may list the directory (ListBucket on S3), or look for old files ending in -db.sql or -skills.zip there and delete them",
            )
            .to_string()
        }));
    }
    let names = plaintext_left.join(", ");
    Ok(Some(
        localized(
            "sync.plaintext_cleanup_failed",
            format!("加密快照已上传，但云端旧的明文数据未能删除，其中可能包含 API Key，请到云端手动删除：{names}"),
            format!("The encrypted snapshot was uploaded, but older plaintext data could not be removed from the remote. It may contain API keys; delete it there manually: {names}"),
        )
        .to_string()
    ))
}

/// Commit the manifest. The error carries whether it may have been published.
async fn publish_manifest<R: SnapshotRemote>(
    remote: &R,
    bytes: Bytes,
    previous: Option<&PreviousManifest<'_>>,
) -> Result<(), (AppError, bool)> {
    let mut condition = manifest_condition(previous.is_some(), previous.and_then(|p| p.etag));
    let mut unclear = false;
    loop {
        let result = remote
            .put(
                REMOTE_MANIFEST,
                bytes.clone(),
                R::MANIFEST_CONTENT_TYPE,
                condition,
            )
            .await;
        let Err(PutError { failure, error }) = result else {
            return Ok(());
        };
        if failure == PutFailure::ConditionUnsupported && condition.take().is_some() {
            log::info!(
                "[{}] Server does not support conditional PUT, publishing without it",
                R::NAME
            );
            continue;
        }
        let first_unclear = failure == PutFailure::Unknown && !unclear;
        unclear |= failure == PutFailure::Unknown;
        if !unclear {
            return Err((error, false));
        }
        // A lost response says nothing about the write, and repeating a
        // conditional PUT would report our own success as a conflict.
        match remote.get_manifest().await {
            Ok(Some(current)) if current == bytes => return Ok(()),
            Ok(current) if first_unclear && current.as_deref() == previous.map(|p| p.bytes) => {}
            Ok(_) => return Err((error, true)),
            Err(err) => {
                log::warn!("[{}] Failed to re-read the manifest: {err}", R::NAME);
                return Err((error, true));
            }
        }
    }
}

/// Keep `db.sql` / `skills.zip` matching the manifest: clients without
/// generation support read only those names. This also replaces a plaintext copy
/// with the encrypted one. Returns names that may still hold plaintext.
async fn refresh_fixed_names<R: SnapshotRemote>(
    remote: &R,
    artifacts: &[(Bytes, &'static str); 2],
    encrypted: bool,
) -> Vec<String> {
    let mut plaintext_left = Vec::new();
    for (name, (bytes, content_type)) in ARTIFACT_NAMES.into_iter().zip(artifacts) {
        let Err(err) = remote.put(name, bytes.clone(), content_type, None).await else {
            continue;
        };
        log::warn!(
            "[{}] Failed to refresh {name} for older clients: {}",
            R::NAME,
            err.error
        );
        if encrypted {
            if let Err(err) = remote.delete(name).await {
                log::warn!("[{}] Failed to delete {name}: {err}", R::NAME);
                plaintext_left.push(name.to_string());
            }
        }
    }
    plaintext_left
}

/// Delete every known generation except the current and previous one. Once the
/// remote is encrypted, a plaintext previous generation is deleted as well.
/// Returns names that may still hold plaintext.
async fn retire_generations<R: SnapshotRemote>(
    remote: &R,
    current: Uuid,
    encrypted: bool,
    previous: Option<&SyncManifest>,
    known: &mut Vec<KnownGeneration>,
) -> Vec<String> {
    let previous_id = previous.and_then(|m| m.generation);
    if let Some(manifest) = previous {
        let plaintext = manifest.encryption.is_none();
        for id in [manifest.previous_generation, manifest.generation]
            .into_iter()
            .flatten()
        {
            if !known.iter().any(|entry| entry.id == id) {
                known.push(KnownGeneration { id, plaintext });
            }
        }
    }

    let mut plaintext_left = Vec::new();
    let mut delete_refused = false;
    let mut remaining = Vec::new();
    for entry in std::mem::take(known) {
        let exposed = encrypted && entry.plaintext;
        if entry.id == current || (Some(entry.id) == previous_id && !exposed) {
            remaining.push(entry);
            continue;
        }
        // One refusal usually means every delete is refused; retry next time.
        if delete_refused || !delete_generation(remote, entry.id).await {
            delete_refused = true;
            if exposed {
                plaintext_left
                    .extend(ARTIFACT_NAMES.map(|name| artifact_key(Some(entry.id), name)));
            }
            remaining.push(entry);
        }
    }
    *known = remaining;
    plaintext_left
}

/// Delete plaintext generations this device has no record of: another device
/// uploaded them, and the manifest stopped referring to them before this device
/// saw it. Returns names that may still hold plaintext.
///
/// Encrypted objects stay, because they may belong to an upload in progress.
async fn remove_unreferenced_plaintext<R: SnapshotRemote>(
    remote: &R,
    current: Uuid,
    known: &[KnownGeneration],
) -> Result<Vec<String>, AppError> {
    let objects = generation_objects(&remote.list().await?);
    // Just uploaded, so a listing without it is incomplete or unreadable.
    if !objects.contains(&(current, REMOTE_DB_SQL)) {
        return Err(AppError::Config(
            "Remote listing lacks the uploaded snapshot".into(),
        ));
    }

    let mut plaintext = Vec::new();
    let mut left = Vec::new();
    for (id, name) in objects {
        if known.iter().any(|entry| entry.id == id && !entry.plaintext) {
            continue;
        }
        let key = artifact_key(Some(id), name);
        match remote.read_start(&key, ARTIFACT_START_BYTES).await {
            Ok(Some(start)) if !sync_crypto::is_encrypted(&start) => plaintext.push((id, key)),
            Ok(_) => {}
            Err(err) => {
                log::warn!("[{}] Failed to inspect {key}: {err}", R::NAME);
                left.push(key);
            }
        }
    }
    if plaintext.is_empty() {
        return Ok(left);
    }

    // Another device may have published since; never break its snapshot.
    let live = match remote.get_manifest().await? {
        Some(bytes) => {
            serde_json::from_slice::<SyncManifest>(&bytes)
                .map_err(|source| AppError::Json {
                    path: REMOTE_MANIFEST.to_string(),
                    source,
                })?
                .generation
        }
        None => None,
    };
    let mut delete_refused = false;
    for (id, key) in plaintext {
        if Some(id) != live && !delete_refused {
            match remote.delete(&key).await {
                Ok(()) => continue,
                Err(err) => {
                    log::warn!("[{}] Failed to delete {key}: {err}", R::NAME);
                    delete_refused = true;
                }
            }
        }
        left.push(key);
    }
    Ok(left)
}

/// Find `<uuid>-db.sql` / `<uuid>-skills.zip` in a PROPFIND or ListObjectsV2
/// response. These names need no escaping in either, so no XML parser is needed.
fn generation_objects(listing: &str) -> BTreeSet<(Uuid, &'static str)> {
    let mut objects = BTreeSet::new();
    for name in ARTIFACT_NAMES {
        for (end, _) in listing.match_indices(&format!("-{name}")) {
            let id = end
                .checked_sub(uuid::fmt::Hyphenated::LENGTH)
                .and_then(|start| listing.get(start..end))
                .and_then(|id| Uuid::try_parse(id).ok());
            objects.extend(id.map(|id| (id, name)));
        }
    }
    objects
}

/// Read a response body until it ends or holds at least `len` bytes.
pub(crate) async fn read_body_start(
    resp: reqwest::Response,
    len: usize,
) -> Result<Vec<u8>, reqwest::Error> {
    let mut bytes = Vec::new();
    let mut stream = resp.bytes_stream();
    while bytes.len() < len {
        let Some(chunk) = stream.next().await else {
            break;
        };
        bytes.extend_from_slice(&chunk?);
    }
    Ok(bytes)
}

/// Delete the objects of an upload whose manifest was not published.
async fn discard<R: SnapshotRemote>(
    remote: &R,
    generation: Uuid,
    known: &mut Vec<KnownGeneration>,
    keep_record: bool,
) {
    if delete_generation(remote, generation).await && !keep_record {
        known.retain(|entry| entry.id != generation);
    }
    remote.save_known(known);
}

async fn delete_generation<R: SnapshotRemote>(remote: &R, id: Uuid) -> bool {
    let mut deleted = true;
    for name in ARTIFACT_NAMES {
        let key = artifact_key(Some(id), name);
        if let Err(err) = remote.delete(&key).await {
            log::warn!("[{}] Failed to delete {key}: {err}", R::NAME);
            deleted = false;
        }
    }
    deleted
}
