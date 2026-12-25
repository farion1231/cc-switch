//! Transfer immutable archive chunks while retaining the existing local ZIP transaction.

use fastcdc::v2020::FastCDC;
use futures::{stream, StreamExt, TryStreamExt};

use super::*;
use crate::services::sync_protocol::MAX_SYNC_ARTIFACT_BYTES;

const MIN_BLOCK: u32 = 256 * 1024;
const AVG_BLOCK: u32 = 1024 * 1024;
const MAX_BLOCK: u32 = 4 * 1024 * 1024;
const CONCURRENCY: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Block {
    object: String,
    sha256: String,
    size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Index {
    version: u32,
    archive: ArtifactMeta,
    blocks: Vec<Block>,
}

impl Index {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, AppError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(invalid_remote());
        }
        let index: Self = serde_json::from_slice(bytes).map_err(|_| invalid_remote())?;
        if index.version != 1
            || index.archive.size > MAX_SYNC_ARTIFACT_BYTES
            || !valid_hash(&index.archive.sha256)
            || index.blocks.len() > (MAX_SYNC_ARTIFACT_BYTES / MIN_BLOCK as u64 + 1) as usize
        {
            return Err(invalid_remote());
        }
        let mut total = 0u64;
        for block in &index.blocks {
            if uuid::Uuid::parse_str(&block.object).is_err()
                || !valid_hash(&block.sha256)
                || block.size == 0
                || block.size > MAX_BLOCK as u64
            {
                return Err(invalid_remote());
            }
            total = total.checked_add(block.size).ok_or_else(invalid_remote)?;
        }
        if total != index.archive.size {
            return Err(invalid_remote());
        }
        Ok(index)
    }
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn object_url(settings: &WebDavSyncSettings, object: &str) -> Result<String, AppError> {
    if uuid::Uuid::parse_str(object).is_err() {
        return Err(invalid_remote());
    }
    let mut segments = directory_segments(settings);
    segments.extend(["blocks".into(), format!("{object}.bin")]);
    build_remote_url(&settings.base_url, &segments)
}

fn cache_dir(settings: &WebDavSyncSettings) -> Result<std::path::PathBuf, AppError> {
    Ok(crate::config::get_app_config_dir()
        .join("cache")
        .join("webdav-blocks")
        .join(scope_key(settings)?))
}

fn cache_path(settings: &WebDavSyncSettings, hash: &str) -> Result<std::path::PathBuf, AppError> {
    if !valid_hash(hash) {
        return Err(invalid_remote());
    }
    Ok(cache_dir(settings)?.join(hash))
}

fn prune_cache(settings: &WebDavSyncSettings, index: Option<&Index>) {
    let keep: HashSet<_> = index
        .into_iter()
        .flat_map(|index| &index.blocks)
        .map(|block| block.sha256.as_str())
        .collect();
    let entries = cache_dir(settings)
        .ok()
        .and_then(|dir| std::fs::read_dir(dir).ok());
    if let Some(entries) = entries {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(hash) = name.to_str().filter(|name| valid_hash(name)) else {
                continue;
            };
            if !keep.contains(hash) && entry.file_type().is_ok_and(|kind| kind.is_file()) {
                if let Err(error) = std::fs::remove_file(entry.path()) {
                    log::debug!("[WebDAV] Could not remove obsolete sync block cache: {error}");
                }
            }
        }
    }
}

