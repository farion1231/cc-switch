//! `show`：读取一个会话的正文片段，不依赖正文索引（spec「设计 6」，决策 D24）。
//!
//! - 会话由 `--provider` 加 `--source` 直接指定，或由 `--session` 在 `session_meta` 里按
//!   `session_id` 查（多于一个匹配报 `ambiguous_session`，没有匹配报 `not_found`）；元数据表
//!   从未写入过时先像 `list` 那样自动扫描一次（有写入权才入库），仍查不到才报 `not_found`。
//! - `--agent <agent>`（召回补齐 spec「设计 6」，D90）：先照上面解析出父会话，再由
//!   `children::transcript_path` 得到这份子代理转录的路径（找不到报 `not_found`），读它而不是
//!   父会话文件。`session` 仍是父会话，顶层回显 `agent`；子代理转录没有工具行。
//! - 来源先经 `content::validate_source` 校验，不通过一律报 `not_found`，消息里不带校验细节；
//!   通过后经 `load_validated` 直接解析会话文件。不读正文索引、不写库、不看正文开关，
//!   GUI 在运行时也照常工作。
//! - 可见消息与正文索引的收录范围用的是同一个判断（`search::visible_message`）：用户与 Agent
//!   的 Text 块，跳过注入内容。`--tools` 时只有工具行的消息也可见；工具行由正文索引同一个函数
//!   （`tool_rows::tool_rows`）生成，所以是遮盖后的。一条消息既有正文又有工具行时返回两个
//!   元素、正文在前，`messageIndex` 相同；`-n`、`totalMessages`、`nextFrom` 都按消息计。
//!   `messageIndex` 是消息在整份转录里的原始序号，与搜索结果里的是同一个编号。
//! - `--around <index>`：以该序号的消息为中心，前后各取 `-n` 条。它只有工具行时，不带
//!   `--tools` 也把它（工具行）作为中心返回，邻居仍只取正文消息，`totalMessages` 不计它；
//!   它既无正文也无工具行时，以它之后最近的一条可见消息为中心，之后没有可见消息报
//!   `not_found`。窗口在会话开头、结尾处收窄。
//! - `--from <index>`（不给选取方式时等同 `--from 0`）：从序号不小于它的第一条可见消息起顺序
//!   取 `-n` 条，之后没有可见消息时 `messages` 为空；`--tail`：最后 `-n` 条可见消息。
//! - 三种方式返回的最后一条之后还有可见消息时，`nextFrom` 是下一条的 `messageIndex`。
//! - `session` 带同 id 组的大小（`sessionRecords`）；`--session` 匹配到多条时报
//!   `ambiguous_session`，候选放进 `error.candidates`，按 `lastActiveAt` 降序。

use std::cmp::Reverse;

use super::super::children;
use super::super::meta::{self, MetaFilter};
use super::super::model::SessionMessage;
use super::super::search::{
    first_match_char_offset, message_anchor, truncate_chars, visible_message, IndexError,
    MessageRow, SearchScope, MAX_ROW_CHARS,
};
use super::super::tool_rows::tool_rows_with_source;
use super::super::{content, load_validated, SessionMeta};
use super::args::{ShowArgs, ShowSelect, ShowTarget};
use super::list::{self, IdGroups};
use super::output::{
    BareSession, CandidateOut, CliError, MessageOut, SessionOut, ShowOut, ShowSession, ShowSummary,
    Stamp,
};
use super::Env;

