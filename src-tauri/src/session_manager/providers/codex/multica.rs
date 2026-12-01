//! Multica either keeps a rollout in the task's private Codex home or links
//! that home's sessions directory to a persistent issue/chat store.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::ScanStatus;
use crate::codex_rollout_file;

fn layouts() -> [(PathBuf, &'static [&'static str]); 2] {
    let workspaces = std::env::var_os("MULTICA_WORKSPACES_ROOT")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| crate::config::get_home_dir().join("multica_workspaces"));
    [
        (
            super::get_codex_config_dir().join("multica-sessions"),
            &["*", "*", "*"], // profile / agent / conversation
        ),
        (workspaces, &["*", "*", "codex-home", "sessions"]),
    ]
}

/// Walk only the store layout and Codex's flat or YYYY/MM/DD rollout layout.
/// In particular, never descend into the user's checkout or Multica's .repos.
fn matches_entry(prefix: &[&str], depth: usize, name: &OsStr, is_dir: bool) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    if let Some(expected) = prefix.get(depth) {
        return is_dir
            && match *expected {
                "*" => !name.starts_with('.'),
                literal => name == literal,
            };
    }
    let within_store = depth - prefix.len();
    if is_dir {
        return [4, 2, 2].get(within_store) == Some(&name.len())
            && name.bytes().all(|byte| byte.is_ascii_digit());
    }
    matches!(within_store, 0 | 3)
        && name.starts_with("rollout-")
        && codex_rollout_file::is_rollout_file(Path::new(name))
}

pub(super) fn rollout_files(status: &mut ScanStatus) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for (base, prefix) in layouts() {
        if !base.is_symlink() {
            collect_files(&base, prefix, 0, status, &mut files);
        }
    }
    files
}

fn collect_files(
    dir: &Path,
    prefix: &[&str],
    depth: usize,
    status: &mut ScanStatus,
    files: &mut Vec<PathBuf>,
) {
    for entry in status.entries(dir) {
        let Some(kind) = status.record(entry.file_type()) else {
            continue;
        };
        // Linked sessions are discovered at their actual store. Don't follow
        // directory links into another task, a checkout, or a cycle.
        if !matches_entry(prefix, depth, &entry.file_name(), kind.is_dir()) {
            continue;
        }
        if kind.is_dir() {
            collect_files(&entry.path(), prefix, depth + 1, status, files);
        } else if kind.is_file() {
            files.push(entry.path());
        }
    }
}

/// Validate the resolved file against the same layout as discovery. The
/// transcript reader gets its containing directory, never the workspace root.
pub(crate) fn resolve_source(source: &Path) -> Option<(PathBuf, PathBuf)> {
    let path = source.canonicalize().ok()?;
    if !path.is_file() {
        return None;
    }
    for (base, prefix) in layouts() {
        if base.is_symlink() {
            continue;
        }
        let Ok(base) = base.canonicalize() else {
            continue;
        };
        let Ok(relative) = path.strip_prefix(base) else {
            continue;
        };
        let depth = relative.iter().count();
        if depth > prefix.len()
            && relative
                .iter()
                .enumerate()
                .all(|(i, component)| matches_entry(prefix, i, component, i + 1 < depth))
        {
            return Some((path.parent()?.to_owned(), path));
        }
    }
    None
}
