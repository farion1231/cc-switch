//! 同盘复制的临时目录。正常返回由 TempDir 清理，进程中断后按目录名里的 PID 回收。

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const PREFIX: &str = ".cc-switch-copy";
const RANDOM_LEN: usize = 12;

pub(super) fn create(parent: &Path) -> std::io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(&format!("{PREFIX}-{}-", std::process::id()))
        .rand_bytes(RANDOM_LEN)
        .tempdir_in(parent)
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

/// 只看一层真实目录。调用者只识别自己写过的旧版前缀（不含 -PID-时间戳）。
pub(super) fn cleanup(parent: &Path, legacy_prefix: impl Fn(&str) -> bool) {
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
        let matches = if prefix == PREFIX {
            nonce.len() == RANDOM_LEN && nonce.bytes().all(|b| b.is_ascii_alphanumeric())
        } else {
            legacy_prefix(prefix) && is_legacy_nonce(nonce)
        };
        if !matches
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
            || crate::sync_utils::process_is_alive(pid)
        {
            continue;
        }
        let path = entry.path();
        // 中断时 old 可能是唯一的可恢复副本。只回收空目录或仅含 new 的复制现场。
        if prefix == PREFIX
            && !fs::read_dir(&path).is_ok_and(|mut children| {
                children.all(|child| child.is_ok_and(|child| child.file_name() == "new"))
            })
        {
            continue;
        }
        if let Err(error) = fs::remove_dir_all(&path) {
            log::warn!("清理中断的复制临时目录失败 {}: {error}", path.display());
        }
    }
}
