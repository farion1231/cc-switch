use std::time::{Duration, Instant};

/// Upper limit for an app to quit on its own before it is terminated. An idle Codex desktop
/// app takes just over 5 seconds on macOS.
#[cfg(not(windows))]
pub(super) const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// Windows can only ask windows to close. Apps that then stay in the tray never exit, so
/// every restart of theirs waits this long.
#[cfg(windows)]
pub(super) const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(5);
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Track only the original processes while waiting. Confirm with a fresh scan
/// once they disappear (a helper may have respawned) or before escalating.
pub(super) trait ProcessTracker {
    type Pid: Copy;

    fn matching_pids(&mut self) -> Result<Vec<Self::Pid>, String>;
    fn matches_pid(&mut self, pid: Self::Pid) -> bool;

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

// An Electron app's bundled CLI often runs the desktop executable itself as Node
// (DeepSeek Harness: `ELECTRON_RUN_AS_NODE=1 exec ".../DeepSeek Harness" cli.js`), so the
// image path alone cannot tell a terminal session from the desktop app. The desktop app's
// own Node children exit with it and need no tracking either.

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
        const EXE: &str = r"C:\Programs\DeepSeek Harness\DeepSeek Harness.exe";
        let runs_script = |args: &[&str]| {
            let args: Vec<String> = std::iter::once(&EXE)
                .chain(args)
                .map(|arg| arg.to_string())
                .collect();
            args_run_node_script(&args)
        };
        assert!(runs_script(&[
            "--expose-internals",
            r"C:\Programs\DeepSeek Harness\resources\app.asar\lib\cli.js",
            "web",
        ]));
        assert!(runs_script(&[r"C:\app.asar\subprocess\Runner.MJS"]));

        assert!(!runs_script(&[]));
        assert!(!runs_script(&["--hidden", "dsh://open/session"]));
        assert!(!runs_script(&[
            "--type=renderer",
            r"--user-data-dir=C:\Users\me\AppData\Roaming\DeepSeek Harness",
            "--js-flags=--max-old-space-size=4096",
        ]));
        // The executable's own path never counts.
        assert!(!args_run_node_script(&[r"C:\tools\node.js".to_string()]));
    }

    #[derive(Default)]
    struct Tracker {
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