fn cached(settings: &WebDavSyncSettings, block: &Block) -> Option<Vec<u8>> {
    use std::io::Read;
    let path = cache_path(settings, &block.sha256).ok()?;
    let mut file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() != block.size {
        return None;
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(block.size + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 == block.size && sha256_hex(&bytes) == block.sha256).then_some(bytes)
}

fn cache(settings: &WebDavSyncSettings, hash: &str, bytes: &[u8]) {
    if let Err(error) = cache_path(settings, hash)
        .and_then(|path| crate::config::atomic_write_private(&path, bytes))
    {
        log::debug!("[WebDAV] Could not cache sync block: {error}");
    }
}

pub(super) async fn upload(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    archive: &[u8],
    previous: Option<&Index>,
) -> Result<Vec<u8>, AppError> {
    validate_artifact_size_limit(SKILLS_FILE, archive.len() as u64)?;
    prune_cache(settings, previous);
    let previous = previous
        .into_iter()
        .flat_map(|index| &index.blocks)
        .map(|block| (block.sha256.as_str(), block))
        .collect::<BTreeMap<_, _>>();
    let mut directories = directory_segments(settings);
    directories.push("blocks".into());
    ensure_remote_directories(&settings.base_url, &directories, auth).await?;
    let key = settings.encryption_key.trim();
    let blocks: Vec<(Block, bool)> =
        stream::iter(FastCDC::new(archive, MIN_BLOCK, AVG_BLOCK, MAX_BLOCK))
            .map(|chunk| {
                let previous = &previous;
                async move {
                    let bytes = &archive[chunk.offset..chunk.offset + chunk.length];
                    let hash = sha256_hex(bytes);
                    if let Some(block) = previous
                        .get(hash.as_str())
                        .filter(|block| block.size == bytes.len() as u64)
                    {
                        let wire_size = block.size
                            + if key.is_empty() {
                                0
                            } else {
                                sync_crypto::ENCRYPTION_OVERHEAD as u64
                            };
                        if super::super::webdav::resource_has_size(
                            &object_url(settings, &block.object)?,
                            auth,
                            wire_size,
                        )
                        .await?
                        {
                            cache(settings, &hash, bytes);
                            return Ok(((**block).clone(), false));
                        }
                    }
                    let block = Block {
                        object: uuid::Uuid::new_v4().to_string(),
                        sha256: hash,
                        size: bytes.len() as u64,
                    };
                    let (encrypted, mime) = encrypt_artifact_for_upload(
                        bytes.to_vec(),
                        "application/octet-stream",
                        key,
                    )?;
                    put_bytes(&object_url(settings, &block.object)?, auth, encrypted, mime).await?;
                    cache(settings, &block.sha256, bytes);
                    Ok::<_, AppError>((block, true))
                }
            })
            .buffered(CONCURRENCY)
            .try_collect()
            .await?;
    let uploaded: u64 = blocks
        .iter()
        .filter(|(_, uploaded)| *uploaded)
        .map(|(block, _)| block.size)
        .sum();
    log::info!(
        "[WebDAV] Skills blocks: total={}, uploaded_bytes={}, reused_bytes={}",
        blocks.len(),
        uploaded,
        archive.len() as u64 - uploaded
    );
    let index = Index {
        version: 1,
        archive: ArtifactMeta {
            sha256: sha256_hex(archive),
            size: archive.len() as u64,
        },
        blocks: blocks.into_iter().map(|(block, _)| block).collect(),
    };
    prune_cache(settings, Some(&index));
    serde_json::to_vec(&index).map_err(|source| AppError::JsonSerialize { source })
}

pub(super) async fn download(
    settings: &WebDavSyncSettings,
    auth: &WebDavAuth,
    index: &Index,
    encrypted: bool,
) -> Result<Vec<u8>, AppError> {
    prune_cache(settings, Some(index));
    let blocks = stream::iter(index.blocks.clone())
        .map(|block| async move {
            if let Some(bytes) = cached(settings, &block) {
                return Ok((bytes, false));
            }
            let limit = block.size as usize + sync_crypto::ENCRYPTION_OVERHEAD;
            let (bytes, _) = get_bytes(&object_url(settings, &block.object)?, auth, limit)
                .await?
                .ok_or_else(invalid_remote)?;
            if sync_crypto::is_encrypted(&bytes) != encrypted {
                return Err(invalid_remote());
            }
            let bytes = decrypt_artifact_from_download(
                bytes,
                settings.encryption_key.trim(),
                "Skills block",
            )?;
            verify_artifact(
                &bytes,
                "Skills block",
                &ArtifactMeta {
                    sha256: block.sha256.clone(),
                    size: block.size,
                },
            )?;
            cache(settings, &block.sha256, &bytes);
            Ok::<_, AppError>((bytes, true))
        })
        .buffered(CONCURRENCY);
    let mut archive = Vec::new();
    let mut downloaded = 0;
    futures::pin_mut!(blocks);
    while let Some((block, fetched)) = blocks.try_next().await? {
        if fetched {
            downloaded += block.len();
        }
        archive.extend_from_slice(&block);
    }
    verify_artifact(&archive, SKILLS_FILE, &index.archive)?;
    log::info!(
        "[WebDAV] Skills blocks: downloaded_bytes={}, cached_bytes={}",
        downloaded,
        archive.len() - downloaded
    );
    Ok(archive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_block_indexes() {
        let valid = json!({ "version": 1, "archive": { "sha256": sha256_hex(b"a"), "size": 1 }, "blocks": [{"object": uuid::Uuid::new_v4().to_string(), "sha256": sha256_hex(b"a"), "size": 1}] });
        assert!(Index::parse(&serde_json::to_vec(&valid).unwrap()).is_ok());
        for (path, value) in [
            ("/version", json!(2)),
            ("/archive/size", json!(MAX_SYNC_ARTIFACT_BYTES + 1)),
            ("/archive/sha256", json!("invalid")),
            ("/blocks/0/object", json!("../escape")),
            ("/blocks/0/sha256", json!("invalid")),
            ("/blocks/0/size", json!(0)),
            ("/blocks/0/size", json!(u64::MAX)),
            ("/blocks/0/size", json!(2)),
        ] {
            let mut invalid = valid.clone();
            *invalid.pointer_mut(path).unwrap() = value;
            assert!(
                Index::parse(&serde_json::to_vec(&invalid).unwrap()).is_err(),
                "{path}"
            );
        }
        let mut excessive = valid.clone();
        let count = (MAX_SYNC_ARTIFACT_BYTES / MIN_BLOCK as u64 + 2) as usize;
        excessive["archive"]["size"] = json!(count);
        excessive["blocks"] = json!(vec![valid["blocks"][0].clone(); count]);
        assert!(Index::parse(&serde_json::to_vec(&excessive).unwrap()).is_err());
        assert!(Index::parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]).is_err());
    }
}
