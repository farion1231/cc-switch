//! `show`：读取一个会话的正文片段，不依赖正文索引（spec「设计 6」，决策 D24）。
//!
//! - 会话由 `--provider` 加 `--source` 直接指定，或由 `--session` 在 `session_meta` 里按
//!   `session_id` 查（多于一个匹配报 `ambiguous_session`，没有匹配报 `not_found`）；元数据表
//!   从未写入过时先像 `list` 那样自动扫描一次（有写入权才入库），仍查不到才报 `not_found`。
//! - 来源先经 `content::validate_source` 校验，不通过一律报 `not_found`，消息里不带校验细节；
//!   通过后经 `load_transcript` 直接解析会话文件。不读正文索引、不写库、不看正文开关，
//!   GUI 在运行时也照常工作。
//! - 可见消息与正文索引的收录范围用的是同一个判断（`search::visible_message`）：用户与 Agent
//!   的 Text 块，跳过注入内容。`messageIndex` 是消息在整个会话里的原始序号，与搜索结果里的
//!   是同一个编号。
//! - `--around <index>`：以该序号的消息为中心，前后各取 `-n` 条；它不是可见消息时，以它之后
//!   最近的一条可见消息为中心，之后没有可见消息报 `not_found`。窗口在会话开头、结尾处收窄。
//! - `--from <index>`（不给选取方式时等同 `--from 0`）：从序号不小于它的第一条可见消息起顺序
//!   取 `-n` 条，之后没有可见消息时 `messages` 为空；`--tail`：最后 `-n` 条可见消息。
//! - 三种方式返回的最后一条之后还有可见消息时，`nextFrom` 是下一条的 `messageIndex`。
//! - `session` 带同 id 组的大小（`sessionRecords`）；`--session` 匹配到多条时报
//!   `ambiguous_session`，候选放进 `error.candidates`，按 `lastActiveAt` 降序。

use std::cmp::Reverse;

use super::super::meta::{self, MetaFilter};
use super::super::search::{first_match_char_offset, visible_message, IndexError};
use super::super::{content, load_transcript, SessionMeta};
use super::args::{ShowArgs, ShowSelect, ShowTarget};
use super::list::{self, IdGroups};
use super::output::{
    BareSession, CandidateOut, CliError, MessageOut, SessionOut, ShowOut, ShowSession, ShowSummary,
    Stamp,
};
use super::Env;

pub(crate) fn run(args: &ShowArgs, env: &Env<'_>) -> Result<ShowOut, CliError> {
    let (provider_id, source_path, known) = resolve(&args.target, env)?;
    // 校验不通过一律是 not_found，不把校验失败的原因（含路径）带出去
    if content::validate_source(&provider_id, &source_path).is_err() {
        log::debug!("show: source of provider {provider_id} failed validation");
        return Err(CliError::not_found(format!(
            "no readable session source for provider `{provider_id}` with the given source path"
        )));
    }
    let loaded = load_transcript(&provider_id, &source_path)
        .map_err(|error| CliError::internal(format!("failed to read the session: {error}")))?;
    let transcript = &loaded.transcript;
    // 与正文索引同一个可见性判断，但不按索引的 20,000 字符截断
    let rows: Vec<VisibleRow> = transcript
        .messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            let (role, text) = visible_message(message)?;
            Some(VisibleRow {
                index,
                role,
                text,
                ts: message.ts.map(Stamp::from),
            })
        })
        .collect();
    let (start, end) = window(&rows, args)?;
    let next_from = rows.get(end).map(|row| row.index);
    let messages = rows[start..end]
        .iter()
        .map(|row| {
            let (text, truncated, text_offset) =
                cut(&row.text, args.max_chars, args.match_text.as_deref());
            MessageOut {
                message_index: row.index,
                role: row.role,
                text,
                ts: row.ts,
                truncated,
                text_offset,
            }
        })
        .collect();
    let session = match known {
        Some(known) => ShowSession::Known(known),
        None => ShowSession::Bare(BareSession {
            provider_id,
            source_path,
        }),
    };
    Ok(ShowOut {
        session,
        messages,
        summary: ShowSummary {
            total_messages: rows.len(),
            next_from,
        },
    })
}

/// 一条可见消息：原始序号、角色、完整正文
struct VisibleRow {
    index: usize,
    role: &'static str,
    text: String,
    ts: Option<Stamp>,
}

/// 要显示的区间 `[start, end)`（可见消息的下标）
fn window(rows: &[VisibleRow], args: &ShowArgs) -> Result<(usize, usize), CliError> {
    match args.select {
        ShowSelect::Around(around) => {
            // 它之后（含它）最近的一条可见消息
            let center = rows.partition_point(|row| row.index < around);
            if center == rows.len() {
                return Err(CliError::not_found(format!(
                    "no visible message at or after messageIndex {around}"
                )));
            }
            let start = center.saturating_sub(args.n);
            let end = center
                .saturating_add(args.n)
                .saturating_add(1)
                .min(rows.len());
            Ok((start, end))
        }
        ShowSelect::From(from) => {
            let start = rows.partition_point(|row| row.index < from);
            let end = start.saturating_add(args.n).min(rows.len());
            Ok((start, end))
        }
        ShowSelect::Tail => Ok((rows.len().saturating_sub(args.n), rows.len())),
    }
}

