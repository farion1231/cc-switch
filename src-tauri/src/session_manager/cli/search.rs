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
//! 上限在来源之间检查，正在解析的来源不会被打断。同步之后以只读连接搜索。索引从未完整同步
//! 过（没有 `content_synced_at`）时报 `index_not_built`，限时同步已写入的部分保留。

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
            stale: is_stale(sync, synced_at, (env.now_ms)()),
            synced_at: Some(synced_at),
        },
    })
}

/// 搜索前的限时增量同步。持有写入权的只有这一段，返回前释放。
fn sync_before_search(timeout: Duration, env: &Env<'_>) -> Result<SyncState, CliError> {
    let grant = match ownership::decide_write()? {
        WriteDecision::ReadOnly(ReadOnlyReason::AppRunning) => {
            return Ok(SyncState::SkippedAppRunning)
        }
        WriteDecision::ReadOnly(ReadOnlyReason::Busy) => return Ok(SyncState::SkippedBusy),
        WriteDecision::Writer(grant) => grant,
    };
    // 上限从扫描开始算：扫描也是这次同步的一部分
    let deadline = Instant::now().checked_add(timeout);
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

/// `stale`：`sync` 是 `timed_out`；或者 `sync` 不是 `completed` 且 `syncedAt` 距今超过 15 分钟
pub(crate) fn is_stale(sync: SyncState, synced_at: i64, now_ms: i64) -> bool {
    match sync {
        SyncState::TimedOut => true,
        SyncState::Completed => false,
        _ => i128::from(now_ms) - i128::from(synced_at) > STALE_AFTER.as_millis() as i128,
    }
}
