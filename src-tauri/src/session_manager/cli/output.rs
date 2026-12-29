//! CLI 的输出：JSON 文档、JSONL、错误与退出码（spec「设计 6」的「JSON 输出」与「错误与退出码」）。
//!
//! 这里的结构体只给 CLI 用，与 GUI 的类型分开定义：GUI 的类型可以随界面需要变，CLI 的字段是
//! 对外契约。改动要同步文档和 golden 文件，不兼容的变更还需更新 [`SCHEMA_VERSION`]。
//!
//! 输出分两档（会话检索 CLI 可用性改进 spec「设计 1」，D56）：结构体里装的是全部字段，
//! 写出时不带 `--full` 就先换成精简档（[`Output::compact`]）：会话对象去掉 `summary`、
//! `resumeCommand`，`createdAt` 只在没有 `lastActiveAt` 时保留，`sourcePath` 只在
//! `show --session` 定位不到唯一一条记录时保留；摘录去掉 `highlights`。`show` 的 `session`
//! 例外，精简档也保留 `resumeCommand`（召回补齐 spec D91，见 [`ShowSession::compact`]）。
//!
//! 范围标注（会话检索 CLI 召回补齐 spec「设计 6」，D87）两档都输出，缺省即正文：顶层 `in`、
//! `textSessions`；命中的 `matchIn` 只列大于 0 的非正文范围；摘录的 `in` 在正文时省略，`agent`
//! 只在子代理摘录上有。
//!
//! 多词匹配的 `words`、`levels`、`hits[].level`（多词 spec「设计 7」）同样两档都输出；只搜了整串时
//! 三个都没有。

use std::io::{self, Write};

use chrono::TimeZone;
use serde::Serialize;

use super::super::search::{
    ContentHit, IndexError, LevelCounts, MatchLevel, ScopeMatches, SearchScope,
};
use super::super::SessionMeta;

/// 输出契约的版本，每个文档顶层的 `schemaVersion`。只在这里定义。
pub const SCHEMA_VERSION: u32 = 2;

/// 输出格式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Format {
    /// 单个 JSON 文档（默认）
    #[default]
    Json,
    /// 每行一个 JSON 对象：先是若干条结果，最后一行是汇总
    Jsonl,
}

// ── 错误 ────────────────────────────────────────────────────────────────

/// `error.code` 的取值与对应的退出码
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorCode {
    Internal,
    Usage,
    ContentSearchDisabled,
    IndexNotBuilt,
    NotFound,
    AmbiguousSession,
    IndexOwnedByApp,
    IndexBusy,
    IndexNewer,
}

impl ErrorCode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::Usage => "usage",
            Self::ContentSearchDisabled => "content_search_disabled",
            Self::IndexNotBuilt => "index_not_built",
            Self::NotFound => "not_found",
            Self::AmbiguousSession => "ambiguous_session",
            Self::IndexOwnedByApp => "index_owned_by_app",
            Self::IndexBusy => "index_busy",
            Self::IndexNewer => "index_newer",
        }
    }

    pub(crate) fn exit_code(self) -> i32 {
        match self {
            Self::Internal => 1,
            Self::Usage => 2,
            Self::ContentSearchDisabled | Self::IndexNotBuilt => 3,
            Self::NotFound | Self::AmbiguousSession => 4,
            Self::IndexOwnedByApp | Self::IndexBusy => 5,
            Self::IndexNewer => 6,
        }
    }
}

/// 以错误结束的一次调用
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CliError {
    pub code: ErrorCode,
    pub message: String,
    /// `ambiguous_session` 的候选（`error.candidates`），按 `lastActiveAt` 降序；其余错误码为空
    pub candidates: Vec<CandidateOut>,
}

/// `ambiguous_session` 的一个候选（D71）
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CandidateOut {
    pub provider_id: String,
    /// 传给 `show --provider … --source …`
    pub source_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<Stamp>,
}

