//! `list`：读持久化的会话列表（spec「设计 6」）。
//!
//! - 默认直接读 `session_meta`；元数据从未写入过（或读不出来）时自动扫描一次，等同 `--refresh`。
//! - `--refresh`：先经 `ownership::decide_write` 判定写入权，再做一次真实扫描。有写入权时写入
//!   快照，再按同样的条件从库里读出；没有写入权（GUI 在运行、取不到租约）时不打开写连接，
//!   扫描结果按同样的规则过滤、排序后照常返回。
//! - 格式版本更高的库不读不写，报 `index_newer`。
//! - 每条会话标注同 id 组的大小（`sessionRecords`，见 [`IdGroups`]）：读库时按整张
//!   `session_meta` 计，不入库的扫描结果按本次扫描计。

use std::cmp::Reverse;
use std::collections::HashSet;

use super::super::meta::{self, MetaFilter, MetaList};
use super::super::ownership::{self, WriteDecision};
use super::super::search::IndexError;
use super::super::{SessionMeta, SessionScan};
use super::args::{Filters, ListArgs};
use super::output::{CliError, ListOut, ListSummary, SessionOut, Stamp};
use super::{Env, IdGroupCounts};

pub(crate) fn run(args: &ListArgs, env: &Env<'_>) -> Result<ListOut, CliError> {
    let filter = meta_filter(&args.filters, args.limit, args.offset);
    let listed = if args.refresh {
        refresh(&filter, env)?
    } else {
        read_or_scan(&filter, env)?
    };
    Ok(list_out(listed))
}

/// 同 id 组（spec「设计 2」，D58、D74）：`(provider_id, session_id)` 相同的记录。组的大小
/// 只是提示，与命中、列表不要求在同一个读快照里。
pub(super) enum IdGroups {
    /// 记录数大于 1 的组及其记录数
    Known(IdGroupCounts),
    /// 读取失败：不知道哪些 id 不唯一，精简档对每条会话都给出 `sourcePath`
    Unknown,
}

impl IdGroups {
    /// 按整张 `session_meta` 计；读取失败只记日志，按 [`IdGroups::Unknown`] 处理
    pub(super) fn stored(env: &Env<'_>) -> Self {
        match (env.id_groups)() {
            Ok(counts) => Self::Known(counts),
            Err(error) => {
                log::warn!("读取同 id 会话组失败，精简输出对每条会话都给出 sourcePath: {error}");
                Self::Unknown
            }
        }
    }

    /// 按一次扫描的结果计（不入库的内存路径）。与 `session_meta` 的主键一致，
    /// `(provider_id, session_id, source_path)` 相同的只算一条
    pub(super) fn scanned(sessions: &[SessionMeta]) -> Self {
        let records: HashSet<(&str, &str, &str)> = sessions
            .iter()
            .map(|session| {
                (
                    session.provider_id.as_str(),
                    session.session_id.as_str(),
                    session.source_path.as_deref().unwrap_or_default(),
                )
            })
            .collect();
        let mut counts = IdGroupCounts::new();
        for (provider_id, session_id, _) in records {
            *counts
                .entry((provider_id.to_string(), session_id.to_string()))
                .or_default() += 1;
        }
        counts.retain(|_, count| *count > 1);
        Self::Known(counts)
    }

    /// 填 `sessionRecords`（组大于 1 时）与精简档是否保留 `sourcePath`
    pub(super) fn annotate(&self, session: &mut SessionOut) {
        match self {
            Self::Known(counts) => {
                session.session_records = session.session_id.as_ref().and_then(|session_id| {
                    counts
                        .get(&(session.provider_id.clone(), session_id.clone()))
                        .copied()
                        .filter(|count| *count > 1)
                });
                session.needs_source_path =
                    session.session_id.is_none() || session.session_records.is_some();
            }
            Self::Unknown => {
                session.session_records = None;
                session.needs_source_path = true;
            }
        }
    }

    pub(super) fn session_out(&self, meta: SessionMeta) -> SessionOut {
        let mut session = SessionOut::from(meta);
        self.annotate(&mut session);
        session
    }
}

/// 读出的一页会话与它们所在的同 id 组
pub(super) struct Listed {
    pub list: MetaList,
    pub groups: IdGroups,
}

/// 读 `session_meta`；元数据从未写入过（或读不出来）时自动扫描一次，等同 `--refresh`。
/// `show --session` 与 `list` 共用。
pub(super) fn read_or_scan(filter: &MetaFilter, env: &Env<'_>) -> Result<Listed, CliError> {
    match meta::read_sessions(filter) {
        Ok(list) if list.scanned_at.is_some() => {
            return Ok(Listed {
                list,
                groups: IdGroups::stored(env),
            })
        }
        Ok(_) => {}
        Err(error @ IndexError::Newer { .. }) => return Err(error.into()),
        Err(error) => log::warn!("读取会话列表元数据失败，改为扫描: {error}"),
    }
    refresh(filter, env)
}