pub(crate) fn run(args: &ShowArgs, env: &Env<'_>) -> Result<ShowOut, CliError> {
    let (provider_id, parent_path, known) = resolve(&args.target, env)?;
    let source_path = match args.agent.as_deref() {
        None => parent_path.clone(),
        Some(agent) => children::transcript_path(&provider_id, &parent_path, agent)
            .map(|path| path.to_string_lossy().into_owned())
            .ok_or_else(|| {
                CliError::not_found(format!(
                    "this session has no subagent transcript `{agent}`; \
                     pass the `agent` of a search excerpt as is"
                ))
            })?,
    };
    // 校验不通过一律是 not_found，不把校验失败的原因（含路径）带出去
    let Ok(validated) = content::validate_source(&provider_id, &source_path) else {
        log::debug!("show: source of provider {provider_id} failed validation");
        return Err(CliError::not_found(format!(
            "no readable session source for provider `{provider_id}` with the given source path"
        )));
    };
    let (transcript, _) = load_validated(&validated)
        .map_err(|error| CliError::internal(format!("failed to read the session: {error}")))?;
    let messages = &transcript.messages;
    // 子代理转录只有正文（spec「设计 1」）
    let main_source = args.agent.is_none();
    let tools = args.tools
        || matches!(
            &args.select,
            ShowSelect::Around { anchor: Some(anchor), .. } if anchor.starts_with("tool-")
        );
    let mut units = units(
        messages,
        if tools && main_source {
            tool_rows_with_source(messages, Some(&validated))
        } else {
            Vec::new()
        },
    );
    let total_messages = units.len();
    if let ShowSelect::Around {
        index,
        anchor: None,
    } = args.select
    {
        if !tools && main_source {
            insert_tool_centre(&mut units, messages, Some(&validated), index);
        }
    }
    let (range, anchor_message_index) = window(&units, args)?;
    let next_from = units.get(range.end).map(|unit| unit.index);
    let messages = units[range]
        .iter()
        .flat_map(|unit| {
            unit.entries.iter().map(move |entry| {
                let (text, truncated, text_offset) =
                    cut(&entry.text, args.max_chars, args.match_text.as_deref());
                MessageOut {
                    message_index: unit.index,
                    role: entry.role,
                    scope: entry.scope,
                    text,
                    ts: unit.ts,
                    truncated,
                    text_offset,
                }
            })
        })
        .collect();
    let session = match known {
        Some(known) => ShowSession::Known(known),
        None => ShowSession::Bare(BareSession {
            provider_id,
            source_path: parent_path,
        }),
    };
    Ok(ShowOut {
        session,
        agent: args.agent.clone(),
        messages,
        summary: ShowSummary {
            anchor_message_index,
            total_messages,
            next_from,
        },
    })
}

/// 一条可见消息：原始序号、时间，以及要返回的元素（正文在前，工具行在后）
struct VisibleUnit {
    index: usize,
    ts: Option<Stamp>,
    entries: Vec<Entry>,
}

/// 一个要返回的元素：正文（`scope` 为 `None`）或工具行
struct Entry {
    role: &'static str,
    scope: Option<SearchScope>,
    text: String,
}

impl Entry {
    fn tool(row: MessageRow) -> Self {
        Self {
            role: row.role,
            scope: Some(SearchScope::Tool),
            text: row.text,
        }
    }
}

/// 按序号升序的可见消息：有正文（与正文索引同一个判断，但不按索引的 20,000 字符截断）或在
/// `tool_rows` 里有工具行的消息。`tool_rows` 按序号升序
fn units(messages: &[SessionMessage], tool_rows: Vec<MessageRow>) -> Vec<VisibleUnit> {
    let mut tools = tool_rows.into_iter().peekable();
    messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            let mut entries = Vec::new();
            if let Some((role, text)) = visible_message(message) {
                entries.push(Entry {
                    role,
                    scope: None,
                    text,
                });
            }
            if let Some(row) = tools.next_if(|row| row.index == index) {
                entries.push(Entry::tool(row));
            }
            (!entries.is_empty()).then(|| VisibleUnit {
                index,
                ts: message.ts.map(Stamp::from),
                entries,
            })
        })
        .collect()
}

/// 中心消息总返回（D90）：`--around` 指向的消息不在可见消息里、但有工具行时，把它（只含工具行）
/// 插到它的位置上，作为中心
fn insert_tool_centre(
    units: &mut Vec<VisibleUnit>,
    messages: &[SessionMessage],
    source: Option<&content::ValidatedSource>,
    around: usize,
) {
    let at = units.partition_point(|unit| unit.index < around);
    if units.get(at).is_some_and(|unit| unit.index == around) || around >= messages.len() {
        return;
    }
    // 工具行要看整份转录（`Agent` 类调用与它的结果按 `call_id` 配对）
    let Some(row) = tool_rows_with_source(messages, source)
        .into_iter()
        .find(|row| row.index == around)
    else {
        return;
    };
    units.insert(
        at,
        VisibleUnit {
            index: around,
            ts: messages[around].ts.map(Stamp::from),
            entries: vec![Entry::tool(row)],
        },
    );
}

