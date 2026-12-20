//! CLI 的输出：JSON 文档、JSONL、错误与退出码（spec「设计 6」的「JSON 输出」与「错误与退出码」）。
//!
//! 这里的结构体只给 CLI 用，与 GUI 的类型分开定义：GUI 的类型可以随界面需要变，CLI 的字段是
//! 对外契约，改动要同时改文档、golden 文件和 [`SCHEMA_VERSION`]。

use std::io::{self, Write};

use serde::Serialize;

use super::super::search::{ContentHit, IndexError};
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
}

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

impl CliError {
    pub(crate) fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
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

    pub(crate) fn ambiguous_session(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::AmbiguousSession, message)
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
}

/// 写出错误：stdout 一个错误文档（JSON 与 JSONL 相同，都是一行），stderr 一行可读说明。
/// 返回退出码。
pub(crate) fn write_error(error: &CliError, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let message = one_line(&error.message);
    let doc = ErrorDoc {
        schema_version: SCHEMA_VERSION,
        error: ErrorBody {
            code: error.code.as_str(),
            message: &message,
        },
    };
    let _ = write_line(stdout, &doc);
    let _ = writeln!(stderr, "cc-switch-sessions: {message}");
    error.code.exit_code()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn write_line(out: &mut dyn Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")
}

// ── 会话对象 ────────────────────────────────────────────────────────────

/// 会话对象：`list` 的元素、`search` 命中的基础字段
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
    pub created_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_command: Option<String>,
}

impl From<SessionMeta> for SessionOut {
    fn from(meta: SessionMeta) -> Self {
        Self {
            provider_id: meta.provider_id,
            session_id: Some(meta.session_id),
            title: meta.title,
            summary: meta.summary,
            project_dir: meta.project_dir,
            created_at: meta.created_at,
            last_active_at: meta.last_active_at,
            source_path: meta.source_path,
            resume_command: meta.resume_command,
        }
    }
}

// ── list ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListSummary {
    pub total: usize,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scanned_at: Option<i64>,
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
    pub role: String,
    pub text: String,
    pub highlights: Vec<HighlightOut>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HitOut {
    #[serde(flatten)]
    pub session: SessionOut,
    pub match_count: usize,
    pub snippets: Vec<SnippetOut>,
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
            source_path: None,
            resume_command: None,
        });
        session.provider_id = hit.provider_id;
        session.source_path = Some(hit.source_path);
        Self {
            session,
            match_count: hit.match_count,
            snippets: hit
                .snippets
                .into_iter()
                .map(|snippet| SnippetOut {
                    message_index: snippet.message_index,
                    role: snippet.role,
                    text: snippet.text,
                    highlights: snippet
                        .highlights
                        .into_iter()
                        .map(|h| HighlightOut {
                            start: h.start,
                            end: h.end,
                        })
                        .collect(),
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
}

/// 结果里排在 `hits` 后面的字段
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchTail {
    pub total_sessions: usize,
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
    #[serde(skip_serializing_if = "Option::is_none")]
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
    pub role: &'static str,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ts: Option<i64>,
    /// 文本在开头或结尾任一侧被 `--max-chars` 截断
    pub truncated: bool,
    /// `text` 不是从消息开头起时，窗口起点的字符位置（按字符计，与 `--max-chars` 同一单位）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_offset: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShowSummary {
    /// 可见消息总数
    pub total_messages: usize,
    /// 还有下一页时给出
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

/// `show` 的 `session`：元数据表里查得到时是完整的会话对象；用 `--source` 且查不到时，只含
/// `providerId` 与 `sourcePath`
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub(crate) enum ShowSession {
    Known(SessionOut),
    Bare(BareSession),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BareSession {
    pub provider_id: String,
    pub source_path: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ShowOut {
    pub session: ShowSession,
    pub messages: Vec<MessageOut>,
    pub summary: ShowSummary,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShowDoc<'a> {
    schema_version: u32,
    session: &'a ShowSession,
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
    pub(crate) fn write(&self, format: Format, out: &mut dyn Write) -> io::Result<()> {
        match (self, format) {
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
                    },
                )
            }
            (Self::Show(show), Format::Json) => write_line(
                out,
                &ShowDoc {
                    schema_version: SCHEMA_VERSION,
                    session: &show.session,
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
}