/// stderr 那一行里说明部分的上限（按字符计），超过时截断（D71）
pub(crate) const STDERR_MESSAGE_CHARS: usize = 200;

pub(crate) const DISABLED_MESSAGE: &str = "Session content search is disabled; \
     turn on message content search on the Sessions page of CC Switch";
pub(crate) const NOT_BUILT_MESSAGE: &str = "The session content index has not been fully \
     built yet; run `cc-switch-sessions sync` first";
pub(crate) const OWNED_BY_APP_MESSAGE: &str =
    "CC Switch is running and keeps the session index up to date; it does not need a sync";
pub(crate) const YIELDED_MESSAGE: &str = "CC Switch started during the sync and took over \
     writing the session index; what was written so far is kept";
pub(crate) const BUSY_MESSAGE: &str =
    "Another process is writing the session index; try again later";
pub(crate) const SHORT_ASCII_TOOL_MESSAGE: &str = "the `tool` scope does not support queries \
     of 1 or 2 ASCII characters; use a longer query or another --in scope";

impl CliError {
    pub(crate) fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            candidates: Vec::new(),
        }
    }

    pub(crate) fn usage(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Usage, message)
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }

    pub(crate) fn disabled() -> Self {
        Self::new(ErrorCode::ContentSearchDisabled, DISABLED_MESSAGE)
    }

    pub(crate) fn not_built() -> Self {
        Self::new(ErrorCode::IndexNotBuilt, NOT_BUILT_MESSAGE)
    }

    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    pub(crate) fn ambiguous_session(
        message: impl Into<String>,
        candidates: Vec<CandidateOut>,
    ) -> Self {
        Self {
            candidates,
            ..Self::new(ErrorCode::AmbiguousSession, message)
        }
    }

    pub(crate) fn owned_by_app() -> Self {
        Self::new(ErrorCode::IndexOwnedByApp, OWNED_BY_APP_MESSAGE)
    }

    pub(crate) fn busy() -> Self {
        Self::new(ErrorCode::IndexBusy, BUSY_MESSAGE)
    }
}

impl From<IndexError> for CliError {
    fn from(error: IndexError) -> Self {
        match error {
            IndexError::Newer { .. } => Self::new(ErrorCode::IndexNewer, error.to_string()),
            IndexError::NotBuilt => Self::not_built(),
            IndexError::Disabled => Self::disabled(),
            IndexError::Busy => Self::busy(),
            other => Self::internal(other.to_string()),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorDoc<'a> {
    schema_version: u32,
    error: ErrorBody<'a>,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: &'a str,
    message: &'a str,
    /// 只在 `ambiguous_session` 下出现
    #[serde(skip_serializing_if = "Option::is_none")]
    candidates: Option<&'a [CandidateOut]>,
}

/// 写出错误：stdout 一个完整的错误文档（JSON 与 JSONL 相同，都是一行）；stderr 一行
/// `cc-switch-sessions: <code>: <message>`，说明超过 [`STDERR_MESSAGE_CHARS`] 个字符时截断，
/// 只给人看一眼，不承载数据（D71）。返回退出码。
pub(crate) fn write_error(
    error: &CliError,
    offset: UtcOffset<'_>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    let mut candidates = error.candidates.clone();
    for candidate in &mut candidates {
        if let Some(at) = candidate.last_active_at.as_mut() {
            at.localize(offset);
        }
    }
    let message = one_line(&error.message);
    let code = error.code.as_str();
    let doc = ErrorDoc {
        schema_version: SCHEMA_VERSION,
        error: ErrorBody {
            code,
            message: &message,
            candidates: (error.code == ErrorCode::AmbiguousSession)
                .then_some(candidates.as_slice()),
        },
    };
    let _ = write_line(stdout, &doc);
    let _ = writeln!(
        stderr,
        "cc-switch-sessions: {code}: {}",
        clip(&message, STDERR_MESSAGE_CHARS)
    );
    error.code.exit_code()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 不超过 `max` 个字符：超出时取前 `max - 1` 个再接 `…`
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(max.saturating_sub(1)).collect();
    clipped.push('…');
    clipped
}

fn write_line(out: &mut dyn Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")
}

// ── 时间 ────────────────────────────────────────────────────────────────

/// 某个时间点的 UTC 偏移（秒，东为正）；参数是该时间点的毫秒时间戳，夏令时地区每个点各算各的
pub(crate) type UtcOffset<'a> = &'a dyn Fn(i64) -> i32;

/// 输出里的一个时间点。内部始终是毫秒数；写出时（[`Output::write`]、[`write_error`]）定下偏移，
/// 序列化成 `YYYY-MM-DDTHH:MM:SS±HH:MM`（本地时区、到秒，D93）。没定偏移时退回毫秒数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub ms: i64,
    offset_secs: Option<i32>,
}

impl From<i64> for Stamp {
    fn from(ms: i64) -> Self {
        Self {
            ms,
            offset_secs: None,
        }
    }
}

impl Stamp {
    fn localize(&mut self, offset: UtcOffset<'_>) {
        self.offset_secs = Some(offset(self.ms));
    }