/// 取 `max_chars` 个字符；0 不截断。返回文本、是否被截断、窗口起点（不从开头起时才有）。
///
/// 给了 `--match` 且消息被截断时，窗口起点 = 第一处匹配的起点 − `max_chars / 4`，
/// 下限 0、上限「消息字符数 − `max_chars`」；消息里没有匹配时与不带 `--match` 相同。
fn cut(text: &str, max_chars: usize, match_text: Option<&str>) -> (String, bool, Option<usize>) {
    if max_chars == 0 {
        return (text.to_string(), false, None);
    }
    let Some((end_byte, _)) = text.char_indices().nth(max_chars) else {
        return (text.to_string(), false, None);
    };
    let start = match_text
        .and_then(|query| first_match_char_offset(text, query))
        .map_or(0, |at| {
            let total = text.chars().count();
            at.saturating_sub(max_chars / 4)
                .min(total.saturating_sub(max_chars))
        });
    if start == 0 {
        return (text[..end_byte].to_string(), true, None);
    }
    let window: String = text.chars().skip(start).take(max_chars).collect();
    (window, true, Some(start))
}

/// 解析出要读的来源，以及 `session_meta` 里已知的会话信息（`--source` 时查不到不算错），
/// 已标注同 id 组
fn resolve(
    target: &ShowTarget,
    env: &Env<'_>,
) -> Result<(String, String, Option<SessionOut>), CliError> {
    match target {
        ShowTarget::Source {
            provider_id,
            source_path,
        } => {
            let known = match stored_sessions(Some(provider_id)) {
                Ok(sessions) => sessions
                    .into_iter()
                    .find(|session| session.source_path.as_deref() == Some(source_path.as_str())),
                // 元数据只是附带信息，`show` 不依赖它
                Err(error) => {
                    log::warn!("读取会话列表元数据失败，show 不带会话信息: {error}");
                    None
                }
            };
            let known = known.map(|meta| IdGroups::stored(env).session_out(meta));
            Ok((provider_id.clone(), source_path.clone(), known))
        }
        ShowTarget::Session {
            session_id,
            provider_id,
        } => {
            // 元数据从未写入过时先扫描一次（与 `list` 一致），仍查不到才是 not_found
            let filter = MetaFilter {
                providers: provider_id.as_ref().map(|id| vec![id.clone()]),
                ..MetaFilter::default()
            };
            let listed = list::read_or_scan(&filter, env)?;
            let mut matches: Vec<SessionMeta> = listed
                .list
                .sessions
                .into_iter()
                .filter(|session| {
                    session.session_id == *session_id
                        && session
                            .source_path
                            .as_deref()
                            .is_some_and(|p| !p.is_empty())
                })
                .collect();
            match matches.len() {
                0 => Err(CliError::not_found(format!(
                    "no session with id `{session_id}` in the saved session list; \
                     run `cc-switch-sessions list --refresh` or pass --provider and --source"
                ))),
                1 => {
                    let session = matches.remove(0);
                    let provider_id = session.provider_id.clone();
                    let source_path = session.source_path.clone().unwrap_or_default();
                    let session = listed.groups.session_out(session);
                    Ok((provider_id, source_path, Some(session)))
                }
                count => Err(CliError::ambiguous_session(
                    format!(
                        "session id `{session_id}` matches {count} sessions; \
                         pass --provider and --source of one of error.candidates"
                    ),
                    candidates(matches),
                )),
            }
        }
    }
}

/// `ambiguous_session` 的候选：按 `lastActiveAt` 降序（没有的排最后），再按来源、来源路径
fn candidates(matches: Vec<SessionMeta>) -> Vec<CandidateOut> {
    let mut candidates: Vec<CandidateOut> = matches
        .into_iter()
        .map(|session| CandidateOut {
            provider_id: session.provider_id,
            source_path: session.source_path.unwrap_or_default(),
            title: session.title,
            last_active_at: session.last_active_at.map(Stamp::from),
        })
        .collect();
    candidates.sort_by(|a, b| {
        (
            Reverse(a.last_active_at.map(|at| at.ms)),
            &a.provider_id,
            &a.source_path,
        )
            .cmp(&(
                Reverse(b.last_active_at.map(|at| at.ms)),
                &b.provider_id,
                &b.source_path,
            ))
    });
    candidates
}

/// `session_meta` 里（可选地限定来源）的全部会话
fn stored_sessions(provider_id: Option<&String>) -> Result<Vec<SessionMeta>, IndexError> {
    let filter = MetaFilter {
        providers: provider_id.map(|id| vec![id.clone()]),
        ..MetaFilter::default()
    };
    meta::read_sessions(&filter).map(|list| list.sessions)
}
