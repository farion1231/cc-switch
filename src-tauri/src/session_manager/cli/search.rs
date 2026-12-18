//! `search <查询>`：在正文里做子串搜索（spec「设计 6」，决策 D17、D18、D20）。
//!
//! 「搜索消息正文」开关关闭时不同步，直接报 `content_search_disabled`。开启时先按五种情况决定
//! 搜索前要不要做限时增量同步（结果里的 `sync`）：
//!
//! | 情况 | `sync` |
//! |---|---|
//! | GUI 在运行 | `skipped_app_running` |
//! | 带了 `--no-sync` | `skipped_flag` |
//! | 取到租约，在上限内完成 | `completed` |
//! | 取到租约，到了上限还没完成 | `timed_out` |
//! | 取不到租约 | `skipped_busy` |
//!
//! 上限是整个搜索前同步（等租约、扫描、正文同步）的总耗时，从搜索前同步开始时算（D20、
//! D46）：等租约最多用这段时间（不超过 5 秒），之后的扫描与正文同步用同一个截止时间。截止
//! 时间在来源之间检查，正在解析的来源不会被打断。同步之后以只读连接搜索。索引从未完整同步过（没有 `content_synced_at`）时报
//! `index_not_built`，限时同步已写入的部分保留。
//!
//! `skippedSources` 取库里存的最近一次完整同步的跳过数，与 `syncedAt` 同一个读快照，所以
//! 带 `--no-sync`、GUI 在运行时也能报出；大于 0 时 `stale` 为 true（D34）。

use std::time::{Duration, Instant};

use super::super::ownership::{self, ReadOnlyReason, WriteDecision};
use super::super::search::{self, Access, SearchFilter, SyncEnd};
use super::args::SearchArgs;
use super::output::{CliError, HitOut, SearchHead, SearchOut, SearchTail, SyncState};
use super::sync::{scan_and_record, sync_content};
use super::Env;

/// 没有当场同步时，`syncedAt` 距今超过这么久就标 `stale`
pub(crate) const STALE_AFTER: Duration = Duration::from_secs(15 * 60);

pub(crate) fn run(args: &SearchArgs, env: &Env<'_>) -> Result<SearchOut, CliError> {
    if !search::enabled() {
        return Err(CliError::disabled());
    }
    let sync = if args.no_sync {
        SyncState::SkippedFlag
    } else {
        sync_before_search(args.sync_timeout, env)?
    };
    let filter = SearchFilter {
        providers: args.filters.providers.clone(),
        project_dir: args.filters.project.clone(),
        since: args.filters.since,
        until: args.filters.until,
        exclude_sessions: args.exclude_sessions.clone(),
        rank: args.rank,
    };
    let found = search::search_filtered(&args.query, &filter, args.limit, Access::ReadOnly)?;
    let Some(synced_at) = found.synced_at else {
        return Err(CliError::not_built());
    };
    Ok(SearchOut {
        head: SearchHead {
            query: args.query.clone(),
            rank: found.rank,
        },
        hits: found.hits.into_iter().map(HitOut::from).collect(),
        tail: SearchTail {
            total_sessions: found.total_sessions,
            total_matches: found.total_matches,
            truncated: found.truncated,
            sync,
            stale: is_stale(sync, synced_at, found.skipped_sources, (env.now_ms)()),
            skipped_sources: found.skipped_sources,
            synced_at: Some(synced_at),
        },
    })
}

/// 搜索前的限时增量同步。持有写入权的只有这一段，返回前释放。
///
/// 截止时间从这里开始算：取租约最多等 `timeout` 与 5 秒中较小的（`decide_write_within`
/// 自己封顶 5 秒），取到之后扫描与正文同步用同一个截止时间，所以等租约用掉的时间不会再给
/// 同步一次。
fn sync_before_search(timeout: Duration, env: &Env<'_>) -> Result<SyncState, CliError> {
    let deadline = Instant::now().checked_add(timeout);
    let grant = match ownership::decide_write_within(timeout)? {
        WriteDecision::ReadOnly(ReadOnlyReason::AppRunning) => {
            return Ok(SyncState::SkippedAppRunning)
        }
        WriteDecision::ReadOnly(ReadOnlyReason::Busy) => return Ok(SyncState::SkippedBusy),
        WriteDecision::Writer(grant) => grant,
    };
    let recorded = scan_and_record(env, &grant)?;
    let state = match sync_content(&grant, recorded.scan, deadline) {
        Ok(report) => match report.end {
            SyncEnd::Completed => SyncState::Completed,
            SyncEnd::TimedOut => SyncState::TimedOut,
            // 同步途中 GUI 启动：写入已交还 GUI，由它负责新鲜度
            SyncEnd::Yielded => SyncState::SkippedAppRunning,
            SyncEnd::Disabled => return Err(CliError::disabled()),
        },
        Err(search::IndexError::Busy) => SyncState::SkippedBusy,
        Err(error) => return Err(error.into()),
    };
    drop(grant);
    Ok(state)
}

/// `stale`：`sync` 是 `timed_out`；或者 `sync` 不是 `completed` 且 `syncedAt` 距今超过 15 分钟；
/// 或者最近一次完整同步有来源被跳过（`skipped_sources` 大于 0）
pub(crate) fn is_stale(
    sync: SyncState,
    synced_at: i64,
    skipped_sources: usize,
    now_ms: i64,
) -> bool {
    if skipped_sources > 0 {
        return true;
    }
    match sync {
        SyncState::TimedOut => true,
        SyncState::Completed => false,
        _ => i128::from(now_ms) - i128::from(synced_at) > STALE_AFTER.as_millis() as i128,
    }
}
