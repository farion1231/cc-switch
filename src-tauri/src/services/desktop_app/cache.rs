use super::{platform, AppType, DesktopApps};
use crate::sync_utils::MutexExt;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

// An initialized None is a real cache hit (for example a CLI-only user).
// Keep the scan outside the map lock and coalesce simultaneous misses per app.
type TargetSlot = OnceLock<Option<Arc<platform::Target>>>;

#[derive(Default)]
pub(super) struct Installations {
    discovery: Arc<platform::Discovery>,
    slots: HashMap<AppType, Arc<TargetSlot>>,
}

impl Installations {
    fn invalidate(&mut self, app: &AppType) {
        self.slots.remove(app);
        // A fresh lookup must not consult a previous Appx or XDG index. Other
        // already-resolved apps keep their targets, including negative results.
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
        Ok(self.target_with(app, force_refresh, |index| {
            platform::find_target(app.as_str(), &home, index)
        }))
    }

    fn target_with(
        &self,
        app: &AppType,
        force_refresh: bool,
        find: impl FnOnce(&platform::Discovery) -> Option<platform::Target>,
    ) -> Option<Arc<platform::Target>> {
        let (slot, discovery) = {
            let mut cache = self.installations.lock_recover();
            if force_refresh {
                cache.invalidate(app);
            }
            let slot = cache.slots.entry(app.clone()).or_default().clone();
            (slot, cache.discovery.clone())
        };
        slot.get_or_init(|| find(&discovery).map(Arc::new)).clone()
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
                .and_then(Option::as_ref)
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
        PathBuf::from("/test/Codex")
    }

    #[test]
    fn caches_absence_and_presence_until_explicit_refresh() {
        let apps = DesktopApps::default();
        let app = AppType::Codex;
        assert!(apps.target_with(&app, false, |_| None).is_none());
        assert!(apps
            .target_with(&app, false, |_| panic!("cached absence"))
            .is_none());
        let installed = apps
            .target_with(&app, true, |_| Some(fake_target()))
            .unwrap();
        let cached = apps
            .target_with(&app, false, |_| panic!("cached target"))
            .unwrap();
        assert!(Arc::ptr_eq(&installed, &cached));
        assert!(apps.target_with(&app, true, |_| None).is_none());
    }

    #[test]
    fn shares_the_index_but_invalidates_only_the_failed_app() {
        let apps = DesktopApps::default();
        let index = apps.installations.lock_recover().discovery.clone();
        let app = AppType::Codex;
        let target = apps
            .target_with(&app, false, |d| {
                assert!(std::ptr::eq(d, index.as_ref()));
                Some(fake_target())
            })
            .unwrap();
        apps.target_with(&AppType::OpenCode, false, |d| {
            assert!(std::ptr::eq(d, index.as_ref()));
            None
        });
        apps.perform(&app, &target, || Ok(())).unwrap();
        assert!(apps
            .target_with(&app, false, |_| panic!("successful action"))
            .is_some());
        let error = apps
            .perform(&app, &target, || Err("launch failed".into()))
            .unwrap_err();
        assert_eq!(error, "launch failed");
        assert!(apps
            .target_with(&app, false, |d| {
                assert!(!std::ptr::eq(d, index.as_ref()));
                None
            })
            .is_none());
        assert!(apps
            .target_with(&AppType::OpenCode, false, |_| panic!("unrelated app"))
            .is_none());
    }

    #[test]
    fn late_lookup_or_action_cannot_overwrite_a_newer_refresh() {
        let apps = DesktopApps::default();
        let app = AppType::Codex;
        // Refresh while the original lookup is still outside the map lock.
        let old = apps
            .target_with(&app, false, |_| {
                apps.target_with(&app, true, |_| Some(fake_target()));
                Some(fake_target())
            })
            .unwrap();
        assert!(apps
            .perform(&app, &old, || Err("stale restart".into()))
            .is_err());
        let latest = apps
            .target_with(&app, false, |_| panic!("new target lost"))
            .unwrap();
        assert!(!Arc::ptr_eq(&old, &latest));
    }

    #[test]
    fn concurrent_requests_share_one_lookup() {
        let apps = DesktopApps::default();
        let ready = Barrier::new(4);
        let calls = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    ready.wait();
                    apps.target_with(&AppType::Codex, false, |_| {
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
        for app in ["claude", "gemini", "unknown"] {
            let status = apps.status(app, true).unwrap();
            assert!(!status.supported && !status.installed && !status.running);
            assert!(apps.run(app, super::super::Action::Launch).is_err());
        }
        assert!(apps.installations.lock_recover().slots.is_empty());
    }
}