    /// 写成 RFC 3339；毫秒数超出可表示范围时为 `None`
    fn rfc3339(&self) -> Option<String> {
        let zone = chrono::FixedOffset::east_opt(self.offset_secs?)?;
        let time = zone.timestamp_millis_opt(self.ms).single()?;
        Some(time.format("%Y-%m-%dT%H:%M:%S%:z").to_string())
    }
}

impl Serialize for Stamp {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.rfc3339() {
            Some(text) => serializer.serialize_str(&text),
            None => serializer.serialize_i64(self.ms),
        }
    }
}

fn stamp_at(ms: Option<i64>, offset: UtcOffset<'_>) -> Option<Stamp> {
    let mut stamp = ms.map(Stamp::from);
    localize_opt(&mut stamp, offset);
    stamp
}

fn localize_opt(stamp: &mut Option<Stamp>, offset: UtcOffset<'_>) {
    if let Some(stamp) = stamp {
        stamp.localize(offset);
    }
}

/// 系统本地时区在这个时间点的 UTC 偏移（秒）；时间点不在可表示范围时取 0
pub(crate) fn system_utc_offset(ms: i64) -> i32 {
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or(0, |time| time.offset().local_minus_utc())
}

// ── 会话对象 ────────────────────────────────────────────────────────────

/// 会话对象：`list` 的元素、`search` 命中的基础字段、`show` 的 `session`。装的是 `--full` 的
/// 全部字段，精简档见 [`SessionOut::compact`]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionOut {
    pub provider_id: String,
    /// `list`、`show` 里一定有；搜索命中在元数据表里查不到时省略
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<Stamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<Stamp>,
    /// 同 id 组的大小，大于 1 才有（两档都输出；spec「设计 2」）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_records: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_command: Option<String>,
    /// 精简档是否保留 `sourcePath`：没有 `sessionId`、同 id 组大于 1，或同 id 组读不出来时为
    /// true。默认 true（宁可多给），由 `list::IdGroups::annotate` 定准
    #[serde(skip)]
    pub needs_source_path: bool,
}

impl From<SessionMeta> for SessionOut {
    fn from(meta: SessionMeta) -> Self {
        Self {
            provider_id: meta.provider_id,
            session_id: Some(meta.session_id),
            title: meta.title,
            summary: meta.summary,
            project_dir: meta.project_dir,
            created_at: meta.created_at.map(Stamp::from),
            last_active_at: meta.last_active_at.map(Stamp::from),
            session_records: None,
            source_path: meta.source_path,
            resume_command: meta.resume_command,
            needs_source_path: true,
        }
    }
}

impl SessionOut {
    fn localize(&mut self, offset: UtcOffset<'_>) {
        localize_opt(&mut self.created_at, offset);
        localize_opt(&mut self.last_active_at, offset);
    }

