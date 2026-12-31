//! 同盘复制的临时目录。正常返回由 TempDir 清理，进程中断后按目录名里的 PID 与归属标记回收。

use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const PREFIX: &str = ".cc-switch-copy";
const RANDOM_LEN: usize = 12;
const STAGING_MARKER: &str = ".cc-switch-copy-staging";
const STAGING_MARKER_CONTENT: &[u8] = b"cc-switch-copy-staging\n";
const COMPARE_CHUNK_BYTES: usize = 64 * 1024;
const MAX_PARTIAL_COPY_DEPTH: usize = 64;

pub(super) fn create(parent: &Path) -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("{PREFIX}-{}-", std::process::id()))
        .rand_bytes(RANDOM_LEN)
        .tempdir_in(parent)?;
    fs::write(dir.path().join(STAGING_MARKER), STAGING_MARKER_CONTENT)?;
    Ok(dir)
}

/// 替换 Skill 或插件镜像。新副本就位前保留旧目录，回滚失败时把恢复路径留给用户。
pub(super) fn replace(staging: tempfile::TempDir, dest: &Path) -> std::io::Result<()> {
    let previous = staging.path().join("old");
    let existed = match fs::rename(dest, &previous) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if let Err(error) = fs::rename(staging.path().join("new"), dest) {
        if existed {
            if let Err(restore_error) = fs::rename(&previous, dest) {
                let kept = staging.keep();
                return Err(std::io::Error::other(format!(
                    "{error}; restoring the previous copy failed: {restore_error}; previous copy kept at {}",
                    kept.join("old").display()
                )));
            }
        }
        return Err(error);
    }
    let path = staging.path().to_path_buf();
    if let Err(error) = staging.close() {
        log::warn!("清理复制暂存目录失败 {}: {error}", path.display());
    }
    Ok(())
}

fn has_staging_marker(dir: &Path) -> bool {
    let marker = dir.join(STAGING_MARKER);
    marker
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() == STAGING_MARKER_CONTENT.len() as u64)
        && fs::read(&marker).ok().as_deref() == Some(STAGING_MARKER_CONTENT)
}

/// 旧版用 Unix 纳秒时间戳作 nonce。不要把任意数字后缀当成临时目录。
fn is_legacy_nonce(nonce: &str) -> bool {
    nonce.len() == 19
        && !nonce.starts_with('0')
        && nonce.bytes().all(|b| b.is_ascii_digit())
        && SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .is_ok_and(|now| nonce.parse::<u128>().is_ok_and(|n| n <= now.as_nanos()))
}

/// 判断旧版临时目录是否确实是 `source` 的未完成副本（用于避免误删同名用户目录）。
///
/// 旧版 `copy_dir_recursive` 只写普通文件与目录、不创建软链接，因此要求 `candidate` 中：
/// - 不能包含软链接或特殊文件；
/// - 每个相对路径都存在于 `source` 内且类型匹配；
/// - 每个普通文件的全部内容都必须是源文件的前缀，不能只比较文件头。
pub(super) fn is_partial_copy_of(candidate: &Path, source: &Path) -> bool {
    let Ok(canonical_source) = fs::canonicalize(source) else {
        return false;
    };
    if !canonical_source.is_dir() {
        return false;
    }
    is_partial_copy_inner(candidate, &canonical_source, &canonical_source, 0)
}

fn is_partial_copy_inner(
    candidate: &Path,
    source_root: &Path,
    source_dir: &Path,
    depth: usize,
) -> bool {
    if depth > MAX_PARTIAL_COPY_DEPTH {
        return false;
    }
    let Ok(entries) = fs::read_dir(candidate) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let Ok(kind) = entry.file_type() else {
            return false;
        };
        let src_entry = source_dir.join(entry.file_name());
        let Ok(src_resolved) = fs::canonicalize(&src_entry) else {
            return false;
        };
        if !src_resolved.starts_with(source_root) {
            return false;
        }
        if kind.is_dir() {
            if !src_resolved.is_dir()
                || !is_partial_copy_inner(&entry.path(), source_root, &src_resolved, depth + 1)
            {
                return false;
            }
        } else if kind.is_file() {
            if !file_is_prefix_of(&entry.path(), &src_resolved) {
                return false;
            }
        } else {
            return false;
        }
    }
    true
}

fn file_is_prefix_of(candidate: &Path, source: &Path) -> bool {
    let (Ok(cand_meta), Ok(src_meta)) = (fs::symlink_metadata(candidate), fs::metadata(source))
    else {
        return false;
    };
    if !cand_meta.is_file() || !src_meta.is_file() || cand_meta.len() > src_meta.len() {
        return false;
    }
    let mut remaining = cand_meta.len();
    if remaining == 0 {
        return true;
    }
    let (Ok(mut cand_file), Ok(mut src_file)) = (fs::File::open(candidate), fs::File::open(source))
    else {
        return false;
    };
    let chunk_size = remaining.min(COMPARE_CHUNK_BYTES as u64) as usize;
    let mut cand_buf = vec![0u8; chunk_size];
    let mut src_buf = vec![0u8; chunk_size];
    while remaining > 0 {
        let len = remaining.min(chunk_size as u64) as usize;
        if cand_file.read_exact(&mut cand_buf[..len]).is_err()
            || src_file.read_exact(&mut src_buf[..len]).is_err()
            || cand_buf[..len] != src_buf[..len]
        {
            return false;
        }
        remaining -= len as u64;
    }
    matches!(cand_file.read(&mut [0]), Ok(0))
}

/// 只看一层真实目录。调用者需为旧版目录提供归属校验，避免仅按命名误删用户目录。
pub(super) fn cleanup(parent: &Path, is_owned_legacy: impl Fn(&str, &Path) -> bool) {
    if !parent.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return;
    }
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|n| n.starts_with('.')) else {
            continue;
        };
        let Some((base, nonce)) = name.rsplit_once('-') else {
            continue;
        };
        let Some((prefix, pid)) = base.rsplit_once('-') else {
            continue;
        };
        let Some(pid) = pid
            .parse::<u32>()
            .ok()
            .filter(|_| !pid.starts_with(['+', '0']))
        else {
            continue;
        };
        if !entry.file_type().is_ok_and(|kind| kind.is_dir())
            || crate::sync_utils::process_is_alive(pid)
        {
            continue;
        }
        let path = entry.path();
        let owned = if prefix == PREFIX {
            nonce.len() == RANDOM_LEN
                && nonce.bytes().all(|b| b.is_ascii_alphanumeric())
                && has_staging_marker(&path)
                // 中断时 old 可能是唯一的可恢复副本。只回收带归属标记且仅含标记或 new 的复制现场。
                && fs::read_dir(&path).is_ok_and(|mut children| {
                    children.all(|child| {
                        child.is_ok_and(|child| {
                            let name = child.file_name();
                            name == STAGING_MARKER || name == "new"
                        })
                    })
                })
        } else {
            is_legacy_nonce(nonce) && is_owned_legacy(prefix, &path)
        };
        if !owned {
            continue;
        }
        if let Err(error) = fs::remove_dir_all(&path) {
            log::warn!("清理中断的复制临时目录失败 {}: {error}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_placement_restores_the_previous_directory() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("demo");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("data"), "original").unwrap();
        // The staged new directory disappeared before the final rename.
        assert!(replace(create(root.path()).unwrap(), &dest).is_err());
        assert_eq!(fs::read_to_string(dest.join("data")).unwrap(), "original");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
