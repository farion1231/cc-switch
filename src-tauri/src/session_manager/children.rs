//! 子来源：子代理转录（spec「设计 3」，D78–D80）。
//!
//! 子来源是父会话的一部分：它在正文索引里有自己的一行（`indexed_sources` 带
//! `parent_path` 与 `agent`），但不进会话列表、不进 `session_meta`。发现只在正文同步
//! （[`discover`]）与回读命中（[`TranscriptPaths::resolve`]）时做，列表扫描不变。
//!
//! 两个入口都按来源分发：[`discover`] 一次拿到一轮扫描的全部会话，因为有的来源（Codex）
//! 要遍历一次会话目录才能得出全部父子关系，不能逐个父会话去问。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::providers::{claude, codex, utils::ScanStatus};
use super::SessionMeta;

/// 一份子代理转录
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChildSource {
    pub provider_id: String,
    /// 转录本身的路径（正文索引里这个子来源的 `source_path`）
    pub source_path: String,
    /// 父会话的 `source_path`
    pub parent_path: String,
    /// 回读子转录的不透明标识，调用方原样传回 [`TranscriptPaths::resolve`]
    pub agent: String,
}

/// 一轮发现的结果
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ChildDiscovery {
    /// 找到的全部子来源；同一个父会话的子来源相邻，按路径排序
    pub sources: Vec<ChildSource>,
    /// 子来源没能读全的父会话 `(provider_id, 父会话的 source_path)`：清理时保留它们已收录的子来源
    pub incomplete_parents: HashSet<(String, String)>,
}

/// 给出一轮扫描的全部会话，找出它们的全部子来源。父会话文件已不在的不产出；
/// 某个父会话的子来源读不全时记进 `incomplete_parents`，已读到的照常返回。
pub(crate) fn discover(sessions: &[SessionMeta]) -> ChildDiscovery {
    let mut found = ChildDiscovery::default();
    discover_claude(sessions, &mut found);
    discover_codex(sessions, &mut found);
    found
}

/// 一次查询内复用目录枚举结果，不缓存文件归属或校验结果。
#[derive(Default)]
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub(crate) struct TranscriptPaths {
    codex_files: std::cell::OnceCell<Vec<PathBuf>>,
}

#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
impl TranscriptPaths {
    /// `(provider_id, 父会话的 source_path, agent)` 对应的转录路径；找不到（含 `agent` 不合法、
    /// 来源不支持子来源）时为 `None`。返回的路径与 [`discover`] 给出的 `source_path` 同形，
    /// 读取前仍要经来源校验。
    pub fn resolve(&self, provider_id: &str, parent_path: &str, agent: &str) -> Option<PathBuf> {
        // Codex 要打开父文件读线程关系。先校验父来源，并沿用压缩、解压后的同名文件回退。
        let parent = super::content::validate_source(provider_id, parent_path).ok()?;
        match provider_id {
            // 保留目录链接下的原始路径，子文件还要独立校验归属。
            "claude" => claude::subagent_transcript_path(Path::new(parent_path), agent),
            "codex" => codex::subagent_rollout_path(
                Path::new(&parent.load_path()),
                agent,
                &self.codex_files,
            ),
            _ => None,
        }
    }
}

/// Claude：每个会话文件旁的 `<会话id>/subagents/`（见 [`claude::subagent_transcripts`]）
fn discover_claude(sessions: &[SessionMeta], found: &mut ChildDiscovery) {
    let mut visited = HashSet::new();
    for session in sessions
        .iter()
        .filter(|session| session.provider_id == "claude")
    {
        let Some(parent_path) = session.source_path.as_deref() else {
            continue;
        };
        if !visited.insert(parent_path) {
            continue;
        }
        let mut status = ScanStatus::default();
        let transcripts = claude::subagent_transcripts(Path::new(parent_path), &mut status);
        if status.incomplete {
            found
                .incomplete_parents
                .insert((session.provider_id.clone(), parent_path.to_string()));
        }
        found
            .sources
            .extend(transcripts.into_iter().map(|(path, agent)| ChildSource {
                provider_id: session.provider_id.clone(),
                source_path: path.to_string_lossy().into_owned(),
                parent_path: parent_path.to_string(),
                agent,
            }));
    }
}

/// Codex：遍历会话根目录，子代理 rollout 沿 `parent_thread_id` 挂到最上层父线程（见
/// [`codex::subagent_rollouts`]）。读不了的目录或文件不知道属于哪个父会话，这时本轮全部
/// Codex 父会话都记为子来源没读全。
fn discover_codex(sessions: &[SessionMeta], found: &mut ChildDiscovery) {
    let mut status = ScanStatus::default();
    let rollouts = codex::subagent_rollouts(sessions, &mut status);
    if status.incomplete {
        found.incomplete_parents.extend(
            sessions
                .iter()
                .filter(|session| session.provider_id == "codex")
                .filter_map(|session| {
                    let parent_path = session.source_path.clone()?;
                    Some((session.provider_id.clone(), parent_path))
                }),
        );
    }
    found.sources.extend(
        rollouts
            .into_iter()
            .map(|(parent_path, path, agent)| ChildSource {
                provider_id: "codex".to_string(),
                source_path: path.to_string_lossy().into_owned(),
                parent_path,
                agent,
            }),
    );
}
