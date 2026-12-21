//! `list`：读持久化的会话列表（spec「设计 6」）。
//!
//! - 默认直接读 `session_meta`；元数据从未写入过（或读不出来）时自动扫描一次，等同 `--refresh`。
//! - `--refresh`：先做一次真实扫描。取得写入权（写入判定见 `ownership::decide_write`）时写入
//!   快照，再按同样的条件从库里读出；没有写入权（GUI 在运行、取不到租约）时不打开写连接，
//!   扫描结果按同样的规则过滤、排序后照常返回。
//! - 格式版本更高的库不读不写，报 `index_newer`。

use std::cmp::Reverse;

use super::super::meta::{self, MetaFilter, MetaList};
use super::super::ownership::{self, WriteDecision};
use super::super::search::IndexError;
use super::super::{SessionMeta, SessionScan};
use super::args::{Filters, ListArgs};
use super::output::{CliError, ListOut, ListSummary, SessionOut};
use super::Env;

pub(crate) fn run(args: &ListArgs, env: &Env<'_>) -> Result<ListOut, CliError> {
    let filter = meta_filter(&args.filters, args.limit);
    let list = if args.refresh {
        refresh(&filter, env)?
    } else {
        read_or_scan(&filter, env)?
    };
    Ok(list_out(list))
}

/// 读 `session_meta`；元数据从未写入过（或读不出来）时自动扫描一次，等同 `--refresh`。
/// `show --session` 与 `list` 共用。
pub(super) fn read_or_scan(filter: &MetaFilter, env: &Env<'_>) -> Result<MetaList, CliError> {
    match meta::read_sessions(filter) {
        Ok(list) if list.scanned_at.is_some() => return Ok(list),
        Ok(_) => {}
        Err(error @ IndexError::Newer { .. }) => return Err(error.into()),
        Err(error) => log::warn!("读取会话列表元数据失败，改为扫描: {error}"),
    }
    refresh(filter, env)
}

fn refresh(filter: &MetaFilter, env: &Env<'_>) -> Result<MetaList, CliError> {
    let scan = (env.scan)();
    let scanned_at = (env.now_ms)();
    let decision = match ownership::decide_write() {
        Ok(decision) => Some(decision),
        Err(error @ IndexError::Newer { .. }) => return Err(error.into()),
        Err(error) => {
            log::warn!("写入判定失败，本次不写入会话列表元数据: {error}");
            None
        }
    };
    if let Some(WriteDecision::Writer(grant)) = decision {
        match meta::record_snapshot(&scan, grant.access()) {
            Ok(_) => {
                drop(grant);
                match meta::read_sessions(filter) {
                    Ok(list) => return Ok(list),
                    Err(error @ IndexError::Newer { .. }) => return Err(error.into()),
                    Err(error) => log::warn!("读取刚写入的会话列表元数据失败: {error}"),
                }
            }
            Err(error @ IndexError::Newer { .. }) => return Err(error.into()),
            Err(error) => log::warn!("写入会话列表元数据快照失败: {error}"),
        }
    }
    Ok(filter_scan(scan, filter, scanned_at))
}

fn meta_filter(filters: &Filters, limit: usize) -> MetaFilter {
    MetaFilter {
        providers: filters.providers.clone(),
        project_dir: filters.project.clone(),
        since: filters.since,
        until: filters.until,
        limit: Some(limit),
        offset: 0,
    }
}

fn list_out(list: MetaList) -> ListOut {
    let truncated = list.truncated();
    ListOut {
        sessions: list.sessions.into_iter().map(SessionOut::from).collect(),
        summary: ListSummary {
            total: list.total,
            truncated,
            scanned_at: list.scanned_at,
        },
    }
}

/// 不入库时在内存里套用与 [`meta::read_sessions`] 相同的条件与顺序：按来源、项目目录
/// （等于或在其下）、活跃时间（`last_active_at`，取不到用 `created_at`，两端都含）过滤，
/// 按活跃时间降序（都没有的排最后），再按来源、会话 id、来源路径排，截断到 `limit`。
pub(super) fn filter_scan(scan: SessionScan, filter: &MetaFilter, scanned_at: i64) -> MetaList {
    let base = filter.project_dir.as_deref().map(meta::project_dir_base);
    let mut sessions: Vec<SessionMeta> = scan
        .sessions
        .into_iter()
        .filter(|session| {
            let active = session.last_active_at.or(session.created_at);
            filter
                .providers
                .as_ref()
                .is_none_or(|providers| providers.contains(&session.provider_id))
                && base.as_deref().is_none_or(|base| {
                    session
                        .project_dir
                        .as_deref()
                        .is_some_and(|dir| project_dir_contains(base, dir))
                })
                && filter
                    .since
                    .is_none_or(|since| active.is_some_and(|at| at >= since))
                && filter
                    .until
                    .is_none_or(|until| active.is_some_and(|at| at <= until))
        })
        .collect();
    sessions.sort_by(|a, b| {
        let key = |s: &SessionMeta| {
            (
                Reverse(s.last_active_at.or(s.created_at).unwrap_or(0)),
                s.provider_id.clone(),
                s.session_id.clone(),
                s.source_path.clone().unwrap_or_default(),
            )
        };
        key(a).cmp(&key(b))
    });
    let total = sessions.len();
    if let Some(limit) = filter.limit {
        sessions.truncate(limit);
    }
    MetaList {
        sessions,
        total,
        offset: 0,
        scanned_at: Some(scanned_at),
    }
}

/// [`meta::project_dir_matches`] 的内存版：`dir` 去掉结尾分隔符后等于 `base`，或以
/// `base/`、`base\` 开头
pub(super) fn project_dir_contains(base: &str, dir: &str) -> bool {
    dir.trim_end_matches(['/', '\\']) == base
        || dir
            .strip_prefix(base)
            .is_some_and(|rest| rest.starts_with(['/', '\\']))
}
