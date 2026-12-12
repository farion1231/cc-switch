use std::time::{Duration, Instant};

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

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