    /// 精简档：去掉 `summary`、`resumeCommand`；`createdAt` 只在没有 `lastActiveAt` 时保留
    /// （D70）；`sourcePath` 只在 [`SessionOut::needs_source_path`] 时保留（D58）
    fn compact(&self) -> Self {
        Self {
            summary: None,
            created_at: self.created_at.filter(|_| self.last_active_at.is_none()),
            source_path: self.source_path.clone().filter(|_| self.needs_source_path),
            resume_command: None,
            ..self.clone()
        }
    }
}

// ── list ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListSummary {
    pub total: usize,
    pub truncated: bool,
    /// 这一页之后还有记录时给出：偏移加本页条数，原样传回 `--offset`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scanned_at: Option<Stamp>,
}

#[derive(Debug, Clone)]
pub(crate) struct ListOut {
    pub sessions: Vec<SessionOut>,
    pub summary: ListSummary,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListDoc<'a> {
    schema_version: u32,
    sessions: &'a [SessionOut],
    #[serde(flatten)]
    summary: &'a ListSummary,
}

// ── search ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HighlightOut {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SnippetOut {
    pub message_index: usize,
    pub anchor: String,
    /// `user`、`assistant`，工具行所在的消息不是 Agent 发的时为 `tool`
    pub role: String,
    /// 摘录的范围；正文（[`SearchScope::Text`]）时为 `None`，不输出
    #[serde(rename = "in", skip_serializing_if = "Option::is_none")]
    pub scope: Option<SearchScope>,
    /// 子代理摘录所在的转录（原样传给 `show --agent`）；其余范围没有
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub text: String,
    /// 只在 `--full` 下输出（为空时也输出 `[]`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlights: Option<Vec<HighlightOut>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HitOut {
    #[serde(flatten)]
    pub session: SessionOut,
    /// 命中的级别；整串命中时为 `None`，不输出
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<MatchLevel>,
    /// 在 `level` 这一级上命中的消息数；`session` 级是 0（多词 spec D121）
    pub match_count: usize,
    /// 非正文范围里的命中消息数；全部命中都在正文时为 `None`，不输出
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_in: Option<MatchInOut>,
    /// `--snippets 0` 时没有这个键
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<SnippetOut>,
}

/// `hits[].matchIn`：`tool`、`agent` 范围的命中消息数，只列大于 0 的
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct MatchInOut {
    #[serde(skip_serializing_if = "is_zero")]
    pub tool: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub agent: usize,
}

