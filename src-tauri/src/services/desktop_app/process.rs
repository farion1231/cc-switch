use std::time::{Duration, Instant};

use crate::app_config::AppType;

/// Upper limit for an app to quit on its own before it is terminated. An idle Codex desktop
/// app takes just over 5 seconds on macOS.
#[cfg(not(windows))]
pub(super) const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// Windows can only ask windows to close. Apps that then stay in the tray never exit, so
/// every restart of theirs waits this long.
#[cfg(windows)]
pub(super) const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// Grok Build Desktop is also a code editor and may stop at a "save changes?" prompt.
const EDITOR_STOP_TIMEOUT: Duration = Duration::from_secs(15);
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(100);

fn is_editor(app: &AppType) -> bool {
    *app == AppType::GrokBuild
}

pub(super) fn graceful_stop_timeout(app: &AppType) -> Duration {
    if is_editor(app) {
        EDITOR_STOP_TIMEOUT
    } else {
        GRACEFUL_STOP_TIMEOUT
    }
}

/// Track only the original processes while waiting. Confirm with a fresh scan
/// once they disappear (a helper may have respawned) or before escalating.
pub(super) trait ProcessTracker {
    type Pid: Copy;

    fn matching_pids(&mut self) -> Result<Vec<Self::Pid>, String>;
    fn matches_pid(&mut self, pid: Self::Pid) -> bool;
    /// Whether this is the app itself rather than one of its helper processes.
    fn is_main_process(&mut self, pid: Self::Pid) -> bool;

    /// An editor that is still open may hold unsaved work, so it is never killed. Helpers
    /// that outlive it can be.
    fn ensure_can_terminate(
        &mut self,
        app: &AppType,
        remaining: &[Self::Pid],
        label: &str,
    ) -> Result<(), String> {
        if is_editor(app) && remaining.iter().any(|&pid| self.is_main_process(pid)) {
            return Err(format!(
                "{label} is still open. Close it yourself, then open it again"
            ));
        }
        Ok(())
    }

    fn wait_for_exit(
        &mut self,
        tracked: &mut Vec<Self::Pid>,
        timeout: Duration,
    ) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        loop {
            tracked.retain(|&pid| self.matches_pid(pid));
            if tracked.is_empty() || Instant::now() >= deadline {
                *tracked = self.matching_pids()?;
                if tracked.is_empty() || Instant::now() >= deadline {
                    return Ok(());
                }
            }
            std::thread::sleep(
                PROCESS_POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
}

// An Electron app can run its own executable as plain Node (Antigravity puts an `agy-node`
// wrapper on PATH: `ELECTRON_RUN_AS_NODE=1 exec ".../Antigravity Helper" script.js`), so the
// image path alone cannot tell such a script from the desktop app. The desktop app's own
// Node children exit with it and need no tracking either.

/// Whether a process environment puts an Electron executable in Node mode. This is what
/// Electron itself checks; argv is unreliable because `process.title` overwrites it.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub(super) fn env_selects_node_mode<'a>(entries: impl IntoIterator<Item = &'a [u8]>) -> bool {
    entries.into_iter().any(|entry| {
        entry
            .strip_prefix(b"ELECTRON_RUN_AS_NODE=")
            .is_some_and(|value| !value.is_empty())
    })
}

/// Chromium starts every helper of the desktop app with `--type=…`.
#[cfg(any(windows, target_os = "linux", test))]
pub(super) fn args_start_helper<'a>(args: impl IntoIterator<Item = &'a [u8]>) -> bool {
    args.into_iter().any(|arg| arg.starts_with(b"--type="))
}