fn refresh(filter: &MetaFilter, env: &Env<'_>) -> Result<Listed, CliError> {
    // 写库的扫描从一开始就持有租约，避免把 GUI 已经删除的会话再写回去。
    let decision = match ownership::decide_write() {
        Ok(decision) => Some(decision),
        Err(error @ IndexError::Newer { .. }) => return Err(error.into()),
        Err(error) => {
            log::warn!("写入判定失败，本次不写入会话列表元数据: {error}");
            None
        }
    };
    let scan = (env.scan)();
    let scanned_at = (env.now_ms)();
    if let Some(WriteDecision::Writer(grant)) = decision {
        match meta::record_snapshot(&scan, grant.access()) {
            Ok(false) => {}
            Ok(true) => {
                drop(grant);
                match meta::read_sessions(filter) {
                    Ok(list) => {
                        return Ok(Listed {
                            list,
                            groups: IdGroups::stored(env),
                        })
                    }
                    Err(error @ IndexError::Newer { .. }) => return Err(error.into()),
                    Err(error) => log::warn!("读取刚写入的会话列表元数据失败: {error}"),
                }
            }
            Err(error @ IndexError::Newer { .. }) => return Err(error.into()),
            Err(error) => log::warn!("写入会话列表元数据快照失败: {error}"),
        }
    }
    let groups = IdGroups::scanned(&scan.sessions);
    Ok(Listed {
        list: filter_scan(scan, filter, scanned_at),
        groups,
    })
}

/// 只做一次内存扫描并按 `filter` 过滤，不触碰写入权也不写库（供 `show --session` 在持久化列表
/// 查不到新会话时回退使用，避免 GUI 运行时 `list --refresh` 不写库导致查不到新会话的死循环）。
pub(super) fn scan_in_memory(filter: &MetaFilter, env: &Env<'_>) -> Listed {
    let scan = (env.scan)();
    let scanned_at = (env.now_ms)();
    let groups = IdGroups::scanned(&scan.sessions);
    Listed {
        list: filter_scan(scan, filter, scanned_at),
        groups,
    }
}

fn meta_filter(filters: &Filters, limit: usize, offset: usize) -> MetaFilter {
    MetaFilter {
        providers: filters.providers.clone(),
        project_dir: filters.project.clone(),
        since: filters.since,
        until: filters.until,
        limit: Some(limit),
        offset,
        ..MetaFilter::default()
    }
}

fn list_out(Listed { list, groups }: Listed) -> ListOut {
    let truncated = list.truncated();
    let next_offset = truncated.then(|| list.next_offset());
    ListOut {
        sessions: list
            .sessions
            .into_iter()
            .map(|session| groups.session_out(session))
            .collect(),
        summary: ListSummary {
            total: list.total,
            truncated,
            next_offset,
            scanned_at: list.scanned_at.map(Stamp::from),
        },
    }
}

/// 不入库时在内存里套用与 [`meta::read_sessions`] 相同的条件与顺序：按来源、项目目录
/// （等于或在其下）、活跃时间（`last_active_at`，取不到用 `created_at`，两端都含）过滤，
/// 按活跃时间降序（都没有的排最后），再按来源、会话 id、来源路径排，截断到 `limit`。
pub(super) fn filter_scan(scan: SessionScan, filter: &MetaFilter, scanned_at: i64) -> MetaList {
    let base = filter.project_dir.as_deref().map(meta::project_dir_base);
    let providers = super::super::visible_providers(filter.providers.as_deref());
    let mut sessions: Vec<SessionMeta> = scan
        .sessions
        .into_iter()
        .filter(|session| {
            let active = session.last_active_at.or(session.created_at);
            providers.contains(&session.provider_id)
                && filter
                    .session_id
                    .as_deref()
                    .is_none_or(|id| session.session_id == id)
                && filter
                    .source_path
                    .as_deref()
                    .is_none_or(|path| session.source_path.as_deref() == Some(path))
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
    fn sort_key(s: &SessionMeta) -> (Reverse<i64>, &str, &str, &str) {
        (
            Reverse(s.last_active_at.or(s.created_at).unwrap_or(0)),
            s.provider_id.as_str(),
            s.session_id.as_str(),
            s.source_path.as_deref().unwrap_or_default(),
        )
    }
    sessions.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
    let total = sessions.len();
    let offset = filter.offset.min(total);
    sessions.drain(..offset);
    if let Some(limit) = filter.limit {
        sessions.truncate(limit);
    }
    MetaList {
        sessions,
        total,
        offset,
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