impl MatchInOut {
    /// 两个非正文范围都没有命中时为 `None`
    fn of(matches: ScopeMatches) -> Option<Self> {
        (matches.tool > 0 || matches.agent > 0).then_some(Self {
            tool: matches.tool,
            agent: matches.agent,
        })
    }
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

impl HitOut {
    /// 精简档：会话字段按 [`SessionOut::compact`]，摘录去掉 `highlights`；范围标注两档都有
    fn compact(&self) -> Self {
        Self {
            session: self.session.compact(),
            level: self.level,
            match_count: self.match_count,
            match_in: self.match_in,
            snippets: self
                .snippets
                .iter()
                .map(|snippet| SnippetOut {
                    highlights: None,
                    ..snippet.clone()
                })
                .collect(),
        }
    }
}

impl From<ContentHit> for HitOut {
    /// 会话字段取自命中带出的元数据；来源与应用以命中本身为准。元数据表里没有这个来源时
    /// 只有 `providerId`、`sourcePath`，不出现 `sessionId`。
    fn from(hit: ContentHit) -> Self {
        let mut session = hit.session.map(SessionOut::from).unwrap_or(SessionOut {
            provider_id: String::new(),
            session_id: None,
            title: None,
            summary: None,
            project_dir: None,
            created_at: None,
            last_active_at: None,
            session_records: None,
            source_path: None,
            resume_command: None,
            needs_source_path: true,
        });
        session.provider_id = hit.provider_id;
        session.source_path = Some(hit.source_path);
        Self {
            session,
            level: (hit.level != MatchLevel::Phrase).then_some(hit.level),
            match_count: hit.match_count,
            match_in: MatchInOut::of(hit.scope_matches),
            snippets: hit
                .snippets
                .into_iter()
                .map(|snippet| SnippetOut {
                    message_index: snippet.message_index,
                    anchor: snippet.anchor,
                    role: snippet.role,
                    scope: (snippet.scope != SearchScope::Text).then_some(snippet.scope),
                    agent: snippet.agent,
                    text: snippet.text,
                    highlights: Some(
                        snippet
                            .highlights
                            .into_iter()
                            .map(|h| HighlightOut {
                                start: h.start,
                                end: h.end,
                            })
                            .collect(),
                    ),
                })
                .collect(),
        }
    }
}

/// 搜索前的同步结果（`sync` 字段）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SyncState {
    /// GUI 在运行，由它负责新鲜度
    SkippedAppRunning,
    /// 带了 `--no-sync`
    SkippedFlag,
    /// 在上限内完成
    Completed,
    /// 到了上限还没完成，用当前索引搜索
    TimedOut,
    /// 另一个进程持有写入租约
    SkippedBusy,
    /// 最近一次完整同步距今不到 60 秒，复用它，不同步（D51）
    SkippedFresh,
}

/// 结果里排在 `hits` 前面的字段
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchHead {
    pub query: String,
    pub rank: super::super::search::SearchRank,
    /// 实际搜的范围，按 `text`、`tool`、`agent` 的顺序；可以少于 `--in` 给的（D109）
    #[serde(rename = "in")]
    pub scopes: Vec<SearchScope>,
    /// 启用多词匹配时实际用的词；只搜了整串时为 `None`，不输出
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<String>>,
}

/// 顶层 `levels`：各级别的会话数（按 `--limit` 截断前），为 0 也列出
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct LevelsOut {
    pub phrase: usize,
    pub message: usize,
    pub session: usize,
}

impl From<LevelCounts> for LevelsOut {
    fn from(counts: LevelCounts) -> Self {
        Self {
            phrase: counts.phrase,
            message: counts.message,
            session: counts.session,
        }
    }
}

/// 结果里排在 `hits` 后面的字段
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchTail {
    pub total_sessions: usize,
    /// 与 [`SearchHead::words`] 同时出现
    #[serde(skip_serializing_if = "Option::is_none")]
    pub levels: Option<LevelsOut>,
    /// `total_sessions` 里在所属级别上至少有一处正文命中的会话数；没搜 `text` 时为 0
    pub text_sessions: usize,
    pub total_matches: usize,
    pub truncated: bool,
    pub sync: SyncState,
    /// 时间上可能不是最新（D49）
    pub stale: bool,
    /// 索引缺内容：`skipped_sources` 大于 0 或 `incomplete_providers` 非空（D49）
    pub incomplete: bool,
    /// 最近一次完整同步里被跳过的来源数；0 也输出
    pub skipped_sources: usize,
    /// 最近一次完整同步所用的扫描里扫描不完整的来源；空时也输出 `[]`（D50）
    pub incomplete_providers: Vec<String>,
    /// 毫秒数，不直接序列化：`syncedAt` 由 [`SearchDoc`] 在写出时带着偏移输出（它是 `tail` 的
    /// 最后一个键，位置不变）
    #[serde(skip)]
    pub synced_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchOut {
    pub head: SearchHead,
    pub hits: Vec<HitOut>,
    pub tail: SearchTail,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchDoc<'a> {
    schema_version: u32,
    #[serde(flatten)]
    head: &'a SearchHead,
    #[serde(skip_serializing_if = "Option::is_none")]
    hits: Option<&'a [HitOut]>,
    #[serde(flatten)]
    tail: &'a SearchTail,
    #[serde(rename = "syncedAt", skip_serializing_if = "Option::is_none")]
    synced_at: Option<Stamp>,
}

// ── sync ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ContentOut {
    /// `synced` 或 `disabled`
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
    /// 仅 `synced` 时：这一轮完整同步里被跳过的来源数（0 也输出）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_sources: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncOut {
    pub sessions: usize,
    pub incomplete_providers: Vec<String>,
    pub written: bool,
    pub content: ContentOut,
    pub duration_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncDoc<'a> {
    schema_version: u32,
    #[serde(flatten)]
    body: &'a SyncOut,
}

