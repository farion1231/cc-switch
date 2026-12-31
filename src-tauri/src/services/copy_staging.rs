//! 同盘复制的临时目录。正常返回由 TempDir 清理，进程中断后按目录名里的 PID 与归属标记回收。

use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

const PREFIX: &str = ".cc-switch-copy";
const RANDOM_LEN: usize = 12;
const STAGING_MARKER: &str = ".cc-switch-copy-staging";
const STAGING_MARKER_CONTENT: &[u8] = b"cc-switch-copy-staging\n";
const LEGACY_MIN_AGE: Duration = Duration::from_secs(24 * 3600);
const MAX_PARTIAL_COPY_DEPTH: usize = 64;

pub(super) fn create(parent: &Path) -> io::Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("{PREFIX}-{}-", std::process::id()))
        .rand_bytes(RANDOM_LEN)
        .tempdir_in(parent)?;
    fs::write(dir.path().join(STAGING_MARKER), STAGING_MARKER_CONTENT)?;
    Ok(dir)
}

/// 替换 Skill 或插件镜像。新副本就位前保留旧目录，回滚失败时把恢复路径留给用户。
pub(super) fn replace(staging: tempfile::TempDir, dest: &Path) -> io::Result<()> {
    let previous = staging.path().join("old");
    let existed = match fs::rename(dest, &previous) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if let Err(error) = fs::rename(staging.path().join("new"), dest) {
        if existed {
            if let Err(restore_error) = fs::rename(&previous, dest) {
                let kept = staging.keep();
                return Err(io::Error::other(format!(
                    "{error}; restoring the previous copy failed: {restore_error}; previous copy kept at {}",
                    kept.join("old").display()
                )));
            }
        }
        return Err(error);
    }
    close(staging);
    Ok(())
}

pub(super) fn close(staging: tempfile::TempDir) {
    let path = staging.path().to_path_buf();
    if let Err(error) = staging.close() {
        log::warn!("清理复制暂存目录失败 {}: {error}", path.display());
    }
}

fn has_staging_marker(dir: &Path) -> bool {
    let marker = dir.join(STAGING_MARKER);
    marker
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() == STAGING_MARKER_CONTENT.len() as u64)
        && fs::read(&marker).ok().as_deref() == Some(STAGING_MARKER_CONTENT)
}

/// 旧版没有标记，仅接受至少一天前生成的 Unix 纳秒时间戳。
fn is_legacy_nonce(nonce: &str) -> bool {
    nonce.len() == 19
        && !nonce.starts_with(['0', '+'])
        && nonce.parse::<u64>().is_ok_and(|n| {
            (UNIX_EPOCH + Duration::from_nanos(n))
                .elapsed()
                .is_ok_and(|age| age >= LEGACY_MIN_AGE)
        })
}

// 无标记的旧副本必须逐项匹配来源。读取失败、越界链接或无法验证的条目一律保留。
pub(super) fn is_partial_copy_of(candidate: &Path, source: &Path) -> bool {
    let (Ok(root), Ok(copy)) = (source.canonicalize(), candidate.canonicalize()) else {
        return false;
    };
    root.is_dir()
        && !root.starts_with(&copy)
        && !copy.starts_with(&root)
        && matches!(matches_source(&copy, &root, &root, 0), Ok(true))
}

fn matches_source(copy: &Path, source: &Path, root: &Path, depth: usize) -> io::Result<bool> {
    if depth > MAX_PARTIAL_COPY_DEPTH {
        return Ok(false);
    }
    for entry in fs::read_dir(copy)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let src = source.join(entry.file_name()).canonicalize()?;
        if !src.starts_with(root) {
            return Ok(false);
        }
        let matches = if kind.is_dir() && src.is_dir() {
            matches_source(&entry.path(), &src, root, depth + 1)?
        } else if kind.is_file() && src.is_file() {
            file_is_prefix_of(&entry.path(), &src)?
        } else {
            false
        };
        if !matches {
            return Ok(false);
        }
    }
    Ok(true)
}

fn file_is_prefix_of(candidate: &Path, source: &Path) -> io::Result<bool> {
    let mut copy = fs::File::open(candidate)?;
    let mut original = fs::File::open(source)?;
    if copy.metadata()?.len() > original.metadata()?.len() {
        return Ok(false);
    }
    let mut a = [0; 16 * 1024];
    let mut b = [0; 16 * 1024];
    loop {
        let n = copy.read(&mut a)?;
        if n == 0 {
            return Ok(true);
        }
        original.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Ok(false);
        }
    }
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
