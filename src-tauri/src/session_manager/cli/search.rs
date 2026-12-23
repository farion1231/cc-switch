//! `search <查询>`：在正文里做子串搜索（spec「设计 6」，决策 D17、D18、D20、D49–D52）。
//!
//! 「搜索消息正文」开关关闭时不同步，直接报 `content_search_disabled`。开启时先按六种情况决定
//! 搜索前要不要做限时增量同步（结果里的 `sync`），从上到下判断，先符合的生效：
//!
//! | 情况 | `sync` |
//! |---|---|
//! | 带了 `--no-sync` | `skipped_flag` |
//! | 最近一次完整同步距今不到 60 秒 | `skipped_fresh` |
//! | GUI 在运行 | `skipped_app_running` |
//! | 取到租约，在上限内完成 | `completed` |
//! | 取到租约，到了上限还没完成 | `timed_out` |
//! | 取不到租约 | `skipped_busy` |
//!
//! 「新鲜」用只读连接读 `content_synced_at` 判断，不取写入权；读不到（库不存在、从未完整同步、
//! 格式版本不同、读取出错）一律当作不新鲜，按原来的流程走（格式版本更高时由后面的流程报
//! `index_newer`）。
//!
//! 上限是整个搜索前同步（等租约、扫描、正文同步）的总耗时，从搜索前同步开始时算（D20、
//! D52）：等租约最多用这段时间，且不超过 1 秒；取到写入权后、扫描开始前先检查一次截止时间，
//! 已到就不扫描，按 `timed_out` 返回；之后的正文同步用同一个截止时间，在来源之间检查，正在
//! 进行的扫描和正在解析的来源不会被打断。同步之后以只读连接搜索。索引从未完整同步过（没有
//! `content_synced_at`）时报 `index_not_built`，限时同步已写入的部分保留。
//!
//! `skippedSources` 与 `incompleteProviders` 取库里存的最近一次完整同步的结果，与 `syncedAt`
//! 同一个读快照，所以带 `--no-sync`、GUI 在运行时也能报出。它们只决定 `incomplete`，不影响
//! `stale`（D49）。
//!
//! 顶层 `in` 是实际搜的范围：1–2 个 ASCII 字符的查询不搜 `tool`，因此一个范围都不剩时在同步
//! 之前报 `usage`（性能 spec「设计 6」，D109）。
//!
//! 含空格的查询默认还按各个词匹配，`--phrase` 只搜整串（多词 spec，D118）；顶层 `words`、`levels`
//! 只在真的按词匹配过时才有。

use std::time::{Duration, Instant};

use rusqlite::OptionalExtension;

use super::super::ownership::{self, ReadOnlyReason, WriteDecision};
use super::super::schema;
use super::super::search::{
    self, format_version, Access, SearchFilter, SessionIndex, SyncEnd, INDEX_VERSION,
};
use super::args::SearchArgs;
use super::list::IdGroups;
use super::output::{
    CliError, HitOut, LevelsOut, SearchHead, SearchOut, SearchTail, SyncState,
    SHORT_ASCII_TOOL_MESSAGE,
};
use super::sync::{scan_and_record, sync_content};
use super::Env;

/// 没有当场同步时，`syncedAt` 距今超过这么久就标 `stale`
pub(crate) const STALE_AFTER: Duration = Duration::from_secs(15 * 60);

/// 最近一次完整同步距今不到这么久时，搜索前不同步（`skipped_fresh`，D51）
pub(crate) const FRESH_FOR: Duration = Duration::from_secs(60);

/// 搜索前同步等别的写者释放租约最多等这么久（D52）；`sync` 子命令仍是 5 秒
pub(crate) const PRE_SEARCH_LEASE_WAIT: Duration = Duration::from_secs(1);

