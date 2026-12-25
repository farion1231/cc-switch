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
    let mut total = None;
    for path in codex_state_db_paths(config_dir, config_text) {
        if !path.exists() || !codex_state_db_is_lockable(&path) {
            continue;
        }
        // 普通方式打开（只做 SELECT）：Codex 退出后 WAL 库的 -shm 会被清掉，
        // 只读连接在这种状态下能不能打开取决于 SQLite 版本，别赌。
        let Ok(conn) = rusqlite::Connection::open(&path) else {
            continue;
        };
        let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
        let count: rusqlite::Result<i64> = conn.query_row(
            "SELECT COUNT(*) FROM threads WHERE model_provider = ?1",
            [provider_id],
            |row| row.get(0),
        );
        if let Ok(count) = count {
            *total.get_or_insert(0) += usize::try_from(count).unwrap_or(0);
        }
    }
    total
}

/// The model Codex has on record for `thread_id`: the one the user last picked
/// for that thread. Codex writes it before a turn sends its first request, so
/// it is already the new model while a pre-turn compaction still names the old
/// one.
///
/// `None` when no state DB has the thread, or the row has no model. The
/// explicitly configured DB is listed last and wins.
pub(crate) fn thread_model(
    config_dir: &Path,
    config_text: &str,
    thread_id: &str,
) -> Option<String> {
    let mut found = None;
    for path in codex_state_db_paths(config_dir, config_text) {
        if !path.exists() || !codex_state_db_is_lockable(&path) {
            continue;
        }
        // Opened the same way as `count_threads_with_model_provider`, for the same reason.
        let Ok(conn) = rusqlite::Connection::open(&path) else {
            continue;
        };
        let _ = conn.busy_timeout(std::time::Duration::from_secs(1));
        let model: rusqlite::Result<Option<String>> = conn.query_row(
            "SELECT model FROM threads WHERE id = ?1",
            [thread_id],
            |row| row.get(0),
        );
        if let Ok(Some(model)) = model {
            if !model.trim().is_empty() {
                found = Some(model);
            }
        }
    }
    found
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

    fn write_threads(path: &Path, rows: &[(&str, Option<&str>)]) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        let conn = rusqlite::Connection::open(path).expect("open");
        conn.execute("CREATE TABLE threads (id TEXT PRIMARY KEY, model TEXT)", [])
            .expect("create table");
        for (id, model) in rows {
            conn.execute(
                "INSERT INTO threads (id, model) VALUES (?1, ?2)",
                rusqlite::params![id, model],
            )
            .expect("insert");
        }
    }

    #[test]
    fn thread_model_reads_the_model_codex_recorded() {
        let temp = tempdir().expect("tempdir");
        write_threads(
            &temp.path().join(CODEX_STATE_DB_FILENAME),
            &[("t1", Some("ccs-kimi/k3")), ("t2", None), ("t3", Some(" "))],
        );

        assert_eq!(
            thread_model(temp.path(), "", "t1").as_deref(),
            Some("ccs-kimi/k3")
        );
        assert_eq!(thread_model(temp.path(), "", "t2"), None);
        assert_eq!(thread_model(temp.path(), "", "t3"), None);
        assert_eq!(thread_model(temp.path(), "", "missing"), None);
    }

    #[test]
    fn thread_model_is_none_without_a_readable_db() {
        let temp = tempdir().expect("tempdir");
        assert_eq!(thread_model(temp.path(), "", "t1"), None);
        // A DB from a Codex version with a different schema: no `model` column.
        let path = temp.path().join(CODEX_STATE_DB_FILENAME);
        let conn = rusqlite::Connection::open(&path).expect("open");
        conn.execute("CREATE TABLE threads (id TEXT PRIMARY KEY)", [])
            .expect("create table");
        conn.execute("INSERT INTO threads (id) VALUES ('t1')", [])
            .expect("insert");
        assert_eq!(thread_model(temp.path(), "", "t1"), None);
        assert!(!temp.path().join("sqlite").exists());
    }

    #[test]
    fn thread_model_prefers_the_configured_sqlite_home() {
        let temp = tempdir().expect("tempdir");
        let sqlite_home = temp.path().join("elsewhere");
        write_threads(
            &temp.path().join(CODEX_STATE_DB_FILENAME),
            &[("t1", Some("stale"))],
        );
        write_threads(
            &sqlite_home.join(CODEX_STATE_DB_FILENAME),
            &[("t1", Some("fresh"))],
        );
        let config_text = format!("sqlite_home = '{}'\n", sqlite_home.display());

        assert_eq!(
            thread_model(temp.path(), &config_text, "t1").as_deref(),
            Some("fresh")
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
