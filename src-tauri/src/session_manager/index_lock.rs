//! 会话正文索引的写入租约（spec「设计 4」）。
//!
//! 对索引同目录下的锁库 `session-index.writer.lock` 执行 `BEGIN IMMEDIATE`，借用 SQLite
//! 自身的文件锁保证同一时刻最多只有一个写者。锁库不存任何数据：租约只开事务、从不写入，
//! 所以锁库保持空文件，也不会产生日志文件。持有期间连接一直停在这个事务里；释放时回滚并
//! 关闭连接。进程崩溃时操作系统关闭连接，锁随之释放，不会残留。
//!
//! 租约是跨进程的硬保证；进程内的合并仍由 `search` 里的 `RUNNING` / `RERUN` 负责。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::Connection;

/// 锁库文件名，与 `session-index.db` 放在同一目录。
pub const LOCK_FILE: &str = "session-index.writer.lock";

/// 被占用时两次尝试之间的间隔。
const RETRY_INTERVAL: Duration = Duration::from_millis(20);

/// 索引文件同目录下的锁库路径。
pub fn lock_path(index_path: &Path) -> PathBuf {
    index_path.with_file_name(LOCK_FILE)
}

/// SQLite 报告的「被别的连接占用」。
pub fn is_busy(error: &rusqlite::Error) -> bool {
    error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
}

/// 已取得的写入租约；drop 即释放（回滚并关闭连接）。
pub struct WriterLease {
    conn: Connection,
}

impl WriterLease {
    /// 取租约，最多等待 `wait`（0 表示只试一次）。
    ///
    /// 被占用直到超时返回 `Ok(None)`，这是正常结果，不是错误；只有锁库打不开等
    /// 其他失败才返回 `Err`。
    pub fn acquire(path: &Path, wait: Duration) -> rusqlite::Result<Option<Self>> {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        // 不靠 SQLite 的忙等：等待上限由调用方给出，这里自己按短间隔重试
        conn.busy_timeout(Duration::ZERO)?;
        let deadline = Instant::now().checked_add(wait);
        loop {
            match conn.execute_batch("BEGIN IMMEDIATE") {
                Ok(()) => return Ok(Some(Self { conn })),
                Err(error) if is_busy(&error) => {
                    let remaining = match deadline {
                        Some(deadline) => deadline.saturating_duration_since(Instant::now()),
                        None => RETRY_INTERVAL,
                    };
                    if remaining.is_zero() {
                        return Ok(None);
                    }
                    std::thread::sleep(RETRY_INTERVAL.min(remaining));
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for WriterLease {
    fn drop(&mut self) {
        // 回滚失败也没关系：连接随后关闭，锁同样会释放
        if !self.conn.is_autocommit() {
            if let Err(error) = self.conn.execute_batch("ROLLBACK") {
                log::warn!("释放会话正文索引写入租约时回滚失败: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock_in(dir: &tempfile::TempDir) -> PathBuf {
        lock_path(&dir.path().join("session-index.db"))
    }

    #[test]
    fn lock_file_sits_next_to_the_index() {
        let path = lock_path(Path::new("/config/session-index.db"));
        assert_eq!(path, Path::new("/config/session-index.writer.lock"));
    }

    #[test]
    fn writer_lease_is_exclusive_and_released_on_drop() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = lock_in(&dir);

        let first = WriterLease::acquire(&path, Duration::ZERO)
            .unwrap()
            .expect("an unheld lease is acquired");
        assert!(
            WriterLease::acquire(&path, Duration::ZERO)
                .unwrap()
                .is_none(),
            "a second connection must not get the lease while it is held"
        );
        // 另一条普通连接同样拿不到写锁：租约就是锁库上的写事务
        let other = Connection::open(&path).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        let error = other.execute_batch("BEGIN IMMEDIATE").unwrap_err();
        assert!(is_busy(&error), "unexpected error: {error}");
        drop(other);

        drop(first);
        let second = WriterLease::acquire(&path, Duration::ZERO)
            .unwrap()
            .expect("the lease is free again after the holder is dropped");

        // 锁库里不写任何东西：没有表，也没有残留的日志文件
        drop(second);
        let conn = Connection::open(&path).unwrap();
        let tables: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))
            .unwrap();
        assert_eq!(tables, 0);
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        let mut journal = path.as_os_str().to_owned();
        journal.push("-journal");
        assert!(!Path::new(&journal).exists());
    }

    #[test]
    fn writer_lease_waits_within_its_budget() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = lock_in(&dir);

        // 持有者在等待上限内释放：取得成功
        let holder = WriterLease::acquire(&path, Duration::ZERO)
            .unwrap()
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(holder);
        });
        let started = Instant::now();
        let lease = WriterLease::acquire(&path, Duration::from_secs(5)).unwrap();
        let waited = started.elapsed();
        release.join().unwrap();
        assert!(
            lease.is_some(),
            "the lease is acquired once the holder lets go"
        );
        assert!(
            waited >= Duration::from_millis(150),
            "waited only {waited:?}"
        );
        assert!(waited < Duration::from_secs(5), "waited {waited:?}");

        // 一直不释放：超过上限返回「未取得」，而不是报错
        let started = Instant::now();
        let missed = WriterLease::acquire(&path, Duration::from_millis(300));
        let waited = started.elapsed();
        assert!(matches!(missed, Ok(None)));
        assert!(
            waited >= Duration::from_millis(300),
            "waited only {waited:?}"
        );
        assert!(waited < Duration::from_secs(2), "waited {waited:?}");
        drop(lease);
    }
}