// ── show ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MessageOut {
    pub message_index: usize,
    /// `user`、`assistant`；工具行所在的消息不是 Agent 发的时为 `tool`
    pub role: &'static str,
    /// 这个元素是工具行时为 [`SearchScope::Tool`]；正文为 `None`，不输出
    #[serde(rename = "in", skip_serializing_if = "Option::is_none")]
    pub scope: Option<SearchScope>,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ts: Option<Stamp>,
    /// 文本在开头或结尾任一侧被 `--max-chars` 截断
    pub truncated: bool,
    /// `text` 不是从消息开头起时，窗口起点的字符位置（按字符计，与 `--max-chars` 同一单位）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_offset: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShowSummary {
    /// 传入 --anchor 时，实际通过校验的中心消息序号。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_message_index: Option<usize>,
    /// 可见消息总数（按消息计，带 `--tools` 时含只有工具行的消息；一条消息的正文与工具行算一条）
    pub total_messages: usize,
    /// 返回的最后一条之后还有可见消息时，下一条可见消息的 `messageIndex`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_from: Option<usize>,
}

/// `show` 的 `session`：元数据表里查得到时是完整的会话对象；用 `--source` 且查不到时，只含
/// `providerId` 与 `sourcePath`
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub(crate) enum ShowSession {
    Known(SessionOut),
    Bare(BareSession),
}

