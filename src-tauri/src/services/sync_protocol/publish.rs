//! Publish one snapshot to a remote, shared by WebDAV and S3.
//!
//! Each upload writes its artifacts under a new generation id and then commits
//! them with a single manifest PUT, so an interrupted upload never damages the
//! snapshot the remote manifest points at.

use std::future::Future;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    artifact_key, localized, manifest_condition, SyncManifest, REMOTE_DB_SQL, REMOTE_MANIFEST,
    REMOTE_SKILLS_ZIP,
};
use crate::error::AppError;

const ARTIFACT_NAMES: [&str; 2] = [REMOTE_DB_SQL, REMOTE_SKILLS_ZIP];
/// Bounds the local record when a server never allows deletion.
const MAX_KNOWN_GENERATIONS: usize = 50;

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
/// Returns a warning for the user when the snapshot is published but older
/// plaintext data could not be removed.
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
    plaintext_left.extend(
        retire_generations(
            remote,
            generation,
            encrypted,
            previous.map(|p| p.manifest),
            known,
        )
        .await,
    );
    remote.save_known(known);

    Ok((!plaintext_left.is_empty()).then(|| {
        let names = plaintext_left.join(", ");
        localized(
            "sync.plaintext_cleanup_failed",
            format!("加密快照已上传，但云端旧的明文数据未能删除，其中可能包含 API Key，请到云端手动删除：{names}"),
            format!("The encrypted snapshot was uploaded, but older plaintext data could not be removed from the remote. It may contain API keys; delete it there manually: {names}"),
        )
        .to_string()
    }))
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