/// Windows has no supported way to read another process's environment, so recognize the
/// script a Node-mode command line runs. Desktop and Chromium helper processes have none.
#[cfg(any(windows, test))]
pub(super) fn args_run_node_script(args: &[String]) -> bool {
    args.iter().skip(1).any(|arg| {
        let arg = arg.to_ascii_lowercase();
        arg == "--expose-internals"
            || (!arg.starts_with('-')
                && [".js", ".mjs", ".cjs"].iter().any(|ext| arg.ends_with(ext)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn node_mode_is_read_from_the_environment() {
        let env = |entries: &[&'static str]| {
            env_selects_node_mode(entries.iter().map(|entry| entry.as_bytes()))
        };
        assert!(env(&["PATH=/usr/bin", "ELECTRON_RUN_AS_NODE=1"]));
        // Electron ignores an empty value.
        assert!(!env(&["ELECTRON_RUN_AS_NODE="]));
        assert!(!env(&["PATH=/usr/bin", "NOT_ELECTRON_RUN_AS_NODE=1"]));
    }

    #[test]
    fn node_scripts_are_told_apart_from_desktop_command_lines() {
        const EXE: &str = r"C:\Programs\Antigravity\Antigravity.exe";
        let runs_script = |args: &[&str]| {
            let args: Vec<String> = std::iter::once(&EXE)
                .chain(args)
                .map(|arg| arg.to_string())
                .collect();
            args_run_node_script(&args)
        };
        assert!(runs_script(&[
            "--expose-internals",
            r"C:\work\server.js",
            "--port=3000",
        ]));
        assert!(runs_script(&[r"C:\app.asar\subprocess\Runner.MJS"]));

        assert!(!runs_script(&[]));
        assert!(!runs_script(&["--hidden", "antigravity://open/session"]));
        assert!(!runs_script(&[
            "--type=renderer",
            r"--user-data-dir=C:\Users\me\AppData\Roaming\Antigravity",
            "--js-flags=--max-old-space-size=4096",
        ]));
        // The executable's own path never counts.
        assert!(!args_run_node_script(&[r"C:\tools\node.js".to_string()]));
    }

    #[test]
    fn helpers_are_told_apart_from_the_app_itself() {
        let helper = |args: &[&'static str]| args_start_helper(args.iter().map(|a| a.as_bytes()));
        assert!(helper(&["/opt/GrokBuild/cursor", "--type=renderer"]));
        assert!(!helper(&["/opt/GrokBuild/cursor", "/work/project"]));
    }

    #[test]
    fn an_open_editor_is_never_terminated() {
        let mut tracker = Tracker {
            main: Some(41),
            ..Default::default()
        };
        let mut check = |app, pids: &[u32]| tracker.ensure_can_terminate(&app, pids, "App").is_ok();
        assert!(!check(AppType::GrokBuild, &[41, 42]));
        // The window closed and only helpers are left behind.
        assert!(check(AppType::GrokBuild, &[42]));
        assert!(check(AppType::Codex, &[41, 42]));
    }

    #[derive(Default)]
    struct Tracker {
        main: Option<u32>,
        scans: VecDeque<Result<Vec<u32>, String>>,
        checks: Vec<u32>,
    }

    impl ProcessTracker for Tracker {
        type Pid = u32;

        fn matching_pids(&mut self) -> Result<Vec<u32>, String> {
            self.scans.pop_front().expect("unexpected full scan")
        }

        fn matches_pid(&mut self, pid: u32) -> bool {
            self.checks.push(pid);
            self.checks.len() == 1
        }

        fn is_main_process(&mut self, pid: u32) -> bool {
            self.main == Some(pid)
        }
    }

    #[test]
    fn only_rescans_when_tracked_pids_exit_and_follows_replacements() {
        let mut tracker = Tracker::default();
        tracker.scans.extend([Ok(vec![25]), Ok(vec![])]);
        let mut pids = vec![21, 22];
        tracker
            .wait_for_exit(&mut pids, GRACEFUL_STOP_TIMEOUT)
            .unwrap();
        assert!(pids.is_empty());
        assert_eq!(tracker.checks, [21, 22, 21, 25]);
        assert!(tracker.scans.is_empty());
    }

    #[test]
    fn timeout_returns_only_freshly_matched_pids_and_propagates_scan_errors() {
        let mut tracker = Tracker::default();
        tracker
            .scans
            .extend([Ok(vec![32]), Err("scan failed".into())]);
        let mut pids = vec![31];
        tracker.wait_for_exit(&mut pids, Duration::ZERO).unwrap();
        assert_eq!(pids, [32]);
        assert_eq!(
            tracker.wait_for_exit(&mut pids, Duration::ZERO),
            Err("scan failed".into())
        );
    }
}
