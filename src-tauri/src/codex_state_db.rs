//! Locating Codex's per-thread state SQLite databases.
//!
//! Codex stores thread metadata in `state_5.sqlite`, normally inside the Codex
//! config dir (`CODEX_HOME` / `~/.codex`). The SQLite location can be moved with
//! the `sqlite_home` key in `config.toml` or the `CODEX_SQLITE_HOME` env var;
//! when set, a second DB lives there. Both history migration and the session
//! list's title lookup need the same resolution, so it lives here once.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use toml_edit::DocumentMut;

use crate::config::{get_home_dir, is_wsl_path};

/// Filename of Codex's per-thread state database. Codex bumps the version
/// number across releases; update this single source of truth when a new state
/// DB version ships.
pub(crate) const CODEX_STATE_DB_FILENAME: &str = "state_5.sqlite";

/// Env var that overrides the Codex SQLite state directory.
const CODEX_SQLITE_HOME_ENV: &str = "CODEX_SQLITE_HOME";

/// Resolve every candidate `state_5.sqlite` path: the config-dir DB,
/// `<config_dir>/sqlite/`, and last the one Codex is configured to keep
/// elsewhere (if any), so it wins when titles are merged in order.
///
/// `config_dir` is the Codex config dir (`~/.codex`); `config_text` is the raw
/// `config.toml` contents, used to detect a `sqlite_home` override.
pub(crate) fn codex_state_db_paths(config_dir: &Path, config_text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    push_unique_path(&mut paths, config_dir.join(CODEX_STATE_DB_FILENAME));
    // Codex Desktop 没写 sqlite_home 时也会把状态库放在 `<CODEX_HOME>/sqlite/` 下（#4289），
    // 只认根目录那份时统一会话历史迁不到真正在用的库，历史列表会变空。不存在的路径各
    // 调用方自己跳过。显式配置的库放最后：标题按顺序合并，后读到的覆盖前面的。
    push_unique_path(
        &mut paths,
        config_dir.join("sqlite").join(CODEX_STATE_DB_FILENAME),
    );
    // Codex lets SQLite state move away from CODEX_HOME; config takes precedence.
    // 显式配置的库即使和前面的候选重合，也挪到最后。
    if let Some(sqlite_home) =
        sqlite_home_from_codex_config(config_text).or_else(sqlite_home_from_env)
    {
        let explicit = sqlite_home.join(CODEX_STATE_DB_FILENAME);
        paths.retain(|path| path != &explicit);
        paths.push(explicit);
    }
    paths
}

/// How many threads the state DBs record under `provider_id`.
///
/// `None` when no state DB could be read at all (none on disk, all on WSL
/// paths, or no `threads.model_provider` column), so callers can tell "nothing
/// to do" apart from "can't tell".
pub(crate) fn count_threads_with_model_provider(
    config_dir: &Path,
    config_text: &str,
    provider_id: &str,
) -> Option<usize> {
    let mut ids = std::collections::HashSet::new();
    let mut readable = false;
    for (path, catalog) in history_indexes(config_dir, config_text) {
        if !path.exists() || !codex_state_db_is_lockable(&path) {
            continue;
        }
        if let Ok(Some(rows)) = thread_ids(&path, catalog, provider_id) {
            readable = true;
            ids.extend(rows.into_keys());
        }
    }
    readable.then_some(ids.len())
}

pub(crate) fn history_indexes(config_dir: &Path, config_text: &str) -> Vec<(PathBuf, bool)> {
    let mut indexes: Vec<_> = codex_state_db_paths(config_dir, config_text)
        .into_iter()
        .map(|p| (p, false))
        .collect();
    indexes.push((config_dir.join("sqlite/codex-dev.db"), true));
    indexes
}

