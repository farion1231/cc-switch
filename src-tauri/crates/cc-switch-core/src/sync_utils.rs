use std::sync::{Mutex, MutexGuard};

/// Finish an interrupted operation's rollback before resuming its original
/// panic. Callers keep their operation lock outside catch_unwind, so the lock
/// is still held during cleanup and is poisoned when the panic resumes.
/// This handles unwinding only, not process termination or an already committed
/// business transaction. Rollback must preserve the caller's conflict checks.
pub fn resume_after_rollback<T>(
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
pub trait MutexExt<T: ?Sized> {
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
pub fn lock_file_operation(lock: &Mutex<()>) -> MutexGuard<'_, ()> {
    lock.lock().unwrap_or_else(|poisoned| {
        let guard = poisoned.into_inner();
        lock.clear_poison();
        log::warn!("Recovered file operation lock after a panic");
        guard
    })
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

    #[test]
    fn lock_recover_reads_poisoned_mutex_without_clearing_poison() {
        let lock = Mutex::new(42);
        assert!(std::panic::catch_unwind(|| {
            let mut guard = lock.lock().unwrap();
            *guard = 99;
            panic!("poison");
        })
        .is_err());
        assert!(lock.is_poisoned());
        let guard = lock.lock_recover();
        assert_eq!(*guard, 99);
        drop(guard);
        assert!(lock.is_poisoned());
    }
}
