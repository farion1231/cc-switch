use std::sync::{Mutex, MutexGuard};

/// 清理残留锁和复制临时目录时，只有确认进程已经退出才允许回收。
#[cfg(unix)]
pub(crate) fn process_is_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return true;
    };
    // SAFETY: 信号 0 只检查进程是否存在。无权限等错误不能证明进程已退出。
    pid == 0
        || unsafe { libc::kill(pid, 0) } == 0
        || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Windows：按 pid 打开进程；只有系统明确回答“没有这个进程”（`ERROR_INVALID_PARAMETER`）
/// 或进程已退出才算不在，拒绝访问等其它失败一律按活着处理。
#[cfg(windows)]
pub(crate) fn process_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return true;
    }
    // SAFETY: 只查询；句柄在下面关掉。
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        // SAFETY: 紧跟在失败的 OpenProcess 之后读取本线程的错误码。
        return unsafe { GetLastError() } != ERROR_INVALID_PARAMETER;
    }
    let mut exit_code = 0u32;
    // SAFETY: 句柄有效，输出参数指向本地变量。
    let queried = unsafe { GetExitCodeProcess(handle, &mut exit_code) } != 0;
    // SAFETY: OpenProcess 返回的句柄只关这一次。
    unsafe { CloseHandle(handle) };
    !queried || exit_code == STILL_ACTIVE as u32
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn process_is_alive(_pid: u32) -> bool {
    true
}

/// Finish an interrupted operation's rollback before resuming its original
/// panic. Callers keep their operation lock outside catch_unwind, so the lock
/// is still held during cleanup and is poisoned when the panic resumes.
/// This handles unwinding only, not process termination or an already committed
/// business transaction. Rollback must preserve the caller's conflict checks.
pub(crate) fn resume_after_rollback<T>(
    outcome: std::thread::Result<T>,
    rollback: impl FnOnce() -> Result<(), crate::error::AppError>,
) -> T {
    match outcome {
        Ok(result) => result,
        Err(payload) => {
            // Rollback (including logging an I/O failure) must not replace the
            // original panic or prevent an outer file scope from rolling back.
            let cleanup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Err(error) = rollback() {
                    log::error!("Rollback after panic failed: {error}");
                }
            }));
            if let Err(secondary) = cleanup {
                // The panic hook has reported it. An arbitrary payload's Drop
                // can itself panic, so do not drop it while preserving payload.
                std::mem::forget(secondary);
            }
            std::panic::resume_unwind(payload)
        }
    }
}

/// Lock a std `Mutex`, taking the guard even if a panic poisoned it. The poison
/// flag stays set; call `clear_poison` where the caller resets the value.
pub(crate) trait MutexExt<T: ?Sized> {
    fn lock_recover(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> MutexExt<T> for Mutex<T> {
    fn lock_recover(&self) -> MutexGuard<'_, T> {
        self.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Serialize file operations without making one panicking caller disable the
/// file for the rest of the process. These locks contain no in-memory state;
/// callers must still reload/validate files and use their normal atomic writes
/// and rollback paths. Never use this for a lock protecting a database or cache.
pub(crate) fn lock_file_operation(lock: &Mutex<()>) -> MutexGuard<'_, ()> {
    lock.lock().unwrap_or_else(|poisoned| {
        let guard = poisoned.into_inner();
        lock.clear_poison();
        log::warn!("Recovered file operation lock after a panic");
        guard
    })
}

#[cfg(test)]
pub(crate) fn in_isolated_process(test_name: &str) -> bool {
    const CHILD: &str = "CC_SWITCH_LOCK_TEST_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test_name) {
        return true;
    }
    // Poisoning a process-wide lock must not race unrelated tests in the same
    // binary. Give the child an isolated home as well as isolated static locks.
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".cc-switch");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("cc-switch.db"), []).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test_name, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, test_name)
        .env("CC_SWITCH_TEST_HOME", home.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    // --exact 匹配不到测试时 libtest 也返回 0，测试改名后不能空跑通过。
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed"),
        "isolated poison test failed or did not run:\n{}\n{}",
        stdout,
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_failure_preserves_original_panic_and_outer_cleanup() {
        for rollback_panics in [false, true] {
            let cleaned = std::cell::Cell::new(false);
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let inner = std::panic::catch_unwind(|| {
                    let original = std::panic::catch_unwind(|| panic!("original"));
                    resume_after_rollback(original, || {
                        if rollback_panics {
                            panic!("rollback also panicked");
                        }
                        Err(crate::error::AppError::Message("rollback failed".into()))
                    });
                });
                resume_after_rollback(inner, || {
                    cleaned.set(true);
                    Ok(())
                });
            }));
            assert!(cleaned.get());
            assert_eq!(
                caught.unwrap_err().downcast_ref::<&str>(),
                Some(&"original")
            );
        }
    }

    #[test]
    fn file_operation_lock_recovers_and_still_excludes_other_callers() {
        let lock = Mutex::new(());
        assert!(std::panic::catch_unwind(|| {
            let _guard = lock_file_operation(&lock);
            panic!("file operation interrupted");
        })
        .is_err());
        assert!(lock.is_poisoned());
        let guard = lock_file_operation(&lock);
        assert!(!lock.is_poisoned());
        assert!(matches!(
            lock.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        drop(guard);
        assert!(lock.try_lock().is_ok());
    }
}