pub(crate) fn run(args: &SearchArgs, env: &Env<'_>) -> Result<SearchOut, CliError> {
    let defaults = SearchFilter::default();
    let filter = SearchFilter {
        providers: args.filters.providers.clone(),
        project_dir: args.filters.project.clone(),
        since: args.filters.since,
        until: args.filters.until,
        exclude_sessions: args.exclude_sessions.clone(),
        sessions: args.sessions.clone(),
        rank: args.rank,
        snippets_per_session: args.snippets.unwrap_or(defaults.snippets_per_session),
        snippet_chars: args.snippet_chars.unwrap_or(defaults.snippet_chars),
        scopes: args.scopes.clone(),
        match_words: !args.phrase,
    };
    let scopes = filter.searched_scopes(&args.query);
    if scopes.is_empty() {
        return Err(CliError::usage(SHORT_ASCII_TOOL_MESSAGE));
    }
    if !search::enabled() {
        return Err(CliError::disabled());
    }
    let sync = if args.no_sync {
        SyncState::SkippedFlag
    } else if synced_recently((env.now_ms)()) {
        SyncState::SkippedFresh
    } else {
        sync_before_search(args.sync_timeout, env)?
    };
    let found = search::search_filtered(&args.query, &filter, args.limit, Access::ReadOnly)?;
    let Some(synced_at) = found.synced_at else {
        return Err(CliError::not_built());
    };
    let levels = found.words.is_some().then(|| LevelsOut::from(found.levels));
    // 同 id 组按整张表计，与这次的过滤条件、`--limit` 无关（D74）
    let groups = IdGroups::stored(env);
    let hits = found
        .hits
        .into_iter()
        .map(|hit| {
            let mut hit = HitOut::from(hit);
            groups.annotate(&mut hit.session);
            hit
        })
        .collect();
    Ok(SearchOut {
        head: SearchHead {
            query: args.query.clone(),
            rank: found.rank,
            scopes,
            words: found.words,
        },
        hits,
        tail: SearchTail {
            total_sessions: found.total_sessions,
            levels,
            text_sessions: found.text_sessions,
            total_matches: found.total_matches,
            truncated: found.truncated,
            sync,
            stale: is_stale(sync, synced_at, (env.now_ms)()),
            incomplete: is_incomplete(found.skipped_sources, &found.incomplete_providers),
            skipped_sources: found.skipped_sources,
            incomplete_providers: found.incomplete_providers,
            synced_at: Some(synced_at),
        },
    })
}

/// 最近一次完整同步（`content_synced_at`）距 `now_ms` 不到 [`FRESH_FOR`]。读不到一律为 false。
fn synced_recently(now_ms: i64) -> bool {
    last_full_sync_at().is_some_and(|synced_at| {
        (i128::from(now_ms) - i128::from(synced_at)).abs() < FRESH_FOR.as_millis() as i128
    })
}

/// 以只读连接读 `content_synced_at`，不取写入权、不建库。库不存在、格式版本与本程序不同、
/// 没有 `index_state`、从未完整同步、读取出错时都是 `None`。
fn last_full_sync_at() -> Option<i64> {
    let path = search::index_path();
    if !path.is_file() {
        return None;
    }
    let index = SessionIndex::open_reader(&path).ok()?;
    if format_version(&index.conn).ok()? != INDEX_VERSION {
        return None;
    }
    if !schema::table_exists(&index.conn, "index_state").ok()? {
        return None;
    }
    index
        .conn
        .query_row(
            "SELECT value FROM index_state WHERE key = ?1",
            [schema::CONTENT_SYNCED_AT],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
}

/// 搜索前的限时增量同步。持有写入权的只有这一段，返回前释放。
///
/// 截止时间从这里开始算：取租约最多等 `timeout` 与 [`PRE_SEARCH_LEASE_WAIT`] 中较小的；取到
/// 之后先检查截止时间，已到就不扫描；扫描与正文同步用同一个截止时间，所以等租约用掉的时间
/// 不会再给同步一次。
fn sync_before_search(timeout: Duration, env: &Env<'_>) -> Result<SyncState, CliError> {
    let deadline = Instant::now().checked_add(timeout);
    let grant = match ownership::decide_write_within(timeout.min(PRE_SEARCH_LEASE_WAIT))? {
        WriteDecision::ReadOnly(ReadOnlyReason::AppRunning) => {
            return Ok(SyncState::SkippedAppRunning)
        }
        WriteDecision::ReadOnly(ReadOnlyReason::Busy) => return Ok(SyncState::SkippedBusy),
        WriteDecision::Writer(grant) => grant,
    };
    // 扫描本身不可中断：截止时间已到就不开始
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        drop(grant);
        return Ok(SyncState::TimedOut);
    }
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

/// `stale`（D49）：`sync` 是 `timed_out`；或者 `sync` 不是 `completed` 且 `syncedAt` 距今超过
/// 15 分钟。只看时间，与被跳过的来源无关
pub(crate) fn is_stale(sync: SyncState, synced_at: i64, now_ms: i64) -> bool {
    match sync {
        SyncState::TimedOut => true,
        SyncState::Completed => false,
        _ => i128::from(now_ms) - i128::from(synced_at) > STALE_AFTER.as_millis() as i128,
    }
}

/// `incomplete`（D49）：最近一次完整同步有来源被跳过，或有来源扫描不完整
pub(crate) fn is_incomplete(skipped_sources: usize, incomplete_providers: &[String]) -> bool {
    skipped_sources > 0 || !incomplete_providers.is_empty()
}
