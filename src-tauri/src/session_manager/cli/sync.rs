//! `sync`：扫描、写元数据快照；「搜索消息正文」开关开启时再做正文增量同步，没有时间上限
//! （spec「设计 6」，决策 D30）。
//!
//! - GUI 在运行（心跳新鲜）：不写入，报 `index_owned_by_app`。
//! - 另一个进程持有写入租约超过 5 秒：报 `index_busy`。
//! - 同步途中 GUI 启动：在来源之间让出，以 `index_owned_by_app` 结束，已写入的部分保留。
//! - 完整同步后 `content.skippedSources` 报出这一轮被跳过的来源数（D34）。
//!
//! 这里的扫描与 `search` 搜索前的同步共用 [`scan_and_record`]：CLI 自己扫描并以自己的写入权
//! 写快照，再把这份扫描交给紧接着的正文同步复用，不重复扫描。

use std::collections::HashSet;
use std::time::Instant;

use super::super::meta;
use super::super::ownership::{self, ReadOnlyReason, WriteDecision, WriteGrant};
use super::super::search::{self, IndexError, SyncEnd, SyncReport};
use super::super::SessionScan;
use super::output::{CliError, ContentOut, SyncOut};
use super::Env;

pub(crate) fn run(env: &Env<'_>) -> Result<SyncOut, CliError> {
    let started = Instant::now();
    let grant = match ownership::decide_write()? {
        WriteDecision::ReadOnly(ReadOnlyReason::AppRunning) => return Err(CliError::owned_by_app()),
        WriteDecision::ReadOnly(ReadOnlyReason::Busy) => return Err(CliError::busy()),
        WriteDecision::Writer(grant) => grant,
    };
    let recorded = scan_and_record(env, &grant)?;
    let content = if search::enabled() {
        let report = sync_content(&grant, recorded.scan, None)?;
        match report.end {
            SyncEnd::Completed => ContentOut {
                status: "synced",
                changed: Some(report.changed),
                total: Some(report.total),
                skipped_sources: Some(report.skipped),
            },
            SyncEnd::Yielded => {
                return Err(CliError::new(
                    super::output::ErrorCode::IndexOwnedByApp,
                    super::output::YIELDED_MESSAGE,
                ))
            }
            // 没有截止时间，不会超时；开关只在启动时读一次，同步途中不会变
            SyncEnd::TimedOut | SyncEnd::Disabled => {
                return Err(CliError::internal(format!(
                    "the content sync stopped early ({:?})",
                    report.end
                )))
            }
        }
    } else {
        ContentOut {
            status: "disabled",
            changed: None,
            total: None,
            skipped_sources: None,
        }
    };
    drop(grant);
    Ok(SyncOut {
        sessions: recorded.sessions,
        incomplete_providers: recorded.incomplete_providers,
        written: recorded.written,
        content,
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

/// 一次扫描及其快照的结果
pub(super) struct Recorded {
    pub scan: SessionScan,
    /// 扫描到的会话数
    pub sessions: usize,
    /// 本轮扫描不完整的来源，按扫描表的顺序
    pub incomplete_providers: Vec<String>,
    /// 快照是否写入了库
    pub written: bool,
}

/// 持有写入权时扫描并写元数据快照。快照写入失败不影响扫描结果（只记日志，`written` 为
/// false）；格式版本更高时报 `index_newer`。
pub(super) fn scan_and_record(env: &Env<'_>, grant: &WriteGrant) -> Result<Recorded, CliError> {
    let scan = (env.scan)();
    let written = match meta::record_snapshot(&scan, grant.access()) {
        Ok(written) => written,
        Err(error @ IndexError::Newer { .. }) => return Err(error.into()),
        Err(error) => {
            log::warn!("写入会话列表元数据快照失败: {error}");
            false
        }
    };
    Ok(Recorded {
        sessions: scan.sessions.len(),
        incomplete_providers: incomplete_providers(&scan.complete_providers),
        written,
        scan,
    })
}

/// 扫描表里不在 `complete` 中的来源
pub(super) fn incomplete_providers(complete: &HashSet<String>) -> Vec<String> {
    super::super::scanned_providers()
        .filter(|provider| !complete.contains(*provider))
        .map(str::to_string)
        .collect()
}

/// 用这份扫描做一轮正文增量同步（共用 `grant` 的租约），到 `deadline` 时在来源之间停下。
pub(super) fn sync_content(
    grant: &WriteGrant,
    scan: SessionScan,
    deadline: Option<Instant>,
) -> Result<SyncReport, IndexError> {
    super::super::offer_scan_to_index(scan);
    search::sync_blocking(grant, deadline)
}
