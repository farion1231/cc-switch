//! 会话索引只由应用维护。空闲时无需写数据库，CLI 随时可以只读查询。

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::search::{self, IndexStatus};

const FIRST_BACKGROUND_SYNC_DELAY: Duration = Duration::from_secs(30);
const BACKGROUND_SYNC_INTERVAL: Duration = Duration::from_secs(10 * 60);
const RETRY_INTERVAL: Duration = Duration::from_secs(10);

/// 不依赖前端窗口，轻量模式下也会检查上一次未完成的同步。
pub(crate) fn start(on_status: impl Fn(IndexStatus) + Send + Sync + 'static) {
    let spawned = std::thread::Builder::new()
        .name("session-index-background".into())
        .spawn(move || {
            match search::clear_leftover_content() {
                Ok(true) => log::info!("「搜索消息正文」已关闭，已清空残留正文"),
                Ok(false) => {}
                Err(error) => log::warn!("启动时检查残留的会话正文失败: {error}"),
            }
            let started = Instant::now();
            let mut last = None;
            let on_status = Arc::new(on_status);
            loop {
                std::thread::sleep(RETRY_INTERVAL);
                if search::shutdown_requested() {
                    return;
                }
                if crate::scope::Feature::Sessions.apps().next().is_none() {
                    continue;
                }
                let now = Instant::now();
                let due = background_sync_due(started, last, now);
                let callback = Arc::clone(&on_status);
                if search::start_background_sync(due, move |status| callback(status)) && due {
                    last = Some(now);
                }
            }
        });
    if let Err(error) = spawned {
        log::warn!("启动会话索引后台同步失败: {error}");
    }
}

/// 此刻是否该启动后台同步：从未同步过时，启动满 [`FIRST_BACKGROUND_SYNC_DELAY`] 即到期；
/// 之后距上次满 [`BACKGROUND_SYNC_INTERVAL`] 到期。时间由调用方给，便于测试。
fn background_sync_due(started: Instant, last_sync: Option<Instant>, now: Instant) -> bool {
    match last_sync {
        None => now.saturating_duration_since(started) >= FIRST_BACKGROUND_SYNC_DELAY,
        Some(last) => now.saturating_duration_since(last) >= BACKGROUND_SYNC_INTERVAL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_sync_due_follows_initial_and_periodic_intervals() {
        let started = Instant::now();
        assert!(!background_sync_due(
            started,
            None,
            started + FIRST_BACKGROUND_SYNC_DELAY - Duration::from_secs(1)
        ));
        let first = started + FIRST_BACKGROUND_SYNC_DELAY;
        assert!(background_sync_due(started, None, first));
        assert!(!background_sync_due(
            started,
            Some(first),
            first + BACKGROUND_SYNC_INTERVAL - Duration::from_secs(1)
        ));
        assert!(background_sync_due(
            started,
            Some(first),
            first + BACKGROUND_SYNC_INTERVAL
        ));
    }
}