/// 返回会话 ID 和归档标志，Desktop 只读本机的行。旧 schema 可能没有 archived。
pub(crate) fn thread_ids(
    path: &Path,
    catalog: bool,
    provider_id: &str,
) -> Result<Option<std::collections::BTreeMap<String, bool>>, crate::error::AppError> {
    use crate::database::Database;
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    let (table, id, local) = if catalog {
        (
            "local_thread_catalog",
            "thread_id",
            " AND host_id = 'local'",
        )
    } else {
        ("threads", "id", "")
    };
    if !Database::table_exists(&conn, table)?
        || !Database::has_column(&conn, table, "model_provider")?
    {
        return Ok(None);
    }
    let archived = if Database::has_column(&conn, table, "archived")? {
        "COALESCE(archived,0)"
    } else {
        "0"
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT {id}, {archived} FROM {table} WHERE model_provider = ?1{local}"
    ))?;
    let rows = stmt.query_map([provider_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(Some(rows.collect::<rusqlite::Result<_>>()?))
}

/// Whether CC Switch can open this state DB with SQLite locking intact.
///
/// Windows reaches a WSL distro's files through the `\\wsl$` /
/// `\\wsl.localhost` 9P redirector, which has no byte-range locks: every open
/// waits out the busy timeout and then fails with "database is locked". Such
/// DBs are skipped (migration counts zero rows, titles fall back to the
/// session index) instead of blocking each startup and session scan.
pub(crate) fn codex_state_db_is_lockable(path: &Path) -> bool {
    if !is_wsl_path(path) {
        return true;
    }
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        log::warn!(
            "Skipping Codex state DB on a WSL path (Windows cannot lock it): {}",
            path.display()
        );
    }
    false
}

fn push_unique_path(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.contains(&path) {
        paths.push(path);
    }
}

fn sqlite_home_from_codex_config(config_text: &str) -> Option<PathBuf> {
    let doc = config_text.parse::<DocumentMut>().ok()?;
    let raw = doc.get("sqlite_home")?.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(resolve_user_path(raw))
}

fn sqlite_home_from_env() -> Option<PathBuf> {
    let raw = std::env::var(CODEX_SQLITE_HOME_ENV).ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    Some(resolve_user_path(raw))
}

fn resolve_user_path(raw: &str) -> PathBuf {
    if raw == "~" {
        return get_home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return get_home_dir().join(rest);
    }
    if let Some(rest) = raw.strip_prefix("~\\") {
        return get_home_dir().join(rest);
    }
    PathBuf::from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn includes_config_sqlite_home() {
        let temp = tempdir().expect("tempdir");
        let sqlite_home = temp.path().join("sqlite-home");
        // 用 TOML 字面量字符串(单引号)承载路径：Windows 路径含反斜杠，basic string(双引号)
        // 会把 `\U`/`\s` 等当作非法转义导致解析失败。
        let config_text = format!("sqlite_home = '{}'\n", sqlite_home.display());

        let paths = codex_state_db_paths(temp.path(), &config_text);

        assert_eq!(
            paths,
            vec![
                temp.path().join(CODEX_STATE_DB_FILENAME),
                temp.path().join("sqlite").join(CODEX_STATE_DB_FILENAME),
                sqlite_home.join(CODEX_STATE_DB_FILENAME),
            ]
        );
    }

    #[test]
    fn includes_default_sqlite_subdir_without_override() {
        let temp = tempdir().expect("tempdir");
        let paths = codex_state_db_paths(temp.path(), "");
        assert!(paths.contains(&temp.path().join("sqlite").join(CODEX_STATE_DB_FILENAME)));
        assert_eq!(paths[0], temp.path().join(CODEX_STATE_DB_FILENAME));
    }

    #[test]
    fn explicit_sqlite_home_at_config_dir_stays_last() {
        let temp = tempdir().expect("tempdir");
        let config_text = format!("sqlite_home = '{}'\n", temp.path().display());
        let paths = codex_state_db_paths(temp.path(), &config_text);
        assert_eq!(
            paths,
            vec![
                temp.path().join("sqlite").join(CODEX_STATE_DB_FILENAME),
                temp.path().join(CODEX_STATE_DB_FILENAME),
            ]
        );
    }

    #[test]
    fn sqlite_subdir_is_not_listed_twice() {
        let temp = tempdir().expect("tempdir");
        let sqlite_home = temp.path().join("sqlite");
        let config_text = format!("sqlite_home = '{}'\n", sqlite_home.display());
        let paths = codex_state_db_paths(temp.path(), &config_text);
        assert_eq!(
            paths,
            vec![
                temp.path().join(CODEX_STATE_DB_FILENAME),
                sqlite_home.join(CODEX_STATE_DB_FILENAME),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn state_db_on_wsl_share_is_not_lockable() {
        assert!(!codex_state_db_is_lockable(Path::new(
            r"\\wsl.localhost\Ubuntu\home\user\.codex\state_5.sqlite"
        )));
        assert!(!codex_state_db_is_lockable(Path::new(
            r"\\wsl$\Ubuntu\home\user\.codex\state_5.sqlite"
        )));
        assert!(codex_state_db_is_lockable(Path::new(
            r"C:\Users\user\.codex\state_5.sqlite"
        )));
    }
}