/// 先校验原位置。转录被改写后只跟随唯一相同的索引行，不猜测重复内容的位置。
fn anchored_center(
    units: &[VisibleUnit],
    index: usize,
    anchor: &str,
    agent: Option<&str>,
) -> Result<usize, CliError> {
    let matches = |unit: &VisibleUnit| {
        unit.entries.iter().any(|entry| {
            let scope = if agent.is_some() {
                SearchScope::Agent
            } else {
                entry.scope.unwrap_or(SearchScope::Text)
            };
            let text = truncate_chars(&entry.text, MAX_ROW_CHARS);
            message_anchor(scope, entry.role, agent, &text) == anchor
        })
    };
    if let Ok(at) = units.binary_search_by_key(&index, |unit| unit.index) {
        if matches(&units[at]) {
            return Ok(at);
        }
    }
    let mut candidates = units.iter().enumerate().filter(|(_, unit)| matches(unit));
    match (candidates.next(), candidates.next()) {
        (Some((at, _)), None) => Ok(at),
        _ => Err(CliError::not_found(
            "the search excerpt changed or is ambiguous; sync and search again",
        )),
    }
}

/// 要显示的区间（可见消息的下标）和通过校验的中心消息在原转录里的序号。
fn window(
    units: &[VisibleUnit],
    args: &ShowArgs,
) -> Result<(std::ops::Range<usize>, Option<usize>), CliError> {
    match args.select {
        ShowSelect::Around { index, ref anchor } => {
            let center = match anchor {
                Some(anchor) => anchored_center(units, index, anchor, args.agent.as_deref())?,
                None => units.partition_point(|unit| unit.index < index),
            };
            if center == units.len() {
                return Err(CliError::not_found(format!(
                    "no visible message at or after messageIndex {index}"
                )));
            }
            let start = center.saturating_sub(args.n);
            let end = center
                .saturating_add(args.n)
                .saturating_add(1)
                .min(units.len());
            Ok((start..end, anchor.as_ref().map(|_| units[center].index)))
        }
        ShowSelect::From(from) => {
            let start = units.partition_point(|unit| unit.index < from);
            let end = start.saturating_add(args.n).min(units.len());
            Ok((start..end, None))
        }
        ShowSelect::Tail => Ok((units.len().saturating_sub(args.n)..units.len(), None)),
    }
}

/// 取 `max_chars` 个字符；0 不截断。返回文本、是否被截断、窗口起点（不从开头起时才有）。
///
/// 给了 `--match` 且消息被截断时，窗口起点 = 匹配的起点 − `max_chars / 4`，下限 0、上限
/// 「消息字符数 − `max_chars`」；消息里没有匹配时与不带 `--match` 相同。匹配的起点见
/// [`first_match_char_offset`]：先看整串，没有整串时看空格隔开的几个词离得最近的一段。
pub(super) fn cut(
    text: &str,
    max_chars: usize,
    match_text: Option<&str>,
) -> (String, bool, Option<usize>) {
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
            let known = match stored_session_by_source(provider_id, source_path) {
                Ok(session) => session,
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
            // 按 session_id 精准点查持久化列表；元数据从未写入过时由 read_or_scan 自动扫描一次。
            // 若持久化列表已有数据但未命中（例如 GUI 运行时新产生的会话，或 list --refresh 未写库），
            // 再做一次只读内存扫描兜底，避免提示跑 `list --refresh` 却始终查不到的死循环。
            let filter = MetaFilter {
                providers: provider_id.as_ref().map(|id| vec![id.clone()]),
                session_id: Some(session_id.clone()),
                ..MetaFilter::default()
            };
            let mut listed = list::read_or_scan(&filter, env)?;
            let mut matches = matching_with_source(listed.list.sessions);
            if matches.is_empty() && listed.list.scanned_at.is_some() {
                listed = list::scan_in_memory(&filter, env);
                matches = matching_with_source(listed.list.sessions);
            }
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

fn matching_with_source(sessions: Vec<SessionMeta>) -> Vec<SessionMeta> {
    sessions
        .into_iter()
        .filter(|session| {
            session
                .source_path
                .as_deref()
                .is_some_and(|p| !p.is_empty())
        })
        .collect()
}

/// 在 `session_meta` 里按 `(provider_id, source_path)` 点查一条会话元数据
fn stored_session_by_source(
    provider_id: &str,
    source_path: &str,
) -> Result<Option<SessionMeta>, IndexError> {
    let filter = MetaFilter {
        providers: Some(vec![provider_id.to_string()]),
        source_path: Some(source_path.to_string()),
        limit: Some(1),
        ..MetaFilter::default()
    };
    meta::read_sessions(&filter).map(|mut list| list.sessions.pop())
}