impl ShowSession {
    /// 精简档：查得到的会话按 [`SessionOut::compact`]，但保留 `resumeCommand`（走到 `show` 说明
    /// 已经选定了这个会话，恢复命令正是下一步要用的，D91）；只含 `providerId` 与 `sourcePath`
    /// 的不变
    fn compact(&self) -> Self {
        match self {
            Self::Known(session) => Self::Known(SessionOut {
                resume_command: session.resume_command.clone(),
                ..session.compact()
            }),
            Self::Bare(bare) => Self::Bare(bare.clone()),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BareSession {
    pub provider_id: String,
    pub source_path: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ShowOut {
    /// 带 `--agent` 时仍是父会话
    pub session: ShowSession,
    /// `--agent` 的回显
    pub agent: Option<String>,
    pub messages: Vec<MessageOut>,
    pub summary: ShowSummary,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShowDoc<'a> {
    schema_version: u32,
    session: &'a ShowSession,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    messages: Option<&'a [MessageOut]>,
    #[serde(flatten)]
    summary: &'a ShowSummary,
}

// ── 写出 ────────────────────────────────────────────────────────────────

/// 一次成功调用的输出
#[derive(Debug, Clone)]
pub(crate) enum Output {
    List(ListOut),
    Search(SearchOut),
    Show(ShowOut),
    Sync(SyncOut),
}

/// 只带 `schemaVersion` 与汇总字段的一行（JSONL 的最后一行）
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SummaryLine<'a, T: Serialize> {
    schema_version: u32,
    #[serde(flatten)]
    summary: &'a T,
}

impl Output {
    /// 按格式写到 `out`。JSON：一个文档一行；JSONL：每条结果一行，最后一行是汇总
    /// （汇总 = 文档去掉结果数组）。没有结果数组的文档（`sync`）在 JSONL 下也是一行。
    /// `full` 为 false 时 `list` / `search` / `show` 先换成精简档，对 `sync` 没有作用。
    pub(crate) fn write(
        &self,
        format: Format,
        full: bool,
        offset: UtcOffset<'_>,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        let mut localized = if full { self.clone() } else { self.compact() };
        localized.localize(offset);
        let output = &localized;
        match (output, format) {
            (Self::List(list), Format::Json) => write_line(
                out,
                &ListDoc {
                    schema_version: SCHEMA_VERSION,
                    sessions: &list.sessions,
                    summary: &list.summary,
                },
            ),
            (Self::List(list), Format::Jsonl) => {
                for session in &list.sessions {
                    write_line(out, session)?;
                }
                write_line(
                    out,
                    &SummaryLine {
                        schema_version: SCHEMA_VERSION,
                        summary: &list.summary,
                    },
                )
            }
            (Self::Search(search), Format::Json) => write_line(
                out,
                &SearchDoc {
                    schema_version: SCHEMA_VERSION,
                    head: &search.head,
                    hits: Some(&search.hits),
                    tail: &search.tail,
                    synced_at: stamp_at(search.tail.synced_at, offset),
                },
            ),
            (Self::Search(search), Format::Jsonl) => {
                for hit in &search.hits {
                    write_line(out, hit)?;
                }
                write_line(
                    out,
                    &SearchDoc {
                        schema_version: SCHEMA_VERSION,
                        head: &search.head,
                        hits: None,
                        tail: &search.tail,
                        synced_at: stamp_at(search.tail.synced_at, offset),
                    },
                )
            }
            (Self::Show(show), Format::Json) => write_line(
                out,
                &ShowDoc {
                    schema_version: SCHEMA_VERSION,
                    session: &show.session,
                    agent: show.agent.as_deref(),
                    messages: Some(&show.messages),
                    summary: &show.summary,
                },
            ),
            (Self::Show(show), Format::Jsonl) => {
                for message in &show.messages {
                    write_line(out, message)?;
                }
                write_line(
                    out,
                    &ShowDoc {
                        schema_version: SCHEMA_VERSION,
                        session: &show.session,
                        agent: show.agent.as_deref(),
                        messages: None,
                        summary: &show.summary,
                    },
                )
            }
            (Self::Sync(sync), _) => write_line(
                out,
                &SyncDoc {
                    schema_version: SCHEMA_VERSION,
                    body: sync,
                },
            ),
        }
    }

    /// 把所有时间点各自按 `offset` 的偏移定好写法（D93）
    fn localize(&mut self, offset: UtcOffset<'_>) {
        match self {
            Self::List(list) => {
                list.sessions.iter_mut().for_each(|s| s.localize(offset));
                localize_opt(&mut list.summary.scanned_at, offset);
            }
            Self::Search(search) => {
                search
                    .hits
                    .iter_mut()
                    .for_each(|hit| hit.session.localize(offset));
            }
            Self::Show(show) => {
                if let ShowSession::Known(session) = &mut show.session {
                    session.localize(offset);
                }
                for message in &mut show.messages {
                    localize_opt(&mut message.ts, offset);
                }
            }
            Self::Sync(_) => {}
        }
    }

    /// 精简档（spec「设计 1」）：结果元素里的会话对象与摘录换成精简字段集，汇总字段不变
    fn compact(&self) -> Self {
        match self {
            Self::List(list) => Self::List(ListOut {
                sessions: list.sessions.iter().map(SessionOut::compact).collect(),
                summary: list.summary.clone(),
            }),
            Self::Search(search) => Self::Search(SearchOut {
                head: search.head.clone(),
                hits: search.hits.iter().map(HitOut::compact).collect(),
                tail: search.tail.clone(),
            }),
            Self::Show(show) => Self::Show(ShowOut {
                session: show.session.compact(),
                agent: show.agent.clone(),
                messages: show.messages.clone(),
                summary: show.summary.clone(),
            }),
            Self::Sync(sync) => Self::Sync(sync.clone()),
        }
    }
}
