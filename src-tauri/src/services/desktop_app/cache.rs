use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use super::{platform, DesktopApps};
use crate::app_config::AppType;
use crate::sync_utils::MutexExt;

const ABSENCE_TTL: Duration = Duration::from_secs(30);

// Present targets stay cached for the session; missing targets expire after ABSENCE_TTL
// so newly installed desktop apps are picked up automatically.
// Keep the scan outside the map lock and coalesce simultaneous misses per app.
#[derive(Clone)]
struct CachedTarget {
    target: Option<Arc<platform::Target>>,
    checked_at: Instant,
}

impl CachedTarget {
    fn is_expired(&self, now: Instant) -> bool {
        self.target.is_none() && now.saturating_duration_since(self.checked_at) >= ABSENCE_TTL
    }
}

type TargetSlot = OnceLock<CachedTarget>;

#[derive(Default)]
pub(super) struct Installations {
    discovery: Arc<platform::Discovery>,
    slots: HashMap<AppType, Arc<TargetSlot>>,
}

impl Installations {
    fn invalidate(&mut self, app: &AppType) {
        self.slots.remove(app);
        // A fresh lookup must not consult a previous Appx or XDG index. Other
        // already-resolved apps keep their targets.
        self.discovery = Arc::default();
    }
}

impl DesktopApps {
    pub(super) fn target(
        &self,
        app: &AppType,
        force_refresh: bool,
    ) -> Result<Option<Arc<platform::Target>>, String> {
        let home = crate::config::get_home_dir();
        if !home.is_absolute() {
            return Err("Unable to locate the home directory".into());
        }
        Ok(
            self.target_with_now(app, force_refresh, Instant::now(), |index| {
                platform::find_target(app, &home, index)
            }),
        )
    }

    fn target_with_now(
        &self,
        app: &AppType,
        force_refresh: bool,
        now: Instant,
        find: impl FnOnce(&platform::Discovery) -> Option<platform::Target>,
    ) -> Option<Arc<platform::Target>> {
        let (slot, discovery) = {
            let mut cache = self.installations.lock_recover();
            let expired = !force_refresh
                && cache
                    .slots
                    .get(app)
                    .and_then(|s| s.get())
                    .is_some_and(|entry| entry.is_expired(now));
            if force_refresh || expired {
                cache.invalidate(app);
            }
            let slot = cache.slots.entry(app.clone()).or_default().clone();
            (slot, cache.discovery.clone())
        };
        slot.get_or_init(|| CachedTarget {
            target: find(&discovery).map(Arc::new),
            checked_at: now,
        })
        .target
        .clone()
    }

    pub(super) fn perform(
        &self,
        app: &AppType,
        target: &Arc<platform::Target>,
        operation: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        operation().inspect_err(|_| {
            let mut cache = self.installations.lock_recover();
            // Don't let a slow, failed restart discard a newer manual refresh.
            if cache
                .slots
                .get(app)
                .and_then(|s| s.get())
                .and_then(|entry| entry.target.as_ref())
                .is_some_and(|current| Arc::ptr_eq(current, target))
            {
                cache.invalidate(app);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Barrier;

    // Cache tests never probe, launch, or stop anything on the host.
    fn fake_target() -> platform::Target {
        #[cfg(windows)]
        return platform::Target::application(PathBuf::from(r"C:\Test\Codex.exe"));
        #[cfg(target_os = "linux")]
        return platform::Target {
            launcher: PathBuf::from("/test/codex-desktop"),
            executable: PathBuf::from("/test/codex-desktop"),
        };
        #[cfg(target_os = "macos")]
        PathBuf::from("/test/Codex.app")
    }

    #[test]
    fn caches_absence_within_ttl_and_expires_after_ttl() {
        let apps = DesktopApps::default();
        let app = AppType::Codex;
        let t0 = Instant::now();
        assert!(apps.target_with_now(&app, false, t0, |_| None).is_none());
        assert!(apps
            .target_with_now(&app, false, t0 + Duration::from_secs(10), |_| {
                panic!("cached absence within TTL")
            })
            .is_none());

        // After ABSENCE_TTL, negative cache expires and re-probes.
        let installed = apps
            .target_with_now(&app, false, t0 + ABSENCE_TTL, |_| Some(fake_target()))
            .unwrap();
        let cached = apps
            .target_with_now(
                &app,
                false,
                t0 + ABSENCE_TTL + Duration::from_secs(600),
                |_| panic!("present target stays cached"),
            )
            .unwrap();
        assert!(Arc::ptr_eq(&installed, &cached));
        assert!(apps
            .target_with_now(
                &app,
                true,
                t0 + ABSENCE_TTL + Duration::from_secs(600),
                |_| None
            )
            .is_none());
    }

    #[test]
    fn shares_the_index_but_invalidates_only_the_failed_app() {
        let apps = DesktopApps::default();
        let now = Instant::now();
        let index = apps.installations.lock_recover().discovery.clone();
        let codex = AppType::Codex;
        let claude_desktop = AppType::ClaudeDesktop;
        let target = apps
            .target_with_now(&codex, false, now, |d| {
                assert!(std::ptr::eq(d, index.as_ref()));
                Some(fake_target())
            })
            .unwrap();
        apps.target_with_now(&claude_desktop, false, now, |d| {
            assert!(std::ptr::eq(d, index.as_ref()));
            None
        });
        apps.perform(&codex, &target, || Ok(())).unwrap();
        assert!(apps
            .target_with_now(&codex, false, now, |_| panic!("successful action"))
            .is_some());

        let error = apps
            .perform(&codex, &target, || Err("restart failed".into()))
            .unwrap_err();
        assert_eq!(error, "restart failed");
        assert!(apps
            .target_with_now(&codex, false, now, |d| {
                assert!(!std::ptr::eq(d, index.as_ref()));
                None
            })
            .is_none());
        assert!(apps
            .target_with_now(&claude_desktop, false, now, |_| panic!("unrelated app"))
            .is_none());
    }

    #[test]
    fn late_lookup_or_action_cannot_overwrite_a_newer_refresh() {
        let apps = DesktopApps::default();
        let now = Instant::now();
        let app = AppType::Codex;
        // Refresh while the original lookup is still outside the map lock.
        let old = apps
            .target_with_now(&app, false, now, |_| {
                apps.target_with_now(&app, true, now, |_| Some(fake_target()));
                Some(fake_target())
            })
            .unwrap();
        assert!(apps
            .perform(&app, &old, || Err("stale restart".into()))
            .is_err());
        let latest = apps
            .target_with_now(&app, false, now, |_| panic!("new target lost"))
            .unwrap();
        assert!(!Arc::ptr_eq(&old, &latest));
    }

    #[test]
    fn concurrent_requests_share_one_lookup() {
        let apps = DesktopApps::default();
        let now = Instant::now();
        let app = AppType::Codex;
        let ready = Barrier::new(4);
        let calls = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    ready.wait();
                    apps.target_with_now(&app, false, now, |_| {
                        calls.fetch_add(1, Ordering::Relaxed);
                        None
                    });
                });
            }
        });
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn unsupported_apps_never_start_discovery() {
        let apps = DesktopApps::default();
        for app in ["claude", "gemini", "opencode", "unknown"] {
            let status = apps.status(app, true).unwrap();
            assert!(!status.supported && !status.installed && !status.running);
            assert!(status.display_name.is_none());
            assert!(apps.restart(app).is_err());
        }
        assert!(apps.installations.lock_recover().slots.is_empty());
    }
}
