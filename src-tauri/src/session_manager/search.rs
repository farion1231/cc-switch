//! 会话正文搜索索引（issue #7420）。
//!
//! 会话页的元数据搜索（标题、目录、首末消息）在前端完成；消息正文太大，
//! 放不进前端内存，这里在 Rust 侧维护一份 SQLite FTS5 索引：
//!
//! - 独立文件 `~/.cc-switch/session-index.db`，不进主库，不参与备份与云同步。它只是
//!   缓存，删掉后下次打开会话页会重建；关掉「搜索消息正文」时在库内清空正文，
//!   会话元数据（`session_meta`）与库内状态保留。同一个文件可能同时被别的进程打开，
//!   所以清空与损坏修复都优先在库内完成，删文件只是最后手段（spec「设计 4」）
//! - 每个范围一组三张表（spec「设计 4」）：`message_*` 收主会话里用户与 Agent 的正文
//!   （Text 块）；`tool_*` 收主会话的工具行（调用标题、失败结果预览、子代理报告预览，入库前
//!   遮盖凭据，见 `tool_rows`）；`agent_*` 收子来源（子代理转录）的正文。思考、工具参数全文、
//!   成功的工具输出、注入内容（AGENTS.md、system-reminder…）不收
//! - trigram 支持长词子串匹配；无正文、无位置信息的短词索引收录一字/两字，避免正文扫描。
//!   工具行的短词索引只收含非 ASCII 字符的词项，所以 1–2 个 ASCII 字符的查询不搜 `tool_*`（D109）
//! - 增量：文件使用 `(mtime, len)`，SQLite 使用会话原始行 revision；没变的会话不再解析
//!
//! 每组里原文只在 `*_body` 存一份；`*_text`（trigram）与 `*_short`（短词）都是 contentless
//! 表，只存倒排。九张表共用同一种 id：「源 id × 2^24 + 消息序号」，同一条消息的正文行与工具行
//! 在各自的表里 id 相同；重建一个来源时九张表按这个区间一起删除，不必扫全表。

use crate::sync_utils::MutexExt;
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{
    mpsc, Arc, LazyLock, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak,
};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rusqlite::{params, params_from_iter, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;

use super::cache::{self, Fingerprint};
use super::content;
use super::index_lock::{self, WriterLease};
use super::meta;
use super::model::{SessionBlock, SessionMessage};
use super::schema::{self, KnownTable, SCHEMA};
use super::SessionMeta;

const INDEX_FILE: &str = "session-index.db";
/// 正文索引的格式版本（两层版本策略的第一层，存在 `user_version`）。只在正文索引的格式变化时
/// 加一：FTS 表结构、分词方式、收录规则、rowid 编码。格式版本更低的库由有写入权的进程重建正文，
/// 更高的库不读不写。其余改动（加列、加表、加 `index_state` 的 key）走 `schema` 的加列式迁移
pub(super) const INDEX_VERSION: i64 = 7;
/// rowid 里留给消息序号的位数（单个会话最多 1600 万条消息，超出部分不收）
const ROW_SHIFT: u32 = 24;
pub(super) const MAX_MESSAGES_PER_SOURCE: usize = 1 << ROW_SHIFT;
/// 单条消息收录的最大字符数
pub(super) const MAX_ROW_CHARS: usize = 20_000;
/// 一次查询最多返回的会话数
pub const DEFAULT_LIMIT: usize = 200;
/// 每个会话默认给几条摘录（[`SearchFilter::snippets_per_session`] 的默认值）
const MAX_SNIPPETS_PER_SESSION: usize = 3;
/// 每个会话最多给几条摘录；查询条件超过它时按它处理
const SNIPPETS_PER_SESSION_CAP: usize = 20;
/// trigram 能用上索引的最短查询（字符数）
const MIN_MATCH_CHARS: usize = 3;
/// 多词匹配最多用几个词（多词 spec D124）；更多时多半是贴进来的一段原文，只按整串匹配
const MAX_QUERY_WORDS: usize = 16;
/// 摘录里命中词之外保留的上下文字符数（[`SearchFilter::snippet_chars`] 的默认值）：
/// 命中前取四分之一，命中后取其余，即前 30、后 90
const DEFAULT_SNIPPET_CHARS: usize = 120;
/// 摘录上下文字符数的取值范围；查询条件超出时按边界处理
const MIN_SNIPPET_CHARS: usize = 40;
const MAX_SNIPPET_CHARS: usize = 2000;
/// 同步时每处理多少个会话上报一次进度
const PROGRESS_EVERY: usize = 25;
/// 批量模式下一批写入的时长（性能 spec「设计 2」，D101）：从第一个来源开始写算起满这么久就提交
const BATCH_SPAN: Duration = Duration::from_millis(500);
/// 一批留着的行最多多少正文字节（性能 spec「设计 2」）：达到就不等时长、提前提交
const BATCH_BYTES: usize = 64 * 1024 * 1024;
/// 一批提交后、逐个重写的每个来源之前，让出索引槽的时间：等着它的线程（元数据快照、删除会话）
/// 得以在接着写之前拿到
const BATCH_HANDOFF: Duration = Duration::from_millis(1);

/// FTS5 的合并参数，持久存在各表的 `_config` 影子表里；表里没有这一行就是默认值
type MergeSettings = [(&'static str, i64); 2];
/// 平时的合并参数，也是 FTS5 的默认值
const DEFAULT_MERGE: MergeSettings = [("automerge", 4), ("crisismerge", 16)];
/// 批量模式的合并参数（性能 spec D102）：建库期间不合并，结束时一次 `optimize`
const BULK_MERGE: MergeSettings = [("automerge", 0), ("crisismerge", 1000)];

/// 写连接的等待时间。等待只用来减少无谓的失败，正确性靠 `BEGIN IMMEDIATE` 与写入租约
const WRITE_BUSY_TIMEOUT: Duration = Duration::from_secs(1);
/// 只读连接的等待时间
const READ_BUSY_TIMEOUT: Duration = Duration::from_secs(2);
/// 幂等整事务遇到 BUSY 时整体重来前的等待；条数即最多重试次数
const BUSY_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
];
/// 一个幂等整事务连同重试的总时长上限
const BUSY_RETRY_BUDGET: Duration = Duration::from_secs(5);
/// 一轮正文同步取写入租约的等待上限；取不到就推迟
const SYNC_LEASE_WAIT: Duration = Duration::from_secs(5);
/// 清空正文时取写入租约的等待上限：另一个进程最多再写完手头一批来源就会让出
const CLEAR_LEASE_WAIT: Duration = Duration::from_secs(30);
/// 取进程内共享的写入租约时，两次尝试之间的间隔
const LEASE_RETRY_INTERVAL: Duration = Duration::from_millis(20);

/// 一条命中消息的摘录
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentSnippet {
    /// 摘录所在消息在会话里的序号（与 `load_messages` 的下标一致）
    pub message_index: usize,
    /// 这条消息是谁说的：`user` 或 `assistant`（`message_body.role`）
    pub role: String,
    /// 命中词附近的一段正文（纯文本，空白已压缩）
    pub text: String,
    /// 摘录内的高亮范围，UTF-16 半开区间；来自完整正文，不能对裁剪后的文本重新匹配。
    pub highlights: Vec<ContentHighlight>,
    /// 摘录所在的范围。不序列化给 GUI（D85）
    #[serde(skip)]
    pub scope: SearchScope,
    /// 范围为 [`SearchScope::Agent`] 时是所在子来源的 `agent`（原样传给 `show --agent`），
    /// `message_index` 是那份转录里的序号；其余范围为 `None`。不序列化给 GUI（D85）
    #[serde(skip)]
    pub agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContentHighlight {
    pub start: usize,
    pub end: usize,
}

/// 一个会话的命中：最相关的几条消息的摘录（第一条最相关）与命中消息数
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentHit {
    pub provider_id: String,
    pub source_path: String,
    pub snippets: Vec<ContentSnippet>,
    /// 在这个会话所属级别（`level`）上命中的消息条数（所选各范围之和）；
    /// [`MatchLevel::Session`] 没有哪条消息单独命中，是 0
    pub match_count: usize,
    /// 各范围的命中消息数，合计等于 `match_count`。不序列化给 GUI（D85）
    #[serde(skip)]
    pub scope_matches: ScopeMatches,
    /// 命中的级别；只搜整串时恒为 [`MatchLevel::Phrase`]。不序列化给 GUI
    #[serde(skip)]
    pub level: MatchLevel,
    /// 该来源在 `session_meta` 里的元数据；元数据表里没有这个来源时为 `None`。
    /// 供带完整条件的搜索入口（[`search_filtered`]）的调用方填会话字段；GUI 的结果不序列化它。
    #[serde(skip)]
    pub session: Option<SessionMeta>,
}

/// 正文索引的范围（spec「设计 0」「设计 4」），每个范围一组三张表
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchScope {
    /// 主会话里用户与 Agent 的文字（`message_*`）
    Text,
    /// 主会话的工具行：调用标题、失败结果预览、子代理报告预览（`tool_*`）
    Tool,
    /// 子来源（子代理转录）里用户与 Agent 的文字（`agent_*`）
    Agent,
}

impl SearchScope {
    /// 全部范围，按摘录与分档的先后顺序
    pub const ALL: [SearchScope; 3] = [Self::Text, Self::Tool, Self::Agent];

    /// 这个范围的三张表
    fn tables(self) -> TableGroup {
        match self {
            Self::Text => TEXT_TABLES,
            Self::Tool => TOOL_TABLES,
            Self::Agent => AGENT_TABLES,
        }
    }

    /// 在 [`Self::ALL`] 里的位置；聚合 SQL 里用它标记命中行的范围
    fn position(self) -> usize {
        self as usize
    }
}

/// 一个会话在各范围里的命中消息数
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScopeMatches {
    pub text: usize,
    pub tool: usize,
    pub agent: usize,
}

impl ScopeMatches {
    /// 某个范围的命中消息数
    pub fn get(&self, scope: SearchScope) -> usize {
        match scope {
            SearchScope::Text => self.text,
            SearchScope::Tool => self.tool,
            SearchScope::Agent => self.agent,
        }
    }

    /// 各范围之和
    pub fn total(&self) -> usize {
        self.text + self.tool + self.agent
    }
}

/// 一个会话满足查询的最高级别（多词 spec「设计 2」），按先后排序
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchLevel {
    /// 某条消息包含整串
    #[default]
    Phrase,
    /// 某条消息包含全部词，但没有哪条消息包含整串
    Message,
    /// 整个会话（所选范围的全部行，含子代理）合起来包含全部词，但没有哪条消息单独包含
    Session,
}

/// 各级别的会话数（按 `limit` 截断前），合计等于会话总数
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LevelCounts {
    pub phrase: usize,
    pub message: usize,
    pub session: usize,
}

impl LevelCounts {
    /// 三级之和
    pub fn total(&self) -> usize {
        self.phrase + self.message + self.session
    }

    fn add(&mut self, level: MatchLevel) {
        match level {
            MatchLevel::Phrase => self.phrase += 1,
            MatchLevel::Message => self.message += 1,
            MatchLevel::Session => self.session += 1,
        }
    }
}

/// 会话的排序方式（spec「设计 2」的排序表）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchRank {
    /// 分两档：[`SearchScope::Text`] 有命中的会话在前，只在其他范围命中的在后（D110）；只搜
    /// 正文、或没搜正文时只有一档。档内最近活跃的在前：`last_active_at` 降序，取不到用
    /// `created_at`，再取不到用来源 id 降序；会话内摘录按消息序号降序（最近的在前）。
    /// CLI 的默认值
    Recent,
    /// 会话里最相关那一行的 rank 升序；会话内摘录按 rank 升序。GUI 的排序，保持现状。
    /// 1–2 字的查询没有 bm25 可用，按 [`SearchRank::Recent`] 处理
    #[default]
    Bm25,
}

/// 正文搜索的查询条件。取默认值时与 GUI 现有的搜索相同（不过滤，按 bm25 排序，
/// 每个会话 3 条摘录，命中前后 30 / 90 字符）。过滤在按会话聚合时生效，先于按 `limit` 截断。
#[derive(Debug, Clone)]
pub struct SearchFilter {
    /// 只要这些应用的会话；`None` 为不过滤，空列表匹配不到任何会话
    pub providers: Option<Vec<String>>,
    /// `project_dir` 等于该目录或在其下；规则与会话列表的读取相同（[`meta::project_dir_matches`]）
    pub project_dir: Option<String>,
    /// 活跃时间（毫秒，`last_active_at`，取不到用 `created_at`）不早于它
    pub since: Option<i64>,
    /// 活跃时间不晚于它
    pub until: Option<i64>,
    /// 与会话的 `session_id` 或 `source_path` 完全相等的会话不返回
    pub exclude_sessions: Vec<String>,
    /// 只返回 `session_id` 或 `source_path` 与其中某项完全相等的会话；空为不限。
    /// 匹配规则与 `exclude_sessions` 相同，两者同时给时都生效
    pub sessions: Vec<String>,
    /// 请求的排序；实际用的排序见结果里的 `rank`
    pub rank: SearchRank,
    /// 每个会话最多给几条摘录，默认 3；超过 20 按 20。为 0 时不取摘录，`match_count` 照常
    pub snippets_per_session: usize,
    /// 每条摘录在命中词之外带多少字符的上下文，默认 120，范围 40–2000，超出按边界值；
    /// 命中前取 `n/4`，命中后取其余
    pub snippet_chars: usize,
    /// 搜哪些范围，默认只有 [`SearchScope::Text`]（GUI 的搜索，只查 `message_*`）。顺序与重复
    /// 无关；空列表匹配不到任何会话。多个范围时按会话归并（spec「设计 3」「设计 5」）
    pub scopes: Vec<SearchScope>,
    /// 含空格的查询在整串之外，再按 [`MatchLevel::Message`]、[`MatchLevel::Session`] 两级找各个词
    /// （多词 spec「设计 1」「设计 2」）。默认 false：只匹配整串，GUI 的搜索就是这样
    pub match_words: bool,
}

impl Default for SearchFilter {
    fn default() -> Self {
        Self {
            providers: None,
            project_dir: None,
            since: None,
            until: None,
            exclude_sessions: Vec::new(),
            sessions: Vec::new(),
            rank: SearchRank::default(),
            snippets_per_session: MAX_SNIPPETS_PER_SESSION,
            snippet_chars: DEFAULT_SNIPPET_CHARS,
            scopes: vec![SearchScope::Text],
            match_words: false,
        }
    }
}

impl SearchFilter {
    /// 钳制后的每会话摘录条数（0–20）
    fn snippet_limit(&self) -> usize {
        self.snippets_per_session.min(SNIPPETS_PER_SESSION_CAP)
    }

    /// 钳制后的摘录上下文字符数（40–2000）
    fn snippet_context(&self) -> usize {
        self.snippet_chars
            .clamp(MIN_SNIPPET_CHARS, MAX_SNIPPET_CHARS)
    }

    /// 用 `query` 搜索时实际搜的范围：`scopes` 去重后按 [`SearchScope::ALL`] 的顺序排列，再去掉
    /// 短词表答不了这个查询的范围——折叠后是 1–2 个字符且全是 ASCII 的查询不搜 `tool`（D109）。
    /// 搜索本身与 CLI 回显的 `in` 都用它
    pub fn searched_scopes(&self, query: &str) -> Vec<SearchScope> {
        let normalized = query.trim().to_lowercase();
        let short_ascii = is_short_query(&normalized) && normalized.is_ascii();
        SearchScope::ALL
            .into_iter()
            .filter(|scope| self.scopes.contains(scope))
            .filter(|scope| !(short_ascii && scope.tables().short_terms == ShortTerms::NonAscii))
            .collect()
    }
}

/// 索引进度；`running` 为 false 时 `processed == total` 表示索引已是最新
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexStatus {
    pub running: bool,
    pub processed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentSearchResult {
    pub hits: Vec<ContentHit>,
    pub status: IndexStatus,
    /// 符合条件的会话总数（按 `limit` 截断前）
    pub total_sessions: usize,
    /// 符合条件的会话里命中的消息总数
    pub total_matches: usize,
    /// 会话数超过 `limit`、`hits` 只是其中一部分时为 true
    pub truncated: bool,
}

/// 带完整条件的正文搜索（[`search_filtered`]）的结果
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub struct FilteredSearchResult {
    /// 截断到 `limit` 个会话后的命中，先按级别、级别内按 `rank` 排好序；每个命中带上它的元数据
    /// （`session`）
    pub hits: Vec<ContentHit>,
    /// 符合条件的会话总数（按 `limit` 截断前）
    pub total_sessions: usize,
    /// 符合条件的会话里命中的消息总数
    pub total_matches: usize,
    /// 符合条件的会话里至少有一处 [`SearchScope::Text`] 命中的会话数（按 `limit` 截断前）；
    /// 没搜 `text` 时为 0
    pub text_sessions: usize,
    /// 会话数超过 `limit`、`hits` 只是其中一部分时为 true
    pub truncated: bool,
    /// 启用了多词匹配时实际用的词（折叠大小写、去重后，按查询里的顺序）；只搜了整串时为 `None`
    pub words: Option<Vec<String>>,
    /// 各级别的会话数（按 `limit` 截断前）
    pub levels: LevelCounts,
    /// 实际使用的排序（1–2 字查询请求 bm25 时是 [`SearchRank::Recent`]）
    pub rank: SearchRank,
    /// 正文索引最近一次完整同步的时间（`index_state.content_synced_at`，毫秒）；从未完整同步过时为 `None`
    pub synced_at: Option<i64>,
    /// 最近一次完整同步里被跳过的来源数（`index_state.content_skipped_sources`），与 `synced_at`
    /// 在同一个读快照里取；没有记录时为 0
    pub skipped_sources: usize,
    /// 最近一次完整同步所用的扫描里扫描不完整的来源 id（`index_state` 里带
    /// `content_incomplete_provider:` 前缀的 key），与 `synced_at` 在同一个读快照里取，升序
    pub incomplete_providers: Vec<String>,
}

/// 一次正文查询的结果：截断后的命中与截断前的统计，以及同一快照里读到的同步状态
#[derive(Debug, Default, PartialEq, Eq)]
struct SearchHits {
    hits: Vec<ContentHit>,
    total_sessions: usize,
    total_matches: usize,
    /// 截断前有 `text` 命中的会话数
    text_sessions: usize,
    truncated: bool,
    /// 启用了多词匹配时实际用的词
    words: Option<Vec<String>>,
    /// 截断前各级别的会话数
    levels: LevelCounts,
    /// 实际使用的排序
    rank: SearchRank,
    /// `index_state.content_synced_at`
    synced_at: Option<i64>,
    /// `index_state.content_skipped_sources`，没有时为 0
    skipped_sources: usize,
    /// `index_state` 里带 `content_incomplete_provider:` 前缀的 key 对应的来源 id，升序
    incomplete_providers: Vec<String>,
}

/// 存进索引的指纹：mtime（纳秒，取不到为 None）+ 长度
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredFingerprint {
    pub modified_ns: Option<i64>,
    pub len: i64,
}

impl From<Fingerprint> for StoredFingerprint {
    fn from(fp: Fingerprint) -> Self {
        Self {
            modified_ns: fp
                .modified
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos().min(i64::MAX as u128) as i64),
            len: fp.len.min(i64::MAX as u64) as i64,
        }
    }
}

/// 收录进索引的一条消息（正文行或工具行）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRow {
    /// 消息在会话里的序号（与 `load_messages` 的下标一致）
    pub index: usize,
    /// 正文行：`user` 或 `assistant`；工具行：`assistant` 或 `tool`
    pub role: &'static str,
    /// 截断到 `MAX_ROW_CHARS` 的原文（工具行是遮盖后的）
    pub text: String,
}

/// 一个来源要写进索引的全部行（spec「设计 3」「设计 4」）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceRows {
    /// 主来源（会话文件本身）：正文行进 `message_*`，工具行进 `tool_*`
    Main {
        text: Vec<MessageRow>,
        tool: Vec<MessageRow>,
    },
    /// 子来源（子代理转录）：只有正文行，进 `agent_*`；`indexed_sources` 里记上父会话的
    /// `source_path` 与给 `show --agent` 用的标识
    Child {
        parent_path: String,
        agent: String,
        text: Vec<MessageRow>,
    },
}

impl SourceRows {
    /// 主来源的行：[`message_rows`] 与 [`tool_rows`](super::tool_rows::tool_rows)
    #[cfg(test)]
    pub fn main(messages: &[SessionMessage]) -> Self {
        Self::Main {
            text: message_rows(messages),
            tool: super::tool_rows::tool_rows(messages),
        }
    }

    /// 主来源的行，允许被截断的失败工具结果按 `source` 懒读尾部报错行
    pub fn main_with_source(
        messages: &[SessionMessage],
        source: &content::ValidatedSource,
    ) -> Self {
        Self::Main {
            text: message_rows(messages),
            tool: super::tool_rows::tool_rows_with_source(messages, Some(source)),
        }
    }

    /// 子来源的行：只有 [`message_rows`]
    pub fn child(
        parent_path: impl Into<String>,
        agent: impl Into<String>,
        messages: &[SessionMessage],
    ) -> Self {
        Self::Child {
            parent_path: parent_path.into(),
            agent: agent.into(),
            text: message_rows(messages),
        }
    }

    /// `indexed_sources` 的 `(parent_path, agent)`；主来源都是 `None`
    fn parent(&self) -> (Option<&str>, Option<&str>) {
        match self {
            Self::Main { .. } => (None, None),
            Self::Child {
                parent_path, agent, ..
            } => (Some(parent_path.as_str()), Some(agent.as_str())),
        }
    }

    /// 各组表与要写进去的行
    fn groups(&self) -> Vec<(TableGroup, &[MessageRow])> {
        match self {
            Self::Main { text, tool } => {
                vec![
                    (TEXT_TABLES, text.as_slice()),
                    (TOOL_TABLES, tool.as_slice()),
                ]
            }
            Self::Child { text, .. } => vec![(AGENT_TABLES, text.as_slice())],
        }
    }

    /// 全部行的正文字节数
    fn text_bytes(&self) -> usize {
        self.groups()
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .map(|row| row.text.len())
            .sum()
    }
}

/// 一个范围的短词表收录哪些一元、二元词项
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShortTerms {
    /// 全部
    All,
    /// 只收至少含一个非 ASCII 字符的（D109）
    NonAscii,
}

/// 一个范围的三张正文表（spec「设计 4」）：原文表与两张 contentless FTS 表，结构各组相同
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TableGroup {
    body: &'static str,
    text: &'static str,
    short: &'static str,
    insert_body_sql: &'static str,
    insert_text_sql: &'static str,
    insert_short_sql: &'static str,
    /// `short` 收录的词项；写入与查询都看它
    short_terms: ShortTerms,
}

/// 范围 text：主来源的正文行
const TEXT_TABLES: TableGroup = TableGroup {
    body: "message_body",
    text: "message_text",
    short: "message_short",
    insert_body_sql: "INSERT INTO message_body (id, role, text) VALUES (?1, ?2, ?3)",
    insert_text_sql: "INSERT INTO message_text (rowid, normalized) VALUES (?1, ?2)",
    insert_short_sql: "INSERT INTO message_short (rowid, grams) VALUES (?1, ?2)",
    short_terms: ShortTerms::All,
};
/// 范围 tool：主来源的工具行。工具行几乎全是 ASCII，1–2 个 ASCII 字符基本命中全部会话，没有
/// 检索价值，短词表不收
const TOOL_TABLES: TableGroup = TableGroup {
    body: "tool_body",
    text: "tool_text",
    short: "tool_short",
    insert_body_sql: "INSERT INTO tool_body (id, role, text) VALUES (?1, ?2, ?3)",
    insert_text_sql: "INSERT INTO tool_text (rowid, normalized) VALUES (?1, ?2)",
    insert_short_sql: "INSERT INTO tool_short (rowid, grams) VALUES (?1, ?2)",
    short_terms: ShortTerms::NonAscii,
};
/// 范围 agent：子来源的正文行
const AGENT_TABLES: TableGroup = TableGroup {
    body: "agent_body",
    text: "agent_text",
    short: "agent_short",
    insert_body_sql: "INSERT INTO agent_body (id, role, text) VALUES (?1, ?2, ?3)",
    insert_text_sql: "INSERT INTO agent_text (rowid, normalized) VALUES (?1, ?2)",
    insert_short_sql: "INSERT INTO agent_short (rowid, grams) VALUES (?1, ?2)",
    short_terms: ShortTerms::All,
};
/// 全部三组；删除、清空、整理都按它覆盖九张表
const TABLE_GROUPS: [TableGroup; 3] = [TEXT_TABLES, TOOL_TABLES, AGENT_TABLES];

/// 一条消息的可见文本（不截断）：用户与 Agent 的 Text 块，跳过注入内容。
/// 不可见（注入、其他角色、没有文本）返回 `None`。索引（`message_rows`）与 CLI 的 `show` 共用。
pub fn visible_message(message: &SessionMessage) -> Option<(&'static str, String)> {
    if message.injected {
        return None;
    }
    let role = match message.role.as_str() {
        "user" => "user",
        "assistant" => "assistant",
        _ => return None,
    };
    let text = if message.blocks.is_empty() {
        message.content.clone()
    } else {
        message
            .blocks
            .iter()
            .filter_map(|block| match block {
                SessionBlock::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some((role, text.to_string()))
}

/// 一条消息的收录文本：[`visible_message`] 截断到 `MAX_ROW_CHARS`
pub fn message_rows(messages: &[SessionMessage]) -> Vec<MessageRow> {
    messages
        .iter()
        .enumerate()
        .take(MAX_MESSAGES_PER_SOURCE)
        .filter_map(|(index, message)| {
            let (role, text) = visible_message(message)?;
            Some(MessageRow {
                index,
                role,
                text: truncate_chars(&text, MAX_ROW_CHARS),
            })
        })
        .collect()
}

pub(super) fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => text[..cut].to_string(),
        None => text.to_string(),
    }
}

/// 折叠大小写后的原文，连同折叠后每个字符对应的原文下标。
/// 大小写折叠用整串 `to_lowercase`；小写展开（如 İ → i + combining dot）会改变下标，
/// 按展开字符数映射回原文。默认 Unicode 小写唯一的上下文规则 Final_Sigma 不改变字符数。
struct FoldedText {
    normalized: String,
    original_positions: Vec<usize>,
}

impl FoldedText {
    fn new(text: &str) -> Self {
        Self {
            normalized: text.to_lowercase(),
            original_positions: text
                .chars()
                .enumerate()
                .flat_map(|(index, c)| std::iter::repeat_n(index, c.to_lowercase().count()))
                .collect(),
        }
    }

    /// `needle`（已折叠）从左到右、互不重叠的全部匹配区间（按原文字符计，左闭右开）
    fn phrase_ranges(&self, needle: &str) -> Vec<(usize, usize)> {
        if needle.is_empty() {
            return Vec::new();
        }
        let starts = self.normalized.match_indices(needle).map(|(byte, _)| byte);
        self.original_ranges(needle, starts)
    }

    /// 一个词（已折叠）的每一处出现，与自身重叠的也算（`哈哈` 在「哈哈哈」里有两处），否则
    /// [`tightest_span`] 会漏掉更短的一段。起点与终点都不减
    fn word_ranges(&self, word: &str) -> Vec<(usize, usize)> {
        let Some(first) = word.chars().next() else {
            return Vec::new();
        };
        let mut from = 0;
        let starts = std::iter::from_fn(|| {
            let start = from + self.normalized[from..].find(word)?;
            from = start + first.len_utf8();
            Some(start)
        });
        self.original_ranges(word, starts)
    }

    /// 把 `needle` 在折叠文本里的各个起点（字节，升序）换成原文的字符区间
    fn original_ranges(
        &self,
        needle: &str,
        starts: impl Iterator<Item = usize>,
    ) -> Vec<(usize, usize)> {
        let needle_chars = needle.chars().count();
        let mut previous_byte = 0;
        let mut normalized_at = 0;
        starts
            .map(|byte| {
                normalized_at += self.normalized[previous_byte..byte].chars().count();
                previous_byte = byte;
                let start = self.original_positions[normalized_at];
                let end = self.original_positions[normalized_at + needle_chars - 1] + 1;
                (start, end)
            })
            .collect()
    }
}

/// 查询整串在原文里的全部匹配区间（按字符计，左闭右开，互不重叠）
fn match_char_ranges(text: &str, query: &str) -> Vec<(usize, usize)> {
    FoldedText::new(text).phrase_ranges(&query.to_lowercase())
}

/// 多词匹配用的词（多词 spec「设计 1」）：折叠大小写后按 Unicode 空白拆开，去掉重复的，保留顺序。
/// 去重之前不足两段，或去重后超过 [`MAX_QUERY_WORDS`] 个词时是 `None`：只按整串匹配
fn query_words(query: &str) -> Option<Vec<String>> {
    let normalized = query.to_lowercase();
    normalized.split_whitespace().nth(1)?;
    let mut words: Vec<String> = Vec::new();
    for word in normalized.split_whitespace() {
        if words.iter().any(|known| known == word) {
            continue;
        }
        if words.len() == MAX_QUERY_WORDS {
            return None;
        }
        words.push(word.to_string());
    }
    Some(words)
}

/// 包含全部词的最短一段（按字符计，左闭右开）；一样短时取最靠前的，有词没出现时是 `None`。
/// `occurrences` 是每个词的全部出现处（[`FoldedText::word_ranges`]）。
///
/// 从后往前扫一遍起点，记住每个词在当前起点之后（含）最近的一处：同一个词越靠前的那处结束得也
/// 越早，所以以当前起点开头的最短一段就由它们组成。
fn tightest_span(occurrences: &[Vec<(usize, usize)>]) -> Option<(usize, usize)> {
    let mut events: Vec<(usize, usize, usize)> = occurrences
        .iter()
        .enumerate()
        .flat_map(|(word, ranges)| ranges.iter().map(move |&(start, end)| (start, end, word)))
        .collect();
    events.sort_unstable();
    let mut next_ends: Vec<Option<usize>> = vec![None; occurrences.len()];
    let mut best: Option<(usize, usize)> = None;
    for (start, end, word) in events.into_iter().rev() {
        next_ends[word] = Some(end);
        let Some(end) = next_ends
            .iter()
            .copied()
            .try_fold(0, |latest, end| Some(latest.max(end?)))
        else {
            continue;
        };
        if best.is_none_or(|(best_start, best_end)| end - start <= best_end - best_start) {
            best = Some((start, end));
        }
    }
    best
}

/// 查询在原文里首先该看的位置（按字符计，多词 spec「设计 6」）：第一处整串的起点；没有整串而查询
/// 能拆成几个词时，是包含全部词的最短一段的起点，词不全时是最先出现的那个词的起点。
/// 整串的匹配规则与 [`make_highlighted_snippet`] 相同。
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub(super) fn first_match_char_offset(text: &str, query: &str) -> Option<usize> {
    let folded = FoldedText::new(text);
    if let Some(&(start, _)) = folded.phrase_ranges(&query.to_lowercase()).first() {
        return Some(start);
    }
    let occurrences: Vec<_> = query_words(query)?
        .iter()
        .map(|word| folded.word_ranges(word))
        .collect();
    match tightest_span(&occurrences) {
        Some((start, _)) => Some(start),
        None => occurrences
            .iter()
            .filter_map(|ranges| ranges.first())
            .map(|&(start, _)| start)
            .min(),
    }
}

/// 取命中词附近的一段原文，并保留完整正文匹配产生的 UTF-16 高亮范围。
/// `context` 是命中词之外保留的字符数：命中前取 `context / 4`，命中后取其余；没有命中时从开头取
/// `context` 个字符。裁剪上下文或压缩空白后重新查找会改变结果（例如词尾 Σ 的大小写规则）。
fn make_highlighted_snippet(
    text: &str,
    query: &str,
    context: usize,
) -> (String, Vec<ContentHighlight>) {
    let hay: Vec<char> = text.chars().collect();
    let ranges = match_char_ranges(text, query);
    let window = match ranges.first() {
        Some(&range) => window_around(range, context, hay.len()),
        None => (0, context.min(hay.len())),
    };
    render_windows(&hay, &ranges, &[window])
}

/// 多词命中的摘录（多词 spec「设计 5」），连同这条消息里有哪些词（与 `words` 一一对应）。
/// 只看消息里有的词：包含它们的最短一段不超过 `context` 个字符时，围着这一段取一个窗口；超过时
/// 这一段里的每个词各取一小段，按原文顺序用 `…` 连接，重叠的合并。两种情况下选中的几个词之外的
/// 字符合计都不超过 `context`。高亮是每个词的全部出现处；一个词都没有时从开头取。
fn make_words_snippet(
    text: &str,
    words: &[String],
    context: usize,
) -> (String, Vec<ContentHighlight>, Vec<bool>) {
    let hay: Vec<char> = text.chars().collect();
    let folded = FoldedText::new(text);
    let occurrences: Vec<_> = words.iter().map(|word| folded.word_ranges(word)).collect();
    let present: Vec<bool> = occurrences.iter().map(|found| !found.is_empty()).collect();
    let occurrences: Vec<_> = occurrences
        .into_iter()
        .filter(|found| !found.is_empty())
        .collect();
    let windows = match tightest_span(&occurrences) {
        Some(span) => word_windows(&occurrences, span, context, hay.len()),
        None => vec![(0, context.min(hay.len()))],
    };
    let ranges: Vec<_> = occurrences.into_iter().flatten().collect();
    let (snippet, highlights) = render_windows(&hay, &ranges, &windows);
    (snippet, highlights, present)
}

/// [`make_words_snippet`] 取哪几段（按字符计，左闭右开，升序且互不重叠）。`span` 是
/// `occurrences` 的 [`tightest_span`]。
fn word_windows(
    occurrences: &[Vec<(usize, usize)>],
    span: (usize, usize),
    context: usize,
    len: usize,
) -> Vec<(usize, usize)> {
    let width = span.1 - span.0;
    if width > context {
        let share = context / occurrences.len();
        // 每个词在这一段里最靠前的一处；重叠或相接的窗口合成一段
        let windows = picked_words(occurrences, span)
            .into_iter()
            .map(|range| window_around(range, share, len));
        return merge_ranges(windows);
    }
    // 词与词之间的字符也算上下文
    let matched: usize = merge_ranges(picked_words(occurrences, span))
        .iter()
        .map(|(start, end)| end - start)
        .sum();
    vec![window_around(span, context - (width - matched), len)]
}

/// 每个词在 `span` 里最靠前的一处，按起点升序
fn picked_words(occurrences: &[Vec<(usize, usize)>], span: (usize, usize)) -> Vec<(usize, usize)> {
    let mut picked: Vec<_> = occurrences
        .iter()
        .filter_map(|ranges| ranges.iter().copied().find(|&(start, _)| start >= span.0))
        .collect();
    picked.sort_unstable();
    picked
}

/// 合并重叠或相接的区间；输入按起点升序
fn merge_ranges(ranges: impl IntoIterator<Item = (usize, usize)>) -> Vec<(usize, usize)> {
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        match merged.last_mut().filter(|last| start <= last.1) {
            Some(last) => last.1 = last.1.max(end),
            None => merged.push((start, end)),
        }
    }
    merged
}

/// 在一段命中外面留 `context` 个字符的窗口：之前取 `context / 4`，之后取其余
fn window_around((start, end): (usize, usize), context: usize, len: usize) -> (usize, usize) {
    let before = context / 4;
    (
        start.saturating_sub(before),
        (end + context - before).min(len),
    )
}

/// 把原文的几段（`windows`，升序、互不重叠）拼成摘录，段与段之间、以及没到原文两端的地方放 `…`；
/// `matched` 是要高亮的区间，可以重叠、不必有序。
fn render_windows(
    hay: &[char],
    matched: &[(usize, usize)],
    windows: &[(usize, usize)],
) -> (String, Vec<ContentHighlight>) {
    let mut is_match = vec![false; hay.len()];
    for &(start, end) in matched {
        is_match[start..end].fill(true);
    }
    let mut snippet = String::new();
    let mut highlights: Vec<ContentHighlight> = Vec::new();
    let mut utf16_at = 0;
    let mut append = |c: char, highlighted: bool| {
        let end = utf16_at + c.len_utf16();
        snippet.push(c);
        if highlighted {
            if let Some(previous) = highlights.last_mut().filter(|range| range.end == utf16_at) {
                previous.end = end;
            } else {
                highlights.push(ContentHighlight {
                    start: utf16_at,
                    end,
                });
            }
        }
        utf16_at = end;
    };
    if windows.first().is_some_and(|&(start, _)| start > 0) {
        append('…', false);
    }
    for (at, &(start, end)) in windows.iter().enumerate() {
        if at > 0 {
            append('…', false);
        }
        // 连续空白压成一个空格；开头的空白直接丢掉。范围跟随实际输出，
        // 一个压缩空格只要包含命中的原始空白，就保留高亮。
        let mut pending_space = false;
        let mut pending_highlight = false;
        let mut started = false;
        for index in start..end {
            let c = hay[index];
            if c.is_whitespace() {
                pending_space = started;
                pending_highlight |= is_match[index];
                continue;
            }
            if pending_space {
                append(' ', pending_highlight);
            }
            pending_space = false;
            pending_highlight = false;
            append(c, is_match[index]);
            started = true;
        }
    }
    if windows.last().is_some_and(|&(_, end)| end < hay.len()) {
        append('…', false);
    }
    (snippet, highlights)
}

#[cfg(test)]
fn make_snippet(text: &str, query: &str) -> String {
    make_highlighted_snippet(text, query, DEFAULT_SNIPPET_CHARS).0
}

/// FTS5 短语查询：整段查询按子串匹配
fn match_expression(query: &str) -> String {
    format!("\"{}\"", query.replace('"', "\"\""))
}

// Encode code points into ASCII terms so whitespace, punctuation and emoji
// retain literal substring semantics. Deduplicate postings within each message.
fn short_grams(normalized: &str, terms: ShortTerms) -> String {
    // 词项先编码成整数再排序去重：高 32 位是第一个字符，低 32 位在二元词项里是
    // 第二个字符的码点加一，在一元词项里是 0（U+0000 因此不会与一元词项混淆）。
    let mut keys = Vec::with_capacity(normalized.len() * 2);
    let all = terms == ShortTerms::All;
    let mut previous: Option<char> = None;
    for c in normalized.chars() {
        if all || !c.is_ascii() {
            keys.push(u64::from(c) << 32);
        }
        if let Some(p) = previous {
            if all || !c.is_ascii() || !p.is_ascii() {
                keys.push((u64::from(p) << 32) | (u64::from(c) + 1));
            }
        }
        previous = Some(c);
    }
    keys.sort_unstable();
    keys.dedup();
    let mut encoded = String::with_capacity(keys.len() * 8);
    for key in keys {
        let (a, b) = ((key >> 32) as u32, key as u32);
        if b == 0 {
            encoded.push('u');
            push_hex(&mut encoded, a);
        } else {
            encoded.push('b');
            push_hex(&mut encoded, a);
            encoded.push('z');
            push_hex(&mut encoded, b - 1);
        }
        encoded.push(' ');
    }
    encoded
}

/// 等价于 `{:x}`：小写、不补零。建库时逐词项走 `write!` 太慢。
fn push_hex(out: &mut String, value: u32) {
    let digits = (u32::BITS - value.leading_zeros()).div_ceil(4).max(1);
    for shift in (0..digits).rev() {
        let nibble = (value >> (shift * 4)) & 0xf;
        out.push(char::from(b"0123456789abcdef"[nibble as usize]));
    }
}

/// 折叠后的查询短于 trigram 的下限，要查短词表
fn is_short_query(normalized: &str) -> bool {
    normalized.chars().count() < MIN_MATCH_CHARS
}

fn short_query(query: &str) -> String {
    let mut chars = query.chars();
    let a = chars.next().expect("nonempty query") as u32;
    match chars.next() {
        Some(b) => format!("b{a:x}z{:x}", b as u32),
        None => format!("u{a:x}"),
    }
}

/// 哪些行算命中
#[derive(Clone, Copy)]
enum RowQuery<'a> {
    /// 含整串（已折叠）
    Phrase(&'a str),
    /// 含全部这些词（已折叠、去重，至少一个）
    Words(&'a [String]),
}

/// [`RowQuery`] 在一个范围里的查法：`FROM {table} m WHERE {condition}`
struct RowMatch {
    table: &'static str,
    condition: String,
    /// 查的是 trigram 表，有 bm25 分数（`m.rank`）
    scored: bool,
}

impl RowQuery<'_> {
    /// 在一个范围里怎么查，参数加进 `values`（条件里按序号引用）。索引答不了时是 `None`：
    /// 范围 `tool` 里的词全是 1–2 个 ASCII 字符（D109、D122）。
    ///
    /// 多个词时先用能查索引的词找出行：有 3 个字符以上的词就查 trigram 表，短词另查短词表；否则只查
    /// 短词表。短词表不收的词最后用原文核对，只按 ASCII 折叠大小写（D123）。短词条件里的 `+` 不能
    /// 去掉：没有它，SQLite 会改用 rowid 逐行探测 trigram 表，毫秒级的查询要几秒。
    fn in_scope(
        self,
        scope: SearchScope,
        values: &mut Vec<rusqlite::types::Value>,
    ) -> Option<RowMatch> {
        let tables = scope.tables();
        let words = match self {
            Self::Phrase(normalized) => {
                let scored = !is_short_query(normalized);
                let (table, expression) = if scored {
                    (tables.text, match_expression(normalized))
                } else {
                    (tables.short, short_query(normalized))
                };
                let mark = bind_text(values, expression);
                return Some(RowMatch {
                    table,
                    condition: format!("{table} MATCH {mark}"),
                    scored,
                });
            }
            Self::Words(words) => words,
        };
        let (short, long): (Vec<&str>, Vec<&str>) = words
            .iter()
            .map(String::as_str)
            .partition(|word| is_short_query(word));
        let (unindexed, short): (Vec<&str>, Vec<&str>) = short
            .into_iter()
            .partition(|word| word.is_ascii() && tables.short_terms == ShortTerms::NonAscii);
        let all_of = |words: &[&str], term: fn(&str) -> String| {
            words
                .iter()
                .map(|word| term(word))
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        let scored = !long.is_empty();
        let table = if scored { tables.text } else { tables.short };
        let mut conditions = Vec::new();
        if scored {
            let mark = bind_text(values, all_of(&long, match_expression));
            conditions.push(format!("{table} MATCH {mark}"));
        }
        if !short.is_empty() {
            let mark = bind_text(values, all_of(&short, short_query));
            let matched = format!("{} MATCH {mark}", tables.short);
            conditions.push(if scored {
                format!(
                    "+m.rowid IN (SELECT rowid FROM {} WHERE {matched})",
                    tables.short
                )
            } else {
                matched
            });
        }
        if conditions.is_empty() {
            return None;
        }
        if !unindexed.is_empty() {
            let checks: Vec<String> = unindexed
                .into_iter()
                .map(|word| format!("instr(b.folded, {}) > 0", bind_text(values, word.into())))
                .collect();
            // LIMIT 让子查询不被展开，每行原文只折叠一次
            conditions.push(format!(
                "EXISTS (SELECT 1 FROM (SELECT lower(text) AS folded FROM {}
                                        WHERE id = m.rowid LIMIT 1) b
                         WHERE {})",
                tables.body,
                checks.join(" AND ")
            ));
        }
        Some(RowMatch {
            table,
            condition: conditions.join(" AND "),
            scored,
        })
    }
}

/// 绑定一个文本参数，返回它的序号标记；已经绑定过同样的文本时复用
fn bind_text(values: &mut Vec<rusqlite::types::Value>, text: String) -> String {
    let value = rusqlite::types::Value::Text(text);
    let at = values
        .iter()
        .position(|bound| *bound == value)
        .unwrap_or_else(|| {
            values.push(value);
            values.len() - 1
        });
    format!("?{}", at + 1)
}

/// 索引操作的失败。格式版本更高、索引未建立、只读、取不到租约各有自己的值，调用方据此区分
/// 处理（CLI 映射到不同的退出码，GUI 提示升级），不必解析错误文字。
#[derive(Debug)]
pub enum IndexError {
    /// 库的格式版本比本程序高：不读不写，库里的一切原样保留
    Newer { found: i64, supported: i64 },
    /// 正文索引还没按当前格式建立（文件不存在或格式版本更低），本进程又没有写入权去建
    NotBuilt,
    /// 本进程没有写入权：不打开写连接，不建表、迁移、重建、清空、删文件
    ReadOnly,
    /// 在等待上限内取不到写入租约（另一个进程在写）
    Busy,
    /// 「搜索消息正文」开关已关闭；功能关掉不是失败
    Disabled,
    /// 搜索请求已被取消
    Cancelled,
    /// SQLite 报错；`context` 说明是在做什么时出的错
    Sqlite {
        context: &'static str,
        source: rusqlite::Error,
    },
    /// 文件操作失败
    Io {
        context: &'static str,
        source: std::io::Error,
    },
}

const OPEN_FAILED: &str = "Failed to open session index";
const INDEX_FAILED: &str = "Session index error";
const LEASE_FAILED: &str = "Failed to acquire the session index writer lease";
const REBUILD_FAILED: &str = "Failed to rebuild the corrupt session index";
const REMOVE_FAILED: &str = "Failed to remove the corrupt session index";

impl IndexError {
    fn open_failed(source: rusqlite::Error) -> Self {
        Self::Sqlite {
            context: OPEN_FAILED,
            source,
        }
    }

    /// 损坏类错误（`DatabaseCorrupt` / `NotADatabase`）：只有它们会触发库内重建或删文件
    pub fn is_corruption(&self) -> bool {
        matches!(self, Self::Sqlite { source, .. } if is_corruption(source))
    }
}

impl From<rusqlite::Error> for IndexError {
    fn from(source: rusqlite::Error) -> Self {
        Self::Sqlite {
            context: INDEX_FAILED,
            source,
        }
    }
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Newer { found, supported } => write!(
                f,
                "Session index was created by a newer version of CC Switch \
                 (index format {found}, this version supports {supported}); please upgrade"
            ),
            Self::NotBuilt => f.write_str("Session content index has not been built yet"),
            Self::ReadOnly => f.write_str("Session index is read-only in this process"),
            Self::Busy => f.write_str("Another process is writing the session index"),
            Self::Disabled => f.write_str(DISABLED),
            Self::Cancelled => f.write_str(SEARCH_CANCELLED),
            Self::Sqlite { context, source } => write!(f, "{context}: {source}"),
            Self::Io { context, source } => write!(f, "{context}: {source}"),
        }
    }
}

impl std::error::Error for IndexError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite { source, .. } => Some(source),
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// 调用方对索引的写入权（spec「设计 4」）。GUI 进程一律是 [`Access::Writer`]；
/// 其他进程按心跳的写入判定决定传哪个。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// 不打开写连接；遇到需要建表、迁移、重建、清空、修复的情况只报错
    ReadOnly,
    /// 可以写。需要写入租约的操作（格式重建、加列迁移、清空正文、损坏后的库内重建或删文件）
    /// 在 `lease_wait` 内取租约，取不到就不做并报 [`IndexError::Busy`]
    Writer { lease_wait: Duration },
}

/// GUI 进程的写入权：它独占写入，取租约的等待上限与同步相同
pub(super) const APP_ACCESS: Access = Access::Writer {
    lease_wait: SYNC_LEASE_WAIT,
};

/// 本进程持有的写入租约，clone 即共享，最后一份 drop 时释放。
///
/// 租约管的是进程之间：同一进程里的线程共用一份（按锁库路径），线程之间的先后仍由
/// `INDEX_LIFETIME`、索引槽和 `RUNNING` / `RERUN` 负责。这样一轮同步持有租约期间，
/// 同一进程里要租约的操作（打开时的迁移、损坏修复、清空）不会去等自己进程释放。
/// 本进程里凡是要取租约的地方都走这里，不直接用 [`WriterLease`]。
#[derive(Clone)]
pub struct ProcessLease {
    _lease: Arc<Mutex<WriterLease>>,
}

static PROCESS_LEASES: LazyLock<Mutex<HashMap<PathBuf, Weak<Mutex<WriterLease>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

impl ProcessLease {
    /// 本进程已持有 `lock` 的租约就直接共用；否则在 `wait` 内反复尝试取得。
    /// 等满上限仍被别的进程占着时返回 `Ok(None)`；锁库打不开等其他失败返回 `Err`。
    pub fn acquire(lock: &Path, wait: Duration) -> rusqlite::Result<Option<Self>> {
        if let Some(dir) = lock.parent() {
            let _ = fs::create_dir_all(dir);
        }
        make_private(lock);
        let deadline = Instant::now().checked_add(wait);
        loop {
            {
                let mut held = PROCESS_LEASES.lock_recover();
                if let Some(lease) = held.get(lock).and_then(Weak::upgrade) {
                    return Ok(Some(Self { _lease: lease }));
                }
                if let Some(lease) = WriterLease::acquire(lock, Duration::ZERO)? {
                    let lease = Arc::new(Mutex::new(lease));
                    held.retain(|_, weak| weak.strong_count() > 0);
                    held.insert(lock.to_path_buf(), Arc::downgrade(&lease));
                    return Ok(Some(Self { _lease: lease }));
                }
            }
            let remaining = match deadline {
                Some(deadline) => deadline.saturating_duration_since(Instant::now()),
                None => LEASE_RETRY_INTERVAL,
            };
            if remaining.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(LEASE_RETRY_INTERVAL.min(remaining));
        }
    }
}

/// 按调用方的写入权取 `path` 这个索引的写入租约。
pub(super) fn lease_for(path: &Path, access: Access) -> Result<ProcessLease, IndexError> {
    let Access::Writer { lease_wait } = access else {
        return Err(IndexError::ReadOnly);
    };
    match ProcessLease::acquire(&index_lock::lock_path(path), lease_wait) {
        Ok(Some(lease)) => Ok(lease),
        Ok(None) => Err(IndexError::Busy),
        Err(source) => Err(IndexError::Sqlite {
            context: LEASE_FAILED,
            source,
        }),
    }
}

/// 索引库与锁库只给属主读写（D83）：文件不存在就以 0600 新建（SQLite 随后打开这个空文件，
/// 它的 `-wal`、`-shm` 沿用库文件的权限）；已存在就按 [`tighten_permissions`] 尽力收紧。
/// 只在取得写入权的路径上调用（打开写连接、取租约）。非 unix 平台什么也不做。
fn make_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
        {
            Ok(_) => return,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                log::warn!(
                    "以 0600 新建会话索引文件失败（{}）: {error}",
                    path.display()
                );
                return;
            }
        }
    }
    tighten_permissions(path);
}

/// 已存在的索引文件对同组或其他用户可读写时改成 0600；文件不存在时什么也不做，
/// 失败只记日志（D83）。非 unix 平台什么也不做。
fn tighten_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = match fs::metadata(path) {
            Ok(meta) => meta.permissions().mode(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                log::warn!("读取会话索引文件权限失败（{}）: {error}", path.display());
                return;
            }
        };
        if mode & 0o077 != 0 {
            if let Err(error) = fs::set_permissions(path, fs::Permissions::from_mode(0o600)) {
                log::warn!("收紧会话索引文件权限失败（{}）: {error}", path.display());
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

pub(super) fn format_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
}

pub(super) fn refuse_newer(found: i64) -> Result<(), IndexError> {
    if found > INDEX_VERSION {
        return Err(IndexError::Newer {
            found,
            supported: INDEX_VERSION,
        });
    }
    Ok(())
}

/// 只读连接的格式检查：更高的不读，更低的（含新建的 0）按「未建立」处理
fn check_reader_format(conn: &Connection) -> Result<(), IndexError> {
    let found = format_version(conn)?;
    refuse_newer(found)?;
    if found < INDEX_VERSION {
        return Err(IndexError::NotBuilt);
    }
    Ok(())
}

pub struct SessionIndex {
    pub(super) conn: Connection,
    path: Option<PathBuf>,
    generation: Arc<()>,
}

impl SessionIndex {
    /// 以 GUI 的写入权打开写连接，见 [`Self::open_with`]
    #[cfg(test)]
    pub fn open(path: &Path) -> Result<Self, IndexError> {
        Self::open_with(path, SCHEMA, APP_ACCESS)
    }

    /// 打开写连接，并按两层版本策略检查：格式版本更高就拒绝（连日志模式都不改）；更低就持
    /// 租约重建正文；相同就检查 `schema` 里的已知列、表、索引，缺了才持租约补上。
    /// [`Access::ReadOnly`] 不打开写连接，直接返回 [`IndexError::ReadOnly`]。
    fn open_with(path: &Path, schema: &[KnownTable], access: Access) -> Result<Self, IndexError> {
        if access == Access::ReadOnly {
            return Err(IndexError::ReadOnly);
        }
        make_private(path);
        for suffix in ["-wal", "-shm"] {
            let mut file = path.as_os_str().to_owned();
            file.push(suffix);
            tighten_permissions(Path::new(&file));
        }
        let conn = Connection::open(path).map_err(IndexError::open_failed)?;
        conn.busy_timeout(WRITE_BUSY_TIMEOUT)
            .map_err(IndexError::open_failed)?;
        refuse_newer(format_version(&conn).map_err(IndexError::open_failed)?)?;
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .map_err(IndexError::open_failed)?;
        if !mode.eq_ignore_ascii_case("wal") {
            retry_busy(|| conn.pragma_update(None, "journal_mode", "WAL"))
                .map_err(IndexError::open_failed)?;
        }
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(IndexError::open_failed)?;
        Self::init(conn, Some(path.to_path_buf()), schema, || {
            lease_for(path, access).map(Some)
        })
    }

    pub(super) fn open_reader(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(READ_BUSY_TIMEOUT)?;
        Ok(Self {
            conn,
            path: Some(path.to_path_buf()),
            generation: Arc::new(()),
        })
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, IndexError> {
        let conn = Connection::open_in_memory().map_err(IndexError::open_failed)?;
        Self::init(conn, None, SCHEMA, || Ok(None))
    }

    /// 两层版本策略（spec「设计 4」）。不需要改动时不写库、不取租约；需要时先用 `take_lease`
    /// 取租约，持租约后重新检查一遍（等租约期间别的进程可能已经做完），再在一个事务里：
    /// 格式版本更低就删掉正文相关表、按当前格式重建并写版本号，`session_meta` 与
    /// `index_state` 保留（删掉描述旧正文的 key，见 [`delete_content_sync_state`]）；
    /// 然后补齐缺的表、列、索引。
    fn init(
        conn: Connection,
        path: Option<PathBuf>,
        schema: &[KnownTable],
        take_lease: impl FnOnce() -> Result<Option<ProcessLease>, IndexError>,
    ) -> Result<Self, IndexError> {
        let found = format_version(&conn).map_err(IndexError::open_failed)?;
        refuse_newer(found)?;
        let up_to_date = found == INDEX_VERSION
            && schema::missing(&conn, schema)
                .map_err(IndexError::open_failed)?
                .is_empty();
        if !up_to_date {
            let _lease = take_lease()?;
            let found = format_version(&conn).map_err(IndexError::open_failed)?;
            refuse_newer(found)?;
            write_transaction(&conn, |conn| {
                if found < INDEX_VERSION {
                    schema::drop_content_tables(conn, schema)?;
                }
                schema::add_missing(conn, &schema::missing(conn, schema)?)?;
                if found < INDEX_VERSION {
                    if schema::table_exists(conn, "index_state")? {
                        delete_content_sync_state(conn)?;
                    }
                    conn.pragma_update(None, "user_version", INDEX_VERSION)?;
                }
                Ok(())
            })
            .map_err(IndexError::open_failed)?;
        }
        Ok(Self {
            conn,
            path,
            generation: Arc::new(()),
        })
    }

    /// 一次性加载 `indexed_sources` 全表指纹，供一轮同步做 O(1) 内存比对，避免逐来源加锁点查。
    fn load_fingerprints(&self) -> rusqlite::Result<HashMap<(String, String), StoredFingerprint>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT provider_id, source_path, modified_ns, len FROM indexed_sources",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                StoredFingerprint {
                    modified_ns: row.get(2)?,
                    len: row.get(3)?,
                },
            ))
        })?;
        rows.collect()
    }

    pub fn stored_fingerprint(
        &self,
        provider_id: &str,
        source_path: &str,
    ) -> rusqlite::Result<Option<StoredFingerprint>> {
        self.conn
            .prepare_cached(
                "SELECT modified_ns, len FROM indexed_sources
                 WHERE provider_id = ?1 AND source_path = ?2",
            )?
            .query_row(params![provider_id, source_path], |row| {
                Ok(StoredFingerprint {
                    modified_ns: row.get(0)?,
                    len: row.get(1)?,
                })
            })
            .optional()
    }

    /// 用新解析的正文替换一个主来源的全部索引行，只写正文行（工具行、子来源用
    /// [`Self::write_source`]）。幂等整事务，BUSY 时整体重试。同步已改走
    /// [`Self::write_source`]，这个只有正文行的入口留给测试
    #[cfg(test)]
    pub fn replace_source(
        &mut self,
        provider_id: &str,
        source_path: &str,
        fingerprint: StoredFingerprint,
        rows: &[MessageRow],
    ) -> rusqlite::Result<()> {
        self.idempotent_write(|conn| {
            replace_source_rows(conn, provider_id, source_path, fingerprint, rows)
        })
    }

    /// 用新解析的各范围的行替换一个来源（主来源或子来源）的全部索引行：九张表里该来源的
    /// 旧行一起删掉，按 [`SourceRows`] 写进对应的组，`indexed_sources` 的指纹与父信息一起更新。
    /// 幂等整事务，BUSY 时整体重试。同步经 [`SourceWriter`] 写入，这个入口留给测试
    #[cfg(test)]
    pub fn write_source(
        &mut self,
        provider_id: &str,
        source_path: &str,
        fingerprint: StoredFingerprint,
        rows: &SourceRows,
    ) -> rusqlite::Result<()> {
        self.idempotent_write(|conn| {
            write_source_rows(conn, provider_id, source_path, fingerprint, rows)
        })
    }

    /// 幂等的整个写事务：每次尝试都是一个完整的 [`write_transaction`]，遇到 BUSY 时
    /// 按 [`retry_busy`] 整体重来。只能用于整体重放结果不变的事务。
    pub(super) fn idempotent_write<T>(
        &self,
        mut work: impl FnMut(&Connection) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        retry_busy(|| write_transaction(&self.conn, &mut work))
    }

    /// 合并三组共六张 FTS 表的段并 VACUUM（`*_body` 是普通表，由 VACUUM 整理；
    /// 会持锁数秒，只在大批量重建后调用）
    pub fn compact(&self) -> rusqlite::Result<()> {
        for group in TABLE_GROUPS {
            for table in [group.text, group.short] {
                self.conn.execute(
                    &format!("INSERT INTO {table} ({table}) VALUES ('optimize')"),
                    [],
                )?;
            }
        }
        self.conn.execute_batch("VACUUM;")?;
        self.checkpoint()
    }

    /// 一轮正文同步开始时调用：定下这一轮是不是批量模式（性能 spec「设计 1」）。标记已存在
    /// 就是；正文为空时写入标记，也是。
    fn enter_bulk_mode(&self) -> rusqlite::Result<bool> {
        let (pending, empty): (bool, bool) = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM index_state WHERE key = ?1),
                    NOT EXISTS(SELECT 1 FROM indexed_sources)",
            [schema::CONTENT_BULK_PENDING],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if empty && !pending {
            self.idempotent_write(|conn| {
                conn.execute(
                    "INSERT INTO index_state (key, value) VALUES (?1, 1)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    [schema::CONTENT_BULK_PENDING],
                )
            })?;
        }
        Ok(pending || empty)
    }

    /// 批量模式的一轮完整结束后的收尾。标记最后才删：中间任何一步失败或进程被杀，
    /// 下一轮仍是批量模式，会再整理一次
    fn leave_bulk_mode(&self) -> rusqlite::Result<()> {
        self.align_merge_settings(DEFAULT_MERGE)?;
        self.compact()?;
        self.idempotent_write(|conn| {
            conn.execute(
                "DELETE FROM index_state WHERE key = ?1",
                [schema::CONTENT_BULK_PENDING],
            )
        })?;
        Ok(())
    }

    /// 把三组共六张 FTS 表的合并参数设成 `wanted`；先读后写，已经是的不写，都是就不开写事务
    fn align_merge_settings(&self, wanted: MergeSettings) -> rusqlite::Result<()> {
        let mut stale = Vec::new();
        for table in TABLE_GROUPS
            .iter()
            .flat_map(|group| [group.text, group.short])
        {
            for ((key, value), (_, default)) in wanted.into_iter().zip(DEFAULT_MERGE) {
                let stored: Option<i64> = self
                    .conn
                    .query_row(
                        &format!("SELECT v FROM {table}_config WHERE k = ?1"),
                        [key],
                        |row| row.get(0),
                    )
                    .optional()?;
                if stored.unwrap_or(default) != value {
                    stale.push((table, key, value));
                }
            }
        }
        if stale.is_empty() {
            return Ok(());
        }
        self.idempotent_write(|conn| {
            for (table, key, value) in &stale {
                conn.execute(
                    &format!("INSERT INTO {table} ({table}, rank) VALUES (?1, ?2)"),
                    params![key, value],
                )?;
            }
            Ok(())
        })
    }

    /// 把 WAL 写回主库并截断，免得 `-wal` 文件留在磁盘上占空间
    pub fn checkpoint(&self) -> rusqlite::Result<()> {
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
    }

    /// 删除一个会话的全部索引行（幂等整事务，BUSY 时整体重试）
    pub fn remove_source(&mut self, provider_id: &str, source_path: &str) -> rusqlite::Result<()> {
        self.idempotent_write(|conn| remove_source_rows(conn, provider_id, source_path))
    }

    /// 删除一个会话连同它的子来源（`parent_path` 等于它的来源）的全部索引行，一个事务
    /// （幂等，BUSY 时整体重试）。GUI 删除会话时用（spec「设计 3」）
    pub fn remove_source_and_children(
        &mut self,
        provider_id: &str,
        source_path: &str,
    ) -> rusqlite::Result<()> {
        self.idempotent_write(|conn| {
            let children: Vec<String> = {
                let mut stmt = conn.prepare(
                    "SELECT source_path FROM indexed_sources
                     WHERE provider_id = ?1 AND parent_path = ?2",
                )?;
                let rows = stmt.query_map(params![provider_id, source_path], |row| row.get(0))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for child in children {
                remove_source_rows(conn, provider_id, &child)?;
            }
            remove_source_rows(conn, provider_id, source_path)
        })
    }

    /// 删掉已经不在会话列表里的源（会话在外部被删、移走）；扫描不完整的提供商保留旧正文和指纹。
    /// `keep` 含本轮见到的主来源与子来源；子来源属于 `incomplete_parents` 里的父会话
    /// （它的子来源本轮没读全）时同样保留。
    pub fn retain_sources(
        &mut self,
        keep: &HashSet<(String, String)>,
        complete_providers: &HashSet<String>,
        incomplete_parents: &HashSet<(String, String)>,
    ) -> rusqlite::Result<usize> {
        let stale: Vec<(String, String)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT provider_id, source_path, parent_path FROM indexed_sources")?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            let mut stale = Vec::new();
            for row in rows {
                let (key, parent) = row?;
                if complete_providers.contains(&key.0)
                    && !keep.contains(&key)
                    && !parent.as_ref().is_some_and(|parent| {
                        incomplete_parents.contains(&(key.0.clone(), parent.clone()))
                    })
                {
                    stale.push(key);
                }
            }
            stale
        };
        let removed = stale.len();
        for (provider_id, source_path) in stale {
            self.remove_source(&provider_id, &source_path)?;
        }
        Ok(removed)
    }

    /// 按会话聚合的正文命中。`providers` 为 None 时不按应用过滤。
    #[cfg(test)]
    pub fn search(
        &self,
        query: &str,
        providers: Option<&HashSet<String>>,
        limit: usize,
    ) -> rusqlite::Result<Vec<ContentHit>> {
        self.search_with_totals(query, providers, limit)
            .map(|result| result.hits)
    }

    /// 同 [`Self::search`]，另带截断前的会话总数、命中消息总数与截断标记。
    #[cfg(test)]
    fn search_with_totals(
        &self,
        query: &str,
        providers: Option<&HashSet<String>>,
        limit: usize,
    ) -> rusqlite::Result<SearchHits> {
        let filter = SearchFilter {
            providers: providers.map(|set| set.iter().cloned().collect()),
            ..SearchFilter::default()
        };
        self.search_cancellable(query, &filter, limit, &SearchTask::default())
    }

    /// 先按会话聚合全部命中，再排序截断到 `limit` 个会话，最后只为留下的会话取摘录。
    /// 三步与 `content_synced_at` 都在同一个读事务快照里。排序见 [`SearchRank`]：
    /// 1–2 字的查询没有 bm25 可用，一律按最近活跃排序，实际用的排序记在结果的 `rank` 里。
    ///
    /// 范围（spec「设计 5」）：`filter.scopes` 里的每个范围各做一次 MATCH（1–2 字查询用各自的
    /// 短词表；1–2 个 ASCII 字符的查询不搜 `tool`，见 [`SearchFilter::searched_scopes`]），
    /// 命中行按会话归并。会话的键是 `(provider_id, parent_path 有值取它，否则取
    /// source_path)`，子来源的命中计入父会话。取默认值（只有 `text`）时只查 `message_*`。
    /// 最近活跃排序下先分有、没有 `text` 命中两档（D110）；bm25 下先分三档（有 `text` 命中、只有 `tool` 命中、
    /// 只有 `agent` 命中），档内按该范围里最相关一行的 rank。会话内摘录先 `text`、再 `tool`、
    /// 再 `agent`；前面的范围已填满摘录条数时，后面的范围不取摘录，但命中照样计数。
    ///
    /// 多词匹配（多词 spec，`filter.match_words` 且查询能拆成几个词）：第 1 步按级别各做一次聚合，
    /// 会话归入它满足的最高一级，级别高的整体在前；过滤、统计与截断对三级合起来生效。整串这一级的
    /// 查询与结果不受影响。级别内的排序见 [`aggregate_sql`]，摘录见 [`pick_rows`] 与
    /// [`word_by_word_snippets`]。
    ///
    /// 过滤在聚合阶段生效（先于截断），按会话（子来源按父会话）判断。项目、时间与按
    /// `session_id` 排除都看 `session_meta`：没有元数据的会话，没有项目或时间条件时照常返回，
    /// 带项目或时间条件时不返回。一个会话在 `session_meta` 里有多行时，取活跃时间最近的那行
    /// 作为它的元数据（过滤、排序与结果里的 `session` 都用这一行）；按 `session_id` 排除或限定时
    /// 任一行的 `session_id` 相等就算。摘录条数与上下文长度按 `filter` 钳制后的值取，
    /// 摘录条数为 0 时跳过第 3 步，命中只有命中数。
    fn search_cancellable(
        &self,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
        task: &SearchTask,
    ) -> rusqlite::Result<SearchHits> {
        task.check()?;
        let query = query.trim();
        let normalized = query.to_lowercase();
        let short = is_short_query(&normalized);
        let rank = if short {
            SearchRank::Recent
        } else {
            filter.rank
        };
        // A read transaction keeps the aggregation, the snippet row IDs, source
        // metadata, message bodies, content_synced_at and content_skipped_sources on
        // one WAL snapshot while replace_source commits on the writer.
        let snapshot = self.conn.unchecked_transaction()?;
        let (synced_at, skipped_sources, incomplete_providers) =
            if schema::table_exists(&snapshot, "index_state")? {
                let read = |key: &str| -> rusqlite::Result<Option<i64>> {
                    snapshot
                        .query_row(
                            "SELECT value FROM index_state WHERE key = ?1",
                            [key],
                            |row| row.get(0),
                        )
                        .optional()
                };
                let skipped = read(schema::CONTENT_SKIPPED_SOURCES)?.unwrap_or(0);
                let prefix = schema::CONTENT_INCOMPLETE_PROVIDER;
                let prefix_len = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
                let mut incomplete = snapshot
                    .prepare(
                        "SELECT substr(key, ?1 + 1) FROM index_state
                     WHERE substr(key, 1, ?1) = ?2 ORDER BY key",
                    )?
                    .query_map(params![prefix_len, prefix], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                incomplete.sort();
                (
                    read(schema::CONTENT_SYNCED_AT)?,
                    usize::try_from(skipped).unwrap_or(0),
                    incomplete,
                )
            } else {
                (None, 0, Vec::new())
            };
        let empty = SearchHits {
            rank,
            synced_at,
            skipped_sources,
            incomplete_providers,
            words: filter.match_words.then(|| query_words(query)).flatten(),
            ..SearchHits::default()
        };
        if query.is_empty() || limit == 0 {
            return Ok(empty);
        }
        if filter.providers.as_ref().is_some_and(Vec::is_empty) {
            return Ok(empty);
        }
        let scopes = filter.searched_scopes(query);
        if scopes.is_empty() {
            return Ok(empty);
        }
        let words = empty.words.clone().unwrap_or_default();
        let phrase = [RowQuery::Phrase(&normalized)];
        let all_words = [RowQuery::Words(&words)];
        let each_word: Vec<RowQuery<'_>> = words
            .iter()
            .map(|word| RowQuery::Words(std::slice::from_ref(word)))
            .collect();
        let mut levels: Vec<(MatchLevel, &[RowQuery<'_>])> = vec![(MatchLevel::Phrase, &phrase)];
        if !words.is_empty() {
            levels.push((MatchLevel::Message, &all_words));
        }
        // 只有一个词时会话级与消息级相同
        if words.len() > 1 {
            levels.push((MatchLevel::Session, &each_word));
        }

        // 1. 聚合：每个会话的各范围命中消息数与排序键，过滤在这里生效（先于截断）。
        //    不限制命中行数，一个命中很多的会话不会挤掉其他会话。
        // 2. 排序并截断：统计覆盖全部会话，只留下前 limit 个会话的键、命中数与元数据
        let mut order: Vec<FoundSession> = Vec::new();
        let mut counts = LevelCounts::default();
        let mut total_matches = 0;
        let mut text_sessions = 0;
        // 已归入更高级别的会话；只搜整串时用不到
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for &(level, queries) in &levels {
            let Some((sql, arguments)) =
                aggregate_sql(&snapshot, &scopes, level, queries, filter, rank)?
            else {
                continue;
            };
            let mut stmt = snapshot.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(arguments.iter()))?;
            loop {
                task.check()?;
                let Some(row) = rows.next()? else { break };
                if levels.len() > 1 && !seen.insert((row.get(1)?, row.get(2)?)) {
                    continue;
                }
                let count = |column: usize| row.get::<_, i64>(column).map(|n| n as usize);
                let matches = match level {
                    MatchLevel::Phrase | MatchLevel::Message => ScopeMatches {
                        text: count(3)?,
                        tool: count(4)?,
                        agent: count(5)?,
                    },
                    // 没有哪条消息单独命中（D121）
                    MatchLevel::Session => ScopeMatches::default(),
                };
                counts.add(level);
                total_matches += matches.total();
                text_sessions += usize::from(matches.text > 0);
                if order.len() < limit {
                    let provider_id: String = row.get(1)?;
                    let source_path: String = row.get(2)?;
                    let session = match row.get::<_, Option<String>>(6)? {
                        Some(session_id) => Some(SessionMeta {
                            provider_id: provider_id.clone(),
                            session_id,
                            title: row.get(7)?,
                            summary: row.get(8)?,
                            project_dir: row.get(9)?,
                            created_at: row.get(10)?,
                            last_active_at: row.get(11)?,
                            source_path: Some(source_path.clone()),
                            resume_command: row.get(12)?,
                        }),
                        None => None,
                    };
                    order.push(FoundSession {
                        main_id: row.get(0)?,
                        provider_id,
                        source_path,
                        level,
                        matches,
                        session,
                    });
                }
            }
        }
        let total_sessions = counts.total();
        let found = SearchHits {
            total_sessions,
            total_matches,
            text_sessions,
            truncated: total_sessions > limit,
            levels: counts,
            ..empty
        };
        if order.is_empty() {
            return Ok(found);
        }

        let per_session = filter.snippet_limit();
        if per_session == 0 {
            let hits = order
                .into_iter()
                .map(|session| session.into_hit(Vec::new()))
                .collect();
            return Ok(SearchHits { hits, ..found });
        }
        let context = filter.snippet_context();

        // 3. 只为留下的会话取摘录，按级别各取各的
        let mut snippets: Vec<Vec<ContentSnippet>> = vec![Vec::new(); order.len()];
        for &(level, queries) in &levels {
            let sessions: Vec<usize> = (0..order.len())
                .filter(|&i| order[i].level == level)
                .collect();
            if sessions.is_empty() {
                continue;
            }
            match level {
                MatchLevel::Phrase | MatchLevel::Message => {
                    let picked = pick_rows(
                        &snapshot,
                        task,
                        &scopes,
                        queries[0],
                        rank,
                        per_session,
                        &order,
                        sessions,
                    )?;
                    read_snippets(&snapshot, task, &picked, &mut snippets, |_, raw| {
                        if level == MatchLevel::Phrase {
                            make_highlighted_snippet(raw, query, context)
                        } else {
                            let (text, highlights, _) = make_words_snippet(raw, &words, context);
                            (text, highlights)
                        }
                    })?;
                }
                MatchLevel::Session => word_by_word_snippets(
                    &snapshot,
                    task,
                    &scopes,
                    &words,
                    per_session,
                    context,
                    &order,
                    sessions,
                    &mut snippets,
                )?,
            }
        }
        let hits = order
            .into_iter()
            .zip(snippets)
            .map(|(session, snippets)| session.into_hit(snippets))
            .collect();
        Ok(SearchHits { hits, ..found })
    }
}

/// 聚合（[`SessionIndex::search_cancellable`] 的第 1 步）留下的一个会话
struct FoundSession {
    /// 主来源在 `indexed_sources` 里的 id；只有子来源命中时为 `None`
    main_id: Option<i64>,
    provider_id: String,
    /// 会话的键：主来源的 `source_path`（子来源的 `parent_path`）
    source_path: String,
    level: MatchLevel,
    matches: ScopeMatches,
    session: Option<SessionMeta>,
}

impl FoundSession {
    fn into_hit(self, snippets: Vec<ContentSnippet>) -> ContentHit {
        ContentHit {
            provider_id: self.provider_id,
            source_path: self.source_path,
            snippets,
            match_count: self.matches.total(),
            scope_matches: self.matches,
            level: self.level,
            session: self.session,
        }
    }
}

/// 选好要做摘录的一行：会话在 `order` 里的下标、范围、rowid
type PickedRow = (usize, SearchScope, i64);

/// 整串与消息两级的摘录行：范围按 text、tool、agent 的顺序依次填，每个会话在一个范围里按相关度
/// （最近活跃排序时按消息序号倒序）取前几行；前面的范围填满了就不再取。同一会话的行按先后排好。
#[allow(clippy::too_many_arguments)]
fn pick_rows(
    conn: &Connection,
    task: &SearchTask,
    scopes: &[SearchScope],
    query: RowQuery<'_>,
    rank: SearchRank,
    per_session: usize,
    order: &[FoundSession],
    sessions: Vec<usize>,
) -> rusqlite::Result<Vec<PickedRow>> {
    let mut remaining: HashMap<usize, usize> = sessions.iter().map(|&i| (i, per_session)).collect();
    let mut picked = Vec::new();
    for &scope in scopes {
        let wanted: Vec<usize> = sessions
            .iter()
            .copied()
            .filter(|i| remaining[i] > 0 && order[*i].matches.get(scope) > 0)
            .collect();
        if wanted.is_empty() {
            continue;
        }
        let mut top =
            top_snippet_rows(conn, task, scope, query, rank, per_session, order, &wanted)?;
        for i in wanted {
            // 同一快照里聚合到的命中必有命中行；缺了说明索引不一致，报错而不是给出残缺结果
            let rowids = top.remove(&i).ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            let left = remaining.entry(i).or_default();
            let take = rowids.len().min(*left);
            *left -= take;
            picked.extend(rowids.into_iter().take(take).map(|rowid| (i, scope, rowid)));
        }
    }
    Ok(picked)
}

/// 会话级的摘录（多词 spec「设计 5」）：按查询里词的顺序，给还没被已取摘录覆盖的词各取一条含它的
/// 消息，范围按 text、tool、agent 的顺序，同范围内最近的在前，直到用完 `per_session`。
/// 一条摘录会显示消息里有的全部词（[`make_words_snippet`]），所以同一条消息不会取第二次。
#[allow(clippy::too_many_arguments)]
fn word_by_word_snippets(
    conn: &Connection,
    task: &SearchTask,
    scopes: &[SearchScope],
    words: &[String],
    per_session: usize,
    context: usize,
    order: &[FoundSession],
    sessions: Vec<usize>,
    snippets: &mut [Vec<ContentSnippet>],
) -> rusqlite::Result<()> {
    let mut covered: HashMap<usize, Vec<bool>> = sessions
        .iter()
        .map(|&i| (i, vec![false; words.len()]))
        .collect();
    for (at, word) in words.iter().enumerate() {
        let mut wanted: Vec<usize> = sessions
            .iter()
            .copied()
            .filter(|i| !covered[i][at] && snippets[*i].len() < per_session)
            .collect();
        let mut picked: Vec<PickedRow> = Vec::new();
        for &scope in scopes {
            // 主来源没有命中任何词的会话只能从子来源取
            let here: Vec<usize> = wanted
                .iter()
                .copied()
                .filter(|&i| scope == SearchScope::Agent || order[i].main_id.is_some())
                .collect();
            if here.is_empty() {
                continue;
            }
            let query = RowQuery::Words(std::slice::from_ref(word));
            let top = top_snippet_rows(
                conn,
                task,
                scope,
                query,
                SearchRank::Recent,
                1,
                order,
                &here,
            )?;
            wanted.retain(|i| !top.contains_key(i));
            picked.extend(
                top.into_iter()
                    .flat_map(|(i, rowids)| rowids.into_iter().map(move |row| (i, scope, row))),
            );
        }
        // 同一快照里聚合时每个词都命中过；缺了说明索引不一致，报错而不是给出残缺结果
        if !wanted.is_empty() {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        read_snippets(conn, task, &picked, snippets, |i, raw| {
            let (text, highlights, present) = make_words_snippet(raw, words, context);
            if let Some(covered) = covered.get_mut(&i) {
                covered
                    .iter_mut()
                    .zip(present)
                    .for_each(|(covered, present)| *covered |= present);
            }
            (text, highlights)
        })?;
    }
    Ok(())
}

/// 读出选好的行，用 `render`（参数是会话的下标与原文）做成摘录，按 `picked` 的顺序接在各会话的
/// 摘录后面。
fn read_snippets(
    conn: &Connection,
    task: &SearchTask,
    picked: &[PickedRow],
    snippets: &mut [Vec<ContentSnippet>],
    mut render: impl FnMut(usize, &str) -> (String, Vec<ContentHighlight>),
) -> rusqlite::Result<()> {
    let mut by_row: HashMap<(SearchScope, i64), ContentSnippet> =
        HashMap::with_capacity(picked.len());
    for scope in SearchScope::ALL {
        let owners: HashMap<i64, usize> = picked
            .iter()
            .filter(|(_, row_scope, _)| *row_scope == scope)
            .map(|&(i, _, rowid)| (rowid, i))
            .collect();
        let selected: Vec<i64> = owners.keys().copied().collect();
        // DEFAULT_LIMIT needs <=600 parameters. Chunk larger internal callers
        // too, so this also works with SQLite's conservative variable limit.
        for chunk in selected.chunks(900) {
            task.check()?;
            // 两张 FTS 表都是 contentless，原文只在 *_body 里
            let sql = format!(
                "SELECT b.id, b.text, b.role, s.agent
                     FROM {} b JOIN indexed_sources s ON s.id = (b.id >> {ROW_SHIFT})
                     WHERE b.id IN ({})",
                scope.tables().body,
                vec!["?"; chunk.len()].join(",")
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(chunk))?;
            loop {
                task.check()?;
                let Some(row) = rows.next()? else { break };
                let rowid: i64 = row.get(0)?;
                // Build the small snippet before advancing the batch cursor;
                // do not retain up to 600 complete 20,000-character messages.
                let raw: String = row.get(1)?;
                task.check()?;
                let (text, highlights) = render(owners[&rowid], &raw);
                by_row.insert(
                    (scope, rowid),
                    ContentSnippet {
                        message_index: (rowid & ((1 << ROW_SHIFT) - 1)) as usize,
                        role: row.get(2)?,
                        text,
                        highlights,
                        scope,
                        agent: match scope {
                            SearchScope::Agent => row.get(3)?,
                            SearchScope::Text | SearchScope::Tool => None,
                        },
                    },
                );
            }
        }
    }
    for &(i, scope, rowid) in picked {
        let snippet = by_row
            .remove(&(scope, rowid))
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        snippets[i].push(snippet);
    }
    Ok(())
}

/// 摘录第 3 步里一个范围的摘录行：`wanted` 里的每个会话（`order` 的下标）按会话内的顺序取前
/// `per_session` 行，返回会话下标到 rowid 的列表（已按先后排好）。`text`、`tool` 一个会话只有
/// 主来源一个来源，按主来源分组；`agent` 一个会话可以有多个子来源，按会话的键分组，最近活跃
/// 排序时先按子来源的文件修改时间从新到旧，再按消息序号倒序。没有 bm25 分数可用时（`query` 只能查
/// 短词表）一律按最近活跃的顺序。
#[allow(clippy::too_many_arguments)]
fn top_snippet_rows(
    conn: &Connection,
    task: &SearchTask,
    scope: SearchScope,
    query: RowQuery<'_>,
    rank: SearchRank,
    per_session: usize,
    order: &[FoundSession],
    wanted: &[usize],
) -> rusqlite::Result<HashMap<usize, Vec<i64>>> {
    let mut bound = Vec::new();
    let Some(RowMatch {
        table,
        condition,
        scored,
    }) = query.in_scope(scope, &mut bound)
    else {
        return Ok(HashMap::new());
    };
    let rank = if scored { rank } else { SearchRank::Recent };
    let mut top: HashMap<usize, Vec<i64>> = HashMap::with_capacity(wanted.len());
    for chunk in wanted.chunks(900) {
        task.check()?;
        let marks = vec!["?"; chunk.len()].join(",");
        let mut arguments = bound.clone();
        match scope {
            SearchScope::Text | SearchScope::Tool => {
                let row_order = match rank {
                    SearchRank::Recent => "m.rowid DESC",
                    SearchRank::Bm25 => "m.rank, m.rowid",
                };
                // 常规会话数（<= 64）逐来源下推 FTS5 原生 docid 区间 `[lo, hi)`，
                // 避免 `(m.rowid >> 24) IN (...)` 阻断下推导致全倒排表重复扫描
                if chunk.len() <= 64 {
                    let lo_idx = bound.len() + 1;
                    let hi_idx = bound.len() + 2;
                    let sql = format!(
                        "SELECT m.rowid FROM {table} m
                         WHERE {condition} AND m.rowid >= ?{lo_idx} AND m.rowid < ?{hi_idx}
                         ORDER BY {row_order} LIMIT {per_session}"
                    );
                    let mut stmt = conn.prepare(&sql)?;
                    let mut args = bound.clone();
                    args.push(0i64.into());
                    args.push(0i64.into());
                    let lo_slot = args.len() - 2;
                    let hi_slot = args.len() - 1;
                    for &i in chunk {
                        task.check()?;
                        let id = order[i]
                            .main_id
                            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                        args[lo_slot] = (id << ROW_SHIFT).into();
                        args[hi_slot] = ((id + 1) << ROW_SHIFT).into();
                        let mut rows = stmt.query(params_from_iter(args.iter()))?;
                        let mut picked = Vec::new();
                        loop {
                            task.check()?;
                            let Some(row) = rows.next()? else { break };
                            picked.push(row.get::<_, i64>(0)?);
                        }
                        if !picked.is_empty() {
                            top.insert(i, picked);
                        }
                    }
                    continue;
                }
                let sql = format!(
                    "SELECT rowid FROM (
                         SELECT m.rowid AS rowid, ROW_NUMBER() OVER (
                             PARTITION BY m.rowid >> {ROW_SHIFT} ORDER BY {row_order}) AS n
                         FROM {table} m
                         WHERE {condition} AND (m.rowid >> {ROW_SHIFT}) IN ({marks}))
                     WHERE n <= {per_session} ORDER BY n"
                );
                let mut by_source = HashMap::with_capacity(chunk.len());
                for &i in chunk {
                    // 聚合到 text / tool 命中的会话必有主来源；没有说明索引不一致
                    let id = order[i]
                        .main_id
                        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                    by_source.insert(id, i);
                    arguments.push(id.into());
                }
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query(params_from_iter(arguments.iter()))?;
                loop {
                    task.check()?;
                    let Some(row) = rows.next()? else { break };
                    let rowid: i64 = row.get(0)?;
                    if let Some(&i) = by_source.get(&(rowid >> ROW_SHIFT)) {
                        top.entry(i).or_default().push(rowid);
                    }
                }
            }
            SearchScope::Agent => {
                let row_order = match rank {
                    SearchRank::Recent => "s.modified_ns IS NULL, s.modified_ns DESC, m.rowid DESC",
                    SearchRank::Bm25 => "m.rank, m.rowid",
                };
                let sql = format!(
                    "SELECT rowid, provider_id, session_path FROM (
                         SELECT m.rowid AS rowid, s.provider_id AS provider_id,
                                COALESCE(s.parent_path, s.source_path) AS session_path,
                                ROW_NUMBER() OVER (
                                    PARTITION BY s.provider_id, COALESCE(s.parent_path, s.source_path)
                                    ORDER BY {row_order}) AS n
                         FROM {table} m JOIN indexed_sources s ON s.id = (m.rowid >> {ROW_SHIFT})
                         WHERE {condition}
                           AND COALESCE(s.parent_path, s.source_path) IN ({marks}))
                     WHERE n <= {per_session} ORDER BY n"
                );
                let mut by_key: HashMap<(&str, &str), usize> = HashMap::with_capacity(chunk.len());
                for &i in chunk {
                    let session = &order[i];
                    by_key.insert(
                        (session.provider_id.as_str(), session.source_path.as_str()),
                        i,
                    );
                    arguments.push(session.source_path.clone().into());
                }
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query(params_from_iter(arguments.iter()))?;
                loop {
                    task.check()?;
                    let Some(row) = rows.next()? else { break };
                    let rowid: i64 = row.get(0)?;
                    let provider_id: String = row.get(1)?;
                    let session_path: String = row.get(2)?;
                    // 另一个应用里同路径的会话不在这次的结果里
                    if let Some(&i) = by_key.get(&(provider_id.as_str(), session_path.as_str())) {
                        top.entry(i).or_default().push(rowid);
                    }
                }
            }
        }
    }
    Ok(top)
}

/// 一个级别的聚合查询（[`SessionIndex::search_cancellable`] 的第 1 步）的 SQL 与按序号绑定的参数，
/// 列出 `queries` 里每一项都有命中行的会话；某一项在所选范围里都答不了时是 `None`（没有会话）。
/// 整串、消息两级只有一项；会话级每个词一项，命中数没有意义，不要用。每行一个会话：主来源 id（只有子来源命中时为 NULL）、`provider_id`、
/// 会话的键（`source_path`）、`text` / `tool` / `agent` 三个范围的命中消息数、该会话的元数据
/// （`session_id`、`title`、`summary`、`project_dir`、`created_at`、`last_active_at`、
/// `resume_command`，没有元数据时都是 NULL），已按级别与 `rank` 排好序（多词 spec「设计 4」）。
///
/// 每一项在每个所选范围里一个分支（`UNION ALL`），各自 MATCH 自己的表并按来源计数；再按会话的键
/// `(provider_id, COALESCE(parent_path, source_path))` 合并。子来源的父会话不必在
/// `indexed_sources` 里，也不必有元数据。同档同分、同活跃时间时较晚收录的会话在前：会话的收录
/// 顺序取主来源的 id（主来源不在索引里时取命中子来源里最小的 id），与命中在哪个范围无关。
///
/// 元数据按 `(provider_id, 会话的键)` 与 `session_meta` 关联（两表之间没有外键）。
/// `session_meta` 缺已知列时按默认值读（[`schema::select_list`]），整张表不存在时按没有元数据处理。
fn aggregate_sql(
    conn: &Connection,
    scopes: &[SearchScope],
    level: MatchLevel,
    queries: &[RowQuery<'_>],
    filter: &SearchFilter,
    rank: SearchRank,
) -> rusqlite::Result<Option<(String, Vec<rusqlite::types::Value>)>> {
    use rusqlite::types::Value;
    fn bind(values: &mut Vec<Value>, value: Value) -> String {
        values.push(value);
        format!("?{}", values.len())
    }
    let mut values = Vec::new();
    let mut matched: Vec<(usize, SearchScope, RowMatch)> = Vec::new();
    for (item, query) in queries.iter().enumerate() {
        let before = matched.len();
        for &scope in scopes {
            if let Some(rows) = query.in_scope(scope, &mut values) {
                matched.push((item, scope, rows));
            }
        }
        if matched.len() == before {
            return Ok(None);
        }
    }

    // 按应用过滤放在命中行上，与原来相同
    let providers = match &filter.providers {
        Some(providers) => {
            let marks: Vec<String> = providers
                .iter()
                .map(|provider| bind(&mut values, Value::Text(provider.clone())))
                .collect();
            format!("AND s.provider_id IN ({})", marks.join(", "))
        }
        None => String::new(),
    };

    let meta_table = meta::meta_table();
    let meta_rows = match schema::select_list(conn, meta_table)? {
        Some(columns) => format!("SELECT {columns} FROM session_meta WHERE source_path <> ''"),
        None => format!(
            "SELECT {} WHERE 0",
            meta_table
                .columns
                .iter()
                .map(|column| format!("{} AS {}", column.default, column.name))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };

    // 其余条件看元数据，放在按会话聚合之后、排序截断之前
    let mut conditions = Vec::new();
    if let Some(dir) = &filter.project_dir {
        let base = bind(&mut values, Value::Text(meta::project_dir_base(dir)));
        conditions.push(meta::project_dir_matches("meta.project_dir", &base));
    }
    if let Some(since) = filter.since {
        let mark = bind(&mut values, Value::Integer(since));
        conditions.push(format!("meta.active >= {mark}"));
    }
    if let Some(until) = filter.until {
        let mark = bind(&mut values, Value::Integer(until));
        conditions.push(format!("meta.active <= {mark}"));
    }
    if !filter.sessions.is_empty() {
        let marks: Vec<String> = filter
            .sessions
            .iter()
            .map(|id| bind(&mut values, Value::Text(id.clone())))
            .collect();
        let marks = marks.join(", ");
        conditions.push(format!(
            "(h.source_path IN ({marks}) OR EXISTS (
                 SELECT 1 FROM meta_rows x
                 WHERE x.provider_id = h.provider_id AND x.source_path = h.source_path
                   AND x.session_id IN ({marks})))"
        ));
    }
    if !filter.exclude_sessions.is_empty() {
        let marks: Vec<String> = filter
            .exclude_sessions
            .iter()
            .map(|id| bind(&mut values, Value::Text(id.clone())))
            .collect();
        let marks = marks.join(", ");
        conditions.push(format!(
            "h.source_path NOT IN ({marks}) AND NOT EXISTS (
                 SELECT 1 FROM meta_rows x
                 WHERE x.provider_id = h.provider_id AND x.source_path = h.source_path
                   AND x.session_id IN ({marks}))"
        ));
    }
    let conditions = if conditions.is_empty() {
        "1".to_string()
    } else {
        conditions.join(" AND ")
    };

    // 多于一项时各分支带上是第几项，合并后只留每一项都有的会话
    let several = queries.len() > 1;
    let branches: Vec<String> = matched
        .iter()
        .map(|(item, scope, rows)| {
            let scope = *scope;
            let RowMatch {
                table,
                condition,
                scored,
            } = rows;
            let item = if several {
                format!("{item} AS item, ")
            } else {
                String::new()
            };
            let position = scope.position();
            // 主来源（text、tool）自己就是会话；子来源（agent）归到父会话，
            // 会话的收录顺序取父会话主来源的 id
            let (session_path, order_id) = match scope {
                SearchScope::Text | SearchScope::Tool => ("s.source_path", "s.id"),
                SearchScope::Agent => (
                    "COALESCE(s.parent_path, s.source_path)",
                    "COALESCE((SELECT p.id FROM indexed_sources p
                               WHERE p.provider_id = s.provider_id
                                 AND p.source_path = s.parent_path), s.id)",
                ),
            };
            let best = if *scored { "MIN(m.rank)" } else { "NULL" };
            // 整串级逐行关联来源表。另外两级的词可以很常见、命中行很多，先按来源归并再关联快几倍
            let (counts, source_hits) = match level {
                MatchLevel::Phrase => (
                    format!("COUNT(*) AS matches, {best} AS best"),
                    format!(
                        "{table} m JOIN indexed_sources s ON s.id = (m.rowid >> {ROW_SHIFT})
                 WHERE {condition} {providers}
                 GROUP BY s.id"
                    ),
                ),
                MatchLevel::Message => {
                    let best = if rank == SearchRank::Bm25 { best } else { "NULL" };
                    (
                        "m.matches, m.best".to_string(),
                        format!(
                            "(SELECT m.rowid >> {ROW_SHIFT} AS id, COUNT(*) AS matches, {best} AS best
                              FROM {table} m WHERE {condition} GROUP BY 1) m
                             JOIN indexed_sources s ON s.id = m.id WHERE 1 {providers}"
                        ),
                    )
                }
                MatchLevel::Session => (
                    "0 AS matches, NULL AS best".to_string(),
                    format!(
                        "(SELECT DISTINCT m.rowid >> {ROW_SHIFT} AS id
                          FROM {table} m WHERE {condition}) m
                         JOIN indexed_sources s ON s.id = m.id WHERE 1 {providers}"
                    ),
                ),
            };
            format!(
                "SELECT {item}{position} AS scope, s.id AS source_id, {order_id} AS order_id,
                        s.provider_id AS provider_id, {session_path} AS session_path,
                        {counts}
                 FROM {source_hits}"
            )
        })
        .collect();
    let scope_hits = branches.join(" UNION ALL ");
    let having = if several {
        format!(" HAVING COUNT(DISTINCT item) = {}", queries.len())
    } else {
        String::new()
    };
    let (text, tool, agent) = (
        SearchScope::Text.position(),
        SearchScope::Tool.position(),
        SearchScope::Agent.position(),
    );

    // recent：先分两档（有 text 命中、没有 text 命中），档内按活跃时间（D110）。
    // bm25：先分档（有 text 命中、只有 tool 命中、只有 agent 命中），档内按该范围最相关一行的
    // rank；不同表的 bm25 分数不可比。同档同分、同活跃时间时较新收录的会话在前。
    // 消息级没有分数时（词都查短词表）档内按活跃时间；会话级不分档，只按活跃时间
    let by_activity = "meta.active IS NULL, meta.active DESC, h.order_id DESC";
    let by_score = format!(
        "h.tier, CASE h.tier WHEN {text} THEN h.text_best WHEN {tool} THEN h.tool_best
                     ELSE h.agent_best END"
    );
    let ordering = match (level, rank) {
        (MatchLevel::Session, _) => by_activity.to_string(),
        (_, SearchRank::Recent) => format!("h.tier <> {text}, {by_activity}"),
        (MatchLevel::Phrase, SearchRank::Bm25) => format!("{by_score}, h.order_id DESC"),
        (MatchLevel::Message, SearchRank::Bm25) => format!("{by_score}, {by_activity}"),
    };
    let active = meta::ACTIVE_AT;
    let sql = format!(
        "WITH scope_hits AS ({scope_hits}),
         hits AS (
             SELECT provider_id, session_path AS source_path,
                    MIN(order_id) AS order_id,
                    MAX(CASE WHEN scope IN ({text}, {tool}) THEN source_id END) AS main_id,
                    SUM(CASE WHEN scope = {text} THEN matches ELSE 0 END) AS text_matches,
                    SUM(CASE WHEN scope = {tool} THEN matches ELSE 0 END) AS tool_matches,
                    SUM(CASE WHEN scope = {agent} THEN matches ELSE 0 END) AS agent_matches,
                    MIN(scope) AS tier,
                    MIN(CASE WHEN scope = {text} THEN best END) AS text_best,
                    MIN(CASE WHEN scope = {tool} THEN best END) AS tool_best,
                    MIN(CASE WHEN scope = {agent} THEN best END) AS agent_best
             FROM scope_hits
             GROUP BY provider_id, session_path{having}),
         meta_rows AS ({meta_rows}),
         meta AS (
             SELECT * FROM (
                 SELECT meta_rows.*, {active} AS active, ROW_NUMBER() OVER (
                     PARTITION BY provider_id, source_path
                     ORDER BY {active} IS NULL, {active} DESC, session_id) AS pick
                 FROM meta_rows
                 WHERE EXISTS (
                     SELECT 1 FROM hits h
                     WHERE h.provider_id = meta_rows.provider_id
                       AND h.source_path = meta_rows.source_path))
             WHERE pick = 1)
         SELECT h.main_id, h.provider_id, h.source_path,
                h.text_matches, h.tool_matches, h.agent_matches,
                meta.session_id, meta.title, meta.summary, meta.project_dir,
                meta.created_at, meta.last_active_at, meta.resume_command
         FROM hits h LEFT JOIN meta
              ON meta.provider_id = h.provider_id AND meta.source_path = h.source_path
         WHERE {conditions}
         ORDER BY {ordering}"
    );
    Ok(Some((sql, values)))
}

/// [`SessionIndex::replace_source`] 的事务体（主来源、只有正文行）；由调用方开事务
#[cfg(test)]
fn replace_source_rows(
    conn: &Connection,
    provider_id: &str,
    source_path: &str,
    fingerprint: StoredFingerprint,
    rows: &[MessageRow],
) -> rusqlite::Result<()> {
    write_rows(
        conn,
        provider_id,
        source_path,
        fingerprint,
        (None, None),
        &[(TEXT_TABLES, rows)],
    )
}

/// 写入一个来源的事务体：由调用方开事务，批量模式下一批来源共用一个（见 [`SourceWriter`]）
fn write_source_rows(
    conn: &Connection,
    provider_id: &str,
    source_path: &str,
    fingerprint: StoredFingerprint,
    rows: &SourceRows,
) -> rusqlite::Result<()> {
    write_rows(
        conn,
        provider_id,
        source_path,
        fingerprint,
        rows.parent(),
        &rows.groups(),
    )
}

/// 删掉一个来源在九张正文表里的全部行（同一个 rowid 区间），更新或插入它在
/// `indexed_sources` 里的指纹与父信息，再把 `groups` 里的行写进各自的表。由调用方开事务
fn write_rows(
    conn: &Connection,
    provider_id: &str,
    source_path: &str,
    fingerprint: StoredFingerprint,
    (parent_path, agent): (Option<&str>, Option<&str>),
    groups: &[(TableGroup, &[MessageRow])],
) -> rusqlite::Result<()> {
    let existing: Option<i64> = conn
        .prepare_cached(
            "SELECT id FROM indexed_sources WHERE provider_id = ?1 AND source_path = ?2",
        )?
        .query_row(params![provider_id, source_path], |row| row.get(0))
        .optional()?;
    let id = match existing {
        Some(id) => {
            delete_rows(conn, id)?;
            conn.prepare_cached(
                "UPDATE indexed_sources SET modified_ns = ?1, len = ?2, parent_path = ?3, agent = ?4
                 WHERE id = ?5",
            )?
            .execute(params![
                fingerprint.modified_ns,
                fingerprint.len,
                parent_path,
                agent,
                id
            ])?;
            id
        }
        None => {
            conn.prepare_cached(
                "INSERT INTO indexed_sources
                     (provider_id, source_path, modified_ns, len, parent_path, agent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![
                provider_id,
                source_path,
                fingerprint.modified_ns,
                fingerprint.len,
                parent_path,
                agent
            ])?;
            conn.last_insert_rowid()
        }
    };
    for (group, rows) in groups {
        if rows.is_empty() {
            continue;
        }
        let mut body_insert = conn.prepare_cached(group.insert_body_sql)?;
        let mut text_insert = conn.prepare_cached(group.insert_text_sql)?;
        let mut short_insert = conn.prepare_cached(group.insert_short_sql)?;
        for row in *rows {
            let rowid = (id << ROW_SHIFT) + row.index as i64;
            let normalized = row.text.to_lowercase();
            body_insert.execute(params![rowid, row.role, row.text])?;
            text_insert.execute(params![rowid, normalized])?;
            // 没有可收的词项时写空串：每组三张表的行仍一一对应
            short_insert.execute(params![rowid, short_grams(&normalized, group.short_terms)])?;
        }
    }
    Ok(())
}

/// [`SessionIndex::remove_source`] 的事务体；由调用方开事务
fn remove_source_rows(
    conn: &Connection,
    provider_id: &str,
    source_path: &str,
) -> rusqlite::Result<()> {
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM indexed_sources WHERE provider_id = ?1 AND source_path = ?2",
            params![provider_id, source_path],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        delete_rows(conn, id)?;
        conn.execute("DELETE FROM indexed_sources WHERE id = ?1", params![id])?;
    }
    Ok(())
}

// ── 写事务规则（spec「设计 4」）────────────────────────────────────────
//
// 事务原语与重试策略分开：原语只负责「BEGIN IMMEDIATE → 执行一次 → 提交」，
// 重试只在原语之上、只对幂等的整个事务做，从不重放事务里的单条语句。
// 多事务的操作序列（一轮同步、整理）不自动重试。批量模式下的一批（`SourceWriter`）只重试
// 开头的 BEGIN IMMEDIATE：那时还没写任何东西，写锁拿到之后不会再遇到 BUSY。

/// 写事务原语：以 `BEGIN IMMEDIATE` 开始（一开始就拿写锁，等锁只发生在开头，不会在中途
/// 遇到等待也解决不了的快照冲突），把 `work` 执行恰好一次，成功则提交。
/// 失败时只在事务仍然活动的情况下回滚；回滚本身失败只记日志，返回的始终是原始错误。
pub(super) fn write_transaction<T>(
    conn: &Connection,
    work: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> rusqlite::Result<T> {
    write_transaction_with(conn, work, |conn| conn.execute_batch("ROLLBACK"))
}

/// [`write_transaction`] 的实现，回滚可替换（测试用）。
fn write_transaction_with<T>(
    conn: &Connection,
    work: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    rollback: impl FnOnce(&Connection) -> rusqlite::Result<()>,
) -> rusqlite::Result<T> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let unwind = RollbackOnUnwind(conn);
    let result = work(conn).and_then(|value| conn.execute_batch("COMMIT").map(|()| value));
    drop(unwind);
    if let Err(error) = &result {
        // 有些错误（磁盘满、IO 错误等）会让 SQLite 自己结束事务，这时不再回滚
        if !conn.is_autocommit() {
            if let Err(rollback_error) = rollback(conn) {
                log::warn!("回滚会话正文索引写事务失败（原始错误: {error}）: {rollback_error}");
            }
        }
    }
    result
}

/// `work` panic 时把事务回滚掉，别让常驻连接停在一个打开的写事务里。
struct RollbackOnUnwind<'a>(&'a Connection);

impl Drop for RollbackOnUnwind<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() && !self.0.is_autocommit() {
            let _ = self.0.execute_batch("ROLLBACK");
        }
    }
}

/// 幂等整事务的 BUSY 重试策略：`attempt` 每次都必须是一个完整的事务。
/// 最多重试 [`BUSY_RETRY_DELAYS`] 条数那么多次；下一次尝试连同它在开头最多等锁的
/// [`WRITE_BUSY_TIMEOUT`] 会超出 [`BUSY_RETRY_BUDGET`] 时不再重试。放弃时返回最后一次的
/// BUSY 错误本身，不包装。非 BUSY 的错误立即返回。
fn retry_busy<T>(mut attempt: impl FnMut() -> rusqlite::Result<T>) -> rusqlite::Result<T> {
    let started = Instant::now();
    let mut delays = BUSY_RETRY_DELAYS.iter();
    loop {
        match attempt() {
            Err(error) if index_lock::is_busy(&error) => {
                let Some(&delay) = delays.next() else {
                    return Err(error);
                };
                if started.elapsed() + delay + WRITE_BUSY_TIMEOUT > BUSY_RETRY_BUDGET {
                    return Err(error);
                }
                log::debug!("会话正文索引写事务遇到 BUSY，{delay:?} 后整体重试");
                std::thread::sleep(delay);
            }
            other => return other,
        }
    }
}

/// 删除一个来源在三组九张正文表里的全部行（同一个 rowid 区间）
fn delete_rows(conn: &Connection, source_id: i64) -> rusqlite::Result<()> {
    let (start, end) = (source_id << ROW_SHIFT, (source_id + 1) << ROW_SHIFT);
    for group in TABLE_GROUPS {
        for sql in [
            format!(
                "DELETE FROM {} WHERE rowid >= ?1 AND rowid < ?2",
                group.short
            ),
            format!(
                "DELETE FROM {} WHERE rowid >= ?1 AND rowid < ?2",
                group.text
            ),
            format!("DELETE FROM {} WHERE id >= ?1 AND id < ?2", group.body),
        ] {
            conn.execute(&sql, params![start, end])?;
        }
    }
    Ok(())
}

// ── 全局索引与后台同步 ───────────────────────────────────────────────

// Ordinary readers/writers share this guard. Initialization and deletion take
// it exclusively, so Windows can close readers before unlinking the cache and its WAL files.
pub(super) static INDEX_LIFETIME: RwLock<()> = RwLock::new(());

const SEARCH_CANCELLED: &str = "Session content search cancelled";
const SEARCH_PROGRESS_OPS: i32 = 1_000;
const MAX_EARLY_CANCELLATIONS: usize = 128;

#[derive(Default)]
struct SearchTask {
    cancelled: Arc<AtomicBool>,
}

impl SearchTask {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn check(&self) -> rusqlite::Result<()> {
        if self.is_cancelled() {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
                None,
            ));
        }
        Ok(())
    }

    fn run<T>(
        &self,
        conn: &Connection,
        f: impl FnOnce() -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Option<T>> {
        let cancelled = Arc::clone(&self.cancelled);
        conn.progress_handler(
            SEARCH_PROGRESS_OPS,
            Some(move || cancelled.load(Ordering::Relaxed)),
        );
        // Keep the callback scoped to this search on every exit, including
        // errors and unwinding, before the reader connection is released.
        let _progress = SearchProgress(conn);
        let result = self.check().and_then(|()| f()).and_then(|value| {
            self.check()?;
            Ok(value)
        });
        match result {
            Err(error)
                if self.is_cancelled()
                    && error.sqlite_error_code()
                        == Some(rusqlite::ErrorCode::OperationInterrupted) =>
            {
                Ok(None)
            }
            // A concurrent cancellation must never hide an open/SQL error (#9512).
            other => other.map(Some),
        }
    }
}

struct SearchProgress<'a>(&'a Connection);

impl Drop for SearchProgress<'_> {
    fn drop(&mut self) {
        self.0.progress_handler(0, None::<fn() -> bool>);
    }
}

#[derive(Default)]
struct SearchRequests {
    active: HashMap<String, Arc<SearchTask>>,
    // Cancellation can overtake the async search command's first poll.
    // Late cancellations use the same bounded queue; request IDs are unique.
    cancelled: VecDeque<String>,
}

impl SearchRequests {
    fn begin(&mut self, id: &str) -> Arc<SearchTask> {
        let task = Arc::new(SearchTask::default());
        if let Some(at) = self.cancelled.iter().position(|pending| pending == id) {
            self.cancelled.remove(at);
            task.cancel();
        }
        if let Some(previous) = self.active.insert(id.to_string(), Arc::clone(&task)) {
            previous.cancel();
        }
        task
    }

    fn cancel(&mut self, id: &str) {
        if let Some(task) = self.active.get(id) {
            task.cancel();
        } else if !self.cancelled.iter().any(|pending| pending == id) {
            if self.cancelled.len() == MAX_EARLY_CANCELLATIONS {
                self.cancelled.pop_front();
            }
            self.cancelled.push_back(id.to_string());
        }
    }
}

static SEARCH_REQUESTS: LazyLock<Mutex<SearchRequests>> =
    LazyLock::new(|| Mutex::new(SearchRequests::default()));

pub struct SearchRequest {
    id: String,
    task: Arc<SearchTask>,
}

impl Drop for SearchRequest {
    fn drop(&mut self) {
        let mut requests = SEARCH_REQUESTS.lock_recover();
        if requests
            .active
            .get(&self.id)
            .is_some_and(|task| Arc::ptr_eq(task, &self.task))
        {
            requests.active.remove(&self.id);
        }
    }
}

pub fn begin_search(id: String) -> SearchRequest {
    let task = SEARCH_REQUESTS.lock_recover().begin(&id);
    SearchRequest { id, task }
}

pub fn cancel_search(id: &str) {
    SEARCH_REQUESTS.lock_recover().cancel(id);
}

pub(super) static INDEX: LazyLock<Mutex<Option<SessionIndex>>> = LazyLock::new(|| Mutex::new(None));
static STATUS: LazyLock<Mutex<IndexStatus>> = LazyLock::new(|| Mutex::new(IndexStatus::default()));
static RUNNING: AtomicBool = AtomicBool::new(false);
static RERUN: AtomicBool = AtomicBool::new(false);

/// [`with_index_in`] 在持锁后再次检查开关时返回的哨兵：功能被关掉不是失败。
const DISABLED: &str = "Session content search is disabled";

pub fn index_path() -> PathBuf {
    crate::config::get_app_config_dir().join(INDEX_FILE)
}

pub fn enabled() -> bool {
    crate::settings::get_settings().session_content_search_enabled
}

pub fn status() -> IndexStatus {
    *STATUS.lock_recover()
}

/// 打开（必要时创建）索引后执行 `f`；功能关闭时不碰磁盘。以 GUI 的写入权执行，
/// 错误转成文字；要区分错误种类或换写入权时用 [`with_index_access`]。
fn with_index_in<T>(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    is_enabled: impl Fn() -> bool,
    f: impl FnOnce(&mut SessionIndex) -> rusqlite::Result<T>,
) -> Result<T, String> {
    with_index_access(slot, path, is_enabled, APP_ACCESS, f).map_err(|error| error.to_string())
}

/// 正文写入：「搜索消息正文」开关关闭时返回 [`IndexError::Disabled`]，不碰磁盘；
/// 其余同 [`with_open_index`]。
///
/// 开关必须在持有锁之后检查：关闭功能时 [`clear`] 在同一把锁里清空正文，
/// 锁外检查的话，已经通过检查、正在等锁的后台写入会在清空之后把正文重新写进去
fn with_index_access<T>(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    is_enabled: impl Fn() -> bool,
    access: Access,
    f: impl FnOnce(&mut SessionIndex) -> rusqlite::Result<T>,
) -> Result<T, IndexError> {
    with_open_index(
        slot,
        path,
        access,
        || {
            if is_enabled() {
                Ok(())
            } else {
                Err(IndexError::Disabled)
            }
        },
        f,
    )
}

/// 用常驻写连接执行 `f`，必要时先打开（按两层版本策略检查，见 [`SessionIndex::open_with`]）。
/// [`Access::ReadOnly`] 不打开写连接，直接返回 [`IndexError::ReadOnly`]。
///
/// 本身不看「搜索消息正文」开关：元数据（`session_meta`）的读写不受开关约束，直接调用它；
/// 正文写入经 [`with_index_access`]。`gate` 在持有索引槽的锁之后、打开库之前调用一次，
/// 返回错误时什么也不做，原样返回这个错误。
pub(super) fn with_open_index<T>(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    access: Access,
    gate: impl FnOnce() -> Result<(), IndexError>,
    f: impl FnOnce(&mut SessionIndex) -> rusqlite::Result<T>,
) -> Result<T, IndexError> {
    let mut held = hold_index(slot, path, access, gate)?;
    let generation = Arc::clone(&held.index().generation);
    let result = f(held.index());
    held.discard_if_stuck();
    drop(held);
    if result.as_ref().err().is_some_and(is_corruption) {
        discard_corrupt_index(slot, path, Some(generation), access);
    }
    result.map_err(IndexError::from)
}

/// 拿在手里的常驻写连接：索引槽锁着、生命周期锁也拿着，本进程的其他操作要等它放开。
/// 拿着期间不能再经 [`with_open_index`] 取同一个索引槽，会等自己。
struct HeldIndex<'a> {
    // 字段按声明顺序释放：先索引槽，后生命周期锁
    slot: MutexGuard<'a, Option<SessionIndex>>,
    _shared: Option<RwLockReadGuard<'static, ()>>,
    exclusive: Option<RwLockWriteGuard<'static, ()>>,
}

impl HeldIndex<'_> {
    fn index(&mut self) -> &mut SessionIndex {
        self.slot.as_mut().expect("hold_index opened the index")
    }

    /// 写事务失败且回滚也失败时，连接会停在未结束的事务里，之后在它上面开的事务都会失败。
    /// 丢掉这条常驻连接（关闭时 SQLite 会撤销未提交的改动），下次使用时重新打开。
    /// 之后不能再调用 [`Self::index`]。
    fn discard_if_stuck(&mut self) {
        if !self.index().conn.is_autocommit() {
            log::warn!("会话正文索引写连接停在未结束的事务里，已丢弃，下次使用时重新打开");
            *self.slot = None;
        }
    }
}

/// [`with_open_index`] 的前半：拿住索引槽与生命周期锁，过 `gate`，必要时打开写连接
fn hold_index<'a>(
    slot: &'a Mutex<Option<SessionIndex>>,
    path: &Path,
    access: Access,
    gate: impl FnOnce() -> Result<(), IndexError>,
) -> Result<HeldIndex<'a>, IndexError> {
    if access == Access::ReadOnly {
        return Err(IndexError::ReadOnly);
    }
    let mut shared = Some(
        INDEX_LIFETIME
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    let needs_open = {
        let guard = slot.lock_recover();
        guard.as_ref().is_none_or(|existing| {
            existing
                .path
                .as_deref()
                .is_some_and(|opened| opened != path)
        })
    };
    let exclusive = if needs_open {
        drop(shared.take());
        // Initial schema setup or switching config_dir may rebuild/reopen tables.
        // Ordinary writes and compaction keep sharing the lifetime guard with independent readers.
        Some(
            INDEX_LIFETIME
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    } else {
        None
    };
    let mut held = HeldIndex {
        slot: slot.lock_recover(),
        _shared: shared,
        exclusive,
    };
    gate()?;
    if held.slot.as_ref().is_none_or(|existing| {
        existing
            .path
            .as_deref()
            .is_some_and(|opened| opened != path)
    }) {
        *held.slot = None;
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        *held.slot = Some(open_or_recover(path, access)?);
    }
    Ok(held)
}

/// 打开写连接；报损坏时持租约修复后再打开一次（见 [`recover_corrupt_index`]）。
/// 只有损坏类错误才修复：权限不足、磁盘满、被占用等原样上报，不删任何东西。
/// 取不到租约时只报原来的错误，文件不动，留给有写入权的进程处理。
fn open_or_recover(path: &Path, access: Access) -> Result<SessionIndex, IndexError> {
    let first = match SessionIndex::open_with(path, SCHEMA, access) {
        Err(error) if error.is_corruption() => error,
        other => return other,
    };
    let _lease = match lease_for(path, access) {
        Ok(lease) => lease,
        Err(why) => {
            log::warn!("会话正文索引已损坏，但不做修复（{why}）: {first}");
            return Err(first);
        }
    };
    log::warn!("会话正文索引无法打开，修复: {first}");
    recover_corrupt_index(path)?;
    SessionIndex::open_with(path, SCHEMA, access)
}

fn is_corruption(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

/// 损坏后的恢复（spec「清空与损坏处理」）。调用方必须持有写入租约，并已关掉本进程的写连接。
///
/// 先库内重建：删掉全部表后按当前格式重建。库内重建也因损坏失败（文件已经无法作为数据库
/// 使用）才删除文件。库内重建遇到的非损坏类错误原样上报，不删任何东西。
fn recover_corrupt_index(path: &Path) -> Result<(), IndexError> {
    match rebuild_in_place(path) {
        Ok(()) => Ok(()),
        Err(error) if is_corruption(&error) => {
            log::warn!("会话正文索引无法在库内重建，删除文件: {error}");
            remove_index_files(path).map_err(|source| IndexError::Io {
                context: REMOVE_FAILED,
                source,
            })
        }
        Err(source) => Err(IndexError::Sqlite {
            context: REBUILD_FAILED,
            source,
        }),
    }
}

/// 在一个事务里删掉全部表（包括不认识的）并按当前格式重建，写上格式版本；
/// 之后 VACUUM，把被删表占过的页（可能正是坏页）一起丢掉。
fn rebuild_in_place(path: &Path) -> rusqlite::Result<()> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(WRITE_BUSY_TIMEOUT)?;
    write_transaction(&conn, |conn| {
        schema::drop_everything(conn)?;
        schema::add_missing(conn, &schema::missing(conn, SCHEMA)?)?;
        conn.pragma_update(None, "user_version", INDEX_VERSION)
    })?;
    match conn.execute_batch("VACUUM") {
        Err(error) if is_corruption(&error) => Err(error),
        Err(error) => {
            log::warn!("整理库内重建后的会话正文索引失败: {error}");
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// 查询或写入报损坏后调用：关掉本进程的写连接并按 [`recover_corrupt_index`] 修复。
/// 取不到租约（或没有写入权）时只记日志，什么都不动。
fn discard_corrupt_index(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    generation: Option<Arc<()>>,
    access: Access,
) {
    // 租约在生命周期锁之前取，与同步（先租约、后生命周期锁）的顺序一致
    let _lease = match lease_for(path, access) {
        Ok(lease) => lease,
        Err(why) => {
            log::warn!("会话正文索引已损坏，但不做修复（{why}），留给有写入权的进程处理");
            return;
        }
    };
    // Both readers and writers must close before rebuilding or unlinking the cache.
    let _lifetime = INDEX_LIFETIME
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut guard = slot.lock_recover();
    let same_generation = match (guard.as_ref(), generation.as_ref()) {
        (Some(index), Some(generation)) => Arc::ptr_eq(&index.generation, generation),
        (None, None) => true,
        _ => false,
    };
    // Another failed query may already have rebuilt this cache
    // while we were waiting for the exclusive guard.
    if same_generation {
        *guard = None;
        if let Err(error) = recover_corrupt_index(path) {
            log::warn!("修复损坏的会话正文索引失败: {error}");
        }
    }
}

fn remove_index_files(path: &Path) -> std::io::Result<()> {
    remove_index_files_with(path, |file| fs::remove_file(file))
}

fn remove_index_files_with(
    path: &Path,
    mut remove: impl FnMut(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut first_error = None;
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        if let Err(error) = remove(Path::new(&file)) {
            // 文件不存在说明已经清理；其他失败要上报，但仍尝试清理剩余文件。
            if error.kind() != std::io::ErrorKind::NotFound && first_error.is_none() {
                first_error = Some(error);
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// 在没有后台索引任务运行时关闭常驻的索引写连接，归还 FTS5 页缓存与文件描述符；
/// 下次搜索或增量索引时会通过 [`with_open_index`] 自动按需重开。
pub fn release_idle_connection() {
    release_idle_connection_in(&INDEX_LIFETIME, &INDEX, &RUNNING);
}

/// 以 GUI 的写入权打开一次索引（必要时持租约建库、迁移、修复），再关掉空闲的常驻连接。
/// 库文件或 `index_state` 还不存在、GUI 的心跳没处可写时调用。
pub(super) fn prepare_index() -> Result<(), IndexError> {
    with_open_index(&INDEX, &index_path(), APP_ACCESS, || Ok(()), |_| Ok(()))?;
    release_idle_connection();
    Ok(())
}

fn release_idle_connection_in(
    lifetime: &RwLock<()>,
    slot: &Mutex<Option<SessionIndex>>,
    running: &AtomicBool,
) {
    // 非阻塞获取排他生命周期锁，与 clear / discard_corrupt_index 遵守相同的锁协议；
    // 若当前有活跃搜索读者或写入，直接跳过，避免在轻量模式切换时阻塞 UI/托盘线程。
    let _lifetime = match lifetime.try_write() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    let mut guard = slot.lock_recover();
    if running.load(Ordering::SeqCst) {
        return;
    }
    *guard = None;
}

/// 只读预检当前索引库的格式版本：库文件存在且版本高于本程序时返回 [`IndexError::Newer`]，
/// 其余情况返回 `Ok(())`。供 `sync_session_index` 入口立即向前端汇报高版本库。
pub fn check_index_format() -> Result<(), IndexError> {
    let path = index_path();
    if !path.exists() {
        return Ok(());
    }
    let _lifetime = INDEX_LIFETIME
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let found = SessionIndex::open_reader(&path).and_then(|index| format_version(&index.conn));
    if let Ok(found) = found {
        refuse_newer(found)?;
    }
    Ok(())
}

/// 通知后台正文同步在退出前尽快让出写锁，并清除待重跑标记。
pub(super) fn request_shutdown() {
    SHUTDOWN.store(true, Ordering::SeqCst);
    RERUN.store(false, Ordering::SeqCst);
}

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

/// 库内清空正文（关闭「搜索消息正文」时调用），见 [`clear_in`]
pub fn clear() -> Result<(), IndexError> {
    RERUN.store(false, Ordering::SeqCst);
    for task in SEARCH_REQUESTS.lock_recover().active.values() {
        task.cancel();
    }
    clear_in(
        &INDEX,
        &STATUS,
        &index_path(),
        Access::Writer {
            lease_wait: CLEAR_LEASE_WAIT,
        },
    )
}

/// 库内清空正文（spec「清空与损坏处理」）：持写入租约，在一个事务里清空 `indexed_sources`
/// 与三组九张正文表（`message_*`、`tool_*`、`agent_*`）并删掉描述正文同步的 key
/// （见 [`delete_content_sync_state`]）；
/// `session_meta`、心跳和不认识的表、列、key 都不动，文件也不删。提交后尽力 VACUUM 一次，
/// 失败只记日志。库文件不存在时什么也不做；格式版本更高时报 [`IndexError::Newer`]，不改动。
/// 常驻写连接一并关掉（功能关闭后不再需要），同步进度复位。
pub(super) fn clear_in(
    slot: &Mutex<Option<SessionIndex>>,
    status: &Mutex<IndexStatus>,
    path: &Path,
    access: Access,
) -> Result<(), IndexError> {
    // 租约在生命周期锁之前取：同进程的同步持有租约时直接共用，不会互等
    let _lease = lease_for(path, access)?;
    let _lifetime = INDEX_LIFETIME
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut guard = slot.lock_recover();
    *guard = None;
    *status.lock_recover() = IndexStatus::default();
    if !path.exists() {
        return Ok(());
    }
    let cleared = SessionIndex::open_with(path, SCHEMA, access).and_then(|index| {
        write_transaction(&index.conn, clear_content)?;
        Ok(index)
    });
    match cleared {
        Ok(index) => {
            if let Err(error) = index.conn.execute_batch("VACUUM") {
                log::warn!("清空会话正文后整理索引失败: {error}");
            }
            Ok(())
        }
        Err(error) if error.is_corruption() => {
            log::warn!("清空会话正文时发现索引损坏，修复: {error}");
            recover_corrupt_index(path)
        }
        Err(error) => Err(error),
    }
}

/// [`clear_in`] 的事务体：只动 `indexed_sources`、九张正文表和描述正文同步的 `index_state` key
fn clear_content(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("DELETE FROM indexed_sources;")?;
    for group in TABLE_GROUPS {
        conn.execute_batch(&format!(
            "DELETE FROM {body};
             INSERT INTO {text} ({text}) VALUES ('delete-all');
             INSERT INTO {short} ({short}) VALUES ('delete-all');",
            body = group.body,
            text = group.text,
            short = group.short,
        ))?;
    }
    delete_content_sync_state(conn)
}

/// 删掉描述正文同步的 `index_state` key（`content_synced_at`、`content_skipped_sources`、
/// `content_bulk_pending`）：正文被清空或按新格式重建后它们不再成立。其余 key 不动。
fn delete_content_sync_state(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM index_state WHERE key IN (?1, ?2, ?3)",
        [
            schema::CONTENT_SYNCED_AT,
            schema::CONTENT_SKIPPED_SOURCES,
            schema::CONTENT_BULK_PENDING,
        ],
    )?;
    delete_incomplete_provider_keys(conn)
}

/// 删掉所有带 `content_incomplete_provider:` 前缀的 key。精确比较前缀（`LIKE` 里 `_` 是通配符）。
fn delete_incomplete_provider_keys(conn: &Connection) -> rusqlite::Result<()> {
    let prefix = schema::CONTENT_INCOMPLETE_PROVIDER;
    let prefix_len = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
    conn.execute(
        "DELETE FROM index_state WHERE substr(key, 1, ?1) = ?2",
        params![prefix_len, prefix],
    )?;
    Ok(())
}

/// GUI 启动时的自愈（spec「清空与损坏处理」）：开关关闭而库里还有正文，就库内清空一次。
/// 覆盖「别的进程在开关关闭后仍写入了正文」的残余情况。返回是否清空了。
pub fn clear_leftover_content() -> Result<bool, IndexError> {
    clear_leftover_content_in(
        &INDEX,
        &STATUS,
        &index_path(),
        enabled,
        Access::Writer {
            lease_wait: CLEAR_LEASE_WAIT,
        },
    )
}

/// [`clear_leftover_content`] 的实现，索引槽、路径、开关、写入权可替换（测试用）。
/// 先用只读连接看有没有正文，有才取租约清空，没有就不碰写连接。
fn clear_leftover_content_in(
    slot: &Mutex<Option<SessionIndex>>,
    status: &Mutex<IndexStatus>,
    path: &Path,
    is_enabled: impl Fn() -> bool,
    access: Access,
) -> Result<bool, IndexError> {
    if is_enabled() || !path.exists() || !has_content(path)? {
        return Ok(false);
    }
    clear_in(slot, status, path, access)?;
    Ok(true)
}

/// 只读地看库里有没有正文。各个格式版本的正文来源与正文都在这两张普通表里；
/// 格式版本更高时不读，报 [`IndexError::Newer`]。
fn has_content(path: &Path) -> Result<bool, IndexError> {
    let conn = SessionIndex::open_reader(path)?.conn;
    refuse_newer(format_version(&conn)?)?;
    for table in ["indexed_sources", "message_body", "tool_body", "agent_body"] {
        if schema::table_exists(&conn, table)?
            && conn.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {table})"),
                [],
                |row| row.get(0),
            )?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 会话删除后同步移除索引行，连同它的子来源（子代理转录）；索引没开或功能关闭时什么也不做
pub fn forget_source(provider_id: &str, source_path: &str) {
    forget_source_in(&INDEX, &index_path(), &enabled, provider_id, source_path);
}

/// [`forget_source`] 的实现，索引槽、路径、开关可替换（测试用）
fn forget_source_in(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    is_enabled: &dyn Fn() -> bool,
    provider_id: &str,
    source_path: &str,
) {
    if !is_enabled() {
        return;
    }
    if let Err(e) = with_index_in(slot, path, is_enabled, |index| {
        index.remove_source_and_children(provider_id, source_path)
    }) {
        log::warn!("移除会话正文索引失败: {e}");
    }
}

/// 在消息正文里搜索。索引打不开或查询失败时上报错误，不返回空结果：
/// 空结果会被界面当成「正文里没有这个词」，而索引只是缓存，坏了是可以修的。
/// 错误保留种类（例如 [`IndexError::Newer`]），供要区分处理的调用方使用。
///
/// GUI 的入口：只按应用过滤，请求 bm25 排序（1–2 字查询按最近活跃）；功能关闭时返回空结果。
pub fn try_search(
    query: &str,
    providers: Option<Vec<String>>,
    limit: usize,
    request: SearchRequest,
) -> Result<ContentSearchResult, IndexError> {
    let filter = SearchFilter {
        providers,
        ..SearchFilter::default()
    };
    app_search(
        &INDEX,
        &index_path(),
        enabled,
        APP_ACCESS,
        query,
        &filter,
        limit,
        &request.task,
    )
}

/// 带完整查询条件的正文搜索（CLI 用）：按应用、项目、时间过滤，排除指定会话，按 `filter.rank`
/// 排序（1–2 字查询请求 bm25 时按最近活跃，实际排序见结果的 `rank`），命中带上元数据，
/// 结果带出 `content_synced_at` 与 `content_skipped_sources`。`limit` 最大 [`DEFAULT_LIMIT`]。
///
/// `access` 为调用方的写入权（见 `ownership::decide_write`）：有写入权时同 [`try_search`]，
/// 必要时建库、迁移、修复；[`Access::ReadOnly`] 只用只读连接，库不存在或格式版本更低报
/// [`IndexError::NotBuilt`]。「搜索消息正文」开关关闭时报 [`IndexError::Disabled`]，
/// 不返回空结果（D18）；格式版本更高时报 [`IndexError::Newer`]。
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub fn search_filtered(
    query: &str,
    filter: &SearchFilter,
    limit: usize,
    access: Access,
) -> Result<FilteredSearchResult, IndexError> {
    search_filtered_in(
        &INDEX,
        &index_path(),
        enabled,
        access,
        query,
        filter,
        limit,
        &SearchTask::default(),
    )
}

/// [`search_filtered`] 的实现，索引槽、路径、开关可替换（测试用）
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
fn search_filtered_in(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    is_enabled: impl Fn() -> bool,
    access: Access,
    query: &str,
    filter: &SearchFilter,
    limit: usize,
    task: &SearchTask,
) -> Result<FilteredSearchResult, IndexError> {
    let found = search_access(slot, path, is_enabled, access, query, filter, limit, task)?
        .ok_or(IndexError::Disabled)?;
    Ok(FilteredSearchResult {
        hits: found.hits,
        total_sessions: found.total_sessions,
        total_matches: found.total_matches,
        text_sessions: found.text_sessions,
        truncated: found.truncated,
        words: found.words,
        levels: found.levels,
        rank: found.rank,
        synced_at: found.synced_at,
        skipped_sources: found.skipped_sources,
        incomplete_providers: found.incomplete_providers,
    })
}

/// [`search`] 的实现，索引槽、路径、开关可替换（测试用）。
#[cfg(test)]
fn search_in(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    is_enabled: impl Fn() -> bool,
    query: &str,
    providers: Option<Vec<String>>,
    limit: usize,
) -> Result<ContentSearchResult, String> {
    search_in_with_task(
        slot,
        path,
        is_enabled,
        query,
        providers,
        limit,
        &SearchTask::default(),
    )
}

/// 以 GUI 的写入权执行 [`app_search`]，错误转成文字（测试用）
#[cfg(test)]
fn search_in_with_task(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    is_enabled: impl Fn() -> bool,
    query: &str,
    providers: Option<Vec<String>>,
    limit: usize,
    task: &SearchTask,
) -> Result<ContentSearchResult, String> {
    let filter = SearchFilter {
        providers,
        ..SearchFilter::default()
    };
    app_search(
        slot, path, is_enabled, APP_ACCESS, query, &filter, limit, task,
    )
    .map_err(|error| error.to_string())
}

/// GUI 形式的结果：带当前同步进度；功能关闭或查询为空时是空结果
#[allow(clippy::too_many_arguments)]
fn app_search(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    is_enabled: impl Fn() -> bool,
    access: Access,
    query: &str,
    filter: &SearchFilter,
    limit: usize,
    task: &SearchTask,
) -> Result<ContentSearchResult, IndexError> {
    let status = status();
    let found = search_access(slot, path, is_enabled, access, query, filter, limit, task)?
        .unwrap_or_default();
    Ok(ContentSearchResult {
        hits: found.hits,
        status,
        total_sessions: found.total_sessions,
        total_matches: found.total_matches,
        truncated: found.truncated,
    })
}

/// 正文搜索。有写入权时，索引还没打开就先经 [`with_index_access`] 打开（必要时建库、迁移、
/// 修复），损坏时修复；[`Access::ReadOnly`] 只用只读连接，库不存在或格式版本更低报
/// [`IndexError::NotBuilt`]，损坏只报错。两种情况下格式版本更高都报 [`IndexError::Newer`]。
/// 「搜索消息正文」开关关闭时返回 `None`；查询为空时返回空结果，不碰库。
#[allow(clippy::too_many_arguments)]
fn search_access(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    is_enabled: impl Fn() -> bool,
    access: Access,
    query: &str,
    filter: &SearchFilter,
    limit: usize,
    task: &SearchTask,
) -> Result<Option<SearchHits>, IndexError> {
    if task.is_cancelled() {
        return Err(IndexError::Cancelled);
    }
    let mut lifetime = INDEX_LIFETIME
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !is_enabled() {
        return Ok(None);
    }
    if query.trim().is_empty() {
        return Ok(Some(SearchHits::default()));
    }
    if access == Access::ReadOnly {
        if !path.exists() {
            return Err(IndexError::NotBuilt);
        }
    } else {
        // Initialize or rebuild before opening a reader, but never wait for a
        // running writer just to check whether the index is already open.
        let needs_open = match slot.try_lock() {
            Ok(guard) => guard.is_none(),
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner().is_none(),
            Err(std::sync::TryLockError::WouldBlock) => false,
        };
        if needs_open || !path.exists() {
            drop(lifetime);
            match with_index_access(slot, path, &is_enabled, access, |_| Ok(())) {
                Ok(()) => {}
                Err(IndexError::Disabled) => return Ok(None),
                Err(error) => {
                    log::warn!("会话正文搜索失败: {error}");
                    return Err(error);
                }
            }
            lifetime = INDEX_LIFETIME
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !is_enabled() {
                return Ok(None);
            }
        }
    }
    if task.is_cancelled() {
        return Err(IndexError::Cancelled);
    }
    let result = SessionIndex::open_reader(path)
        .map_err(IndexError::from)
        .and_then(|index| {
            check_reader_format(&index.conn)?;
            task.run(&index.conn, || {
                index.search_cancellable(query, filter, limit.min(DEFAULT_LIMIT), task)
            })
            .map_err(IndexError::from)
        });
    if access != Access::ReadOnly && result.as_ref().err().is_some_and(IndexError::is_corruption) {
        let generation = slot
            .lock_recover()
            .as_ref()
            .map(|index| Arc::clone(&index.generation));
        drop(lifetime);
        discard_corrupt_index(slot, path, generation, access);
    }
    let found = result
        .inspect_err(|error| log::warn!("会话正文搜索失败: {error}"))?
        .ok_or(IndexError::Cancelled)?;
    Ok(Some(found))
}

/// 在后台线程里把索引同步到当前的会话列表；已经在跑时只记一次「跑完再来一遍」。
/// `on_status` 在开始、每处理一批、结束时各调用一次。
pub fn start_sync<F>(on_status: F) -> IndexStatus
where
    F: Fn(IndexStatus) + Send + 'static,
{
    if !enabled() || SHUTDOWN.load(Ordering::SeqCst) {
        return status();
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        RERUN.store(true, Ordering::SeqCst);
        return status();
    }
    spawn_sync(on_status);
    status()
}

/// GUI 的后台定时同步（spec「设计 4」，D27）：开关开启、本进程没有同步在跑时才启动一轮，
/// 已有同步在跑就跳过，不排重跑。`due` 表示 10 分钟的定时到了；没到时只在上一轮因取不到
/// 写入租约而推迟（留下了「还需要同步」的标记）时启动，用来尽快重试。返回是否启动了。
pub fn start_background_sync<F>(due: bool, on_status: F) -> bool
where
    F: Fn(IndexStatus) + Send + 'static,
{
    background_sync_in(&RUNNING, &RERUN, enabled, due, || spawn_sync(on_status))
}

/// [`start_background_sync`] 的判定，标志、开关、启动动作可替换（测试用）
fn background_sync_in(
    running: &AtomicBool,
    rerun: &AtomicBool,
    is_enabled: impl Fn() -> bool,
    due: bool,
    spawn: impl FnOnce(),
) -> bool {
    if SHUTDOWN.load(Ordering::SeqCst) || !(due || rerun.load(Ordering::SeqCst)) || !is_enabled() {
        return false;
    }
    if running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return false;
    }
    spawn();
    true
}

/// 起后台线程跑 [`sync_loop`]；调用前 `RUNNING` 必须已被调用方置为 true
fn spawn_sync<F>(on_status: F)
where
    F: Fn(IndexStatus) + Send + 'static,
{
    std::thread::spawn(move || {
        sync_loop(&RUNNING, &RERUN, || run_sync(&on_status));
        release_idle_connection();
    });
}

/// 一轮同步的结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncOutcome {
    /// 持有写入租约跑完了一轮（单个来源失败只跳过，不影响这里）
    Completed,
    /// 另一个进程持有写入租约，本轮没有开始
    Deferred,
}

/// [`start_sync`] 后台线程的主循环；调用前 `running` 必须已被本线程置为 true。
///
/// 跑完一轮时如果期间又有人请求（`rerun`），接着再跑；取不到写入租约时不报成功，
/// 把 `rerun` 留成 true 作为「还需要同步」的标记，结束本线程，等下一次触发再同步。
fn sync_loop(running: &AtomicBool, rerun: &AtomicBool, mut run: impl FnMut() -> SyncOutcome) {
    loop {
        rerun.store(false, Ordering::SeqCst);
        if run() == SyncOutcome::Deferred {
            rerun.store(true, Ordering::SeqCst);
            running.store(false, Ordering::SeqCst);
            return;
        }
        if rerun.load(Ordering::SeqCst) {
            continue;
        }
        running.store(false, Ordering::SeqCst);
        // 收尾的这一刻又有人请求同步：自己接着跑，别把请求丢掉
        if rerun.load(Ordering::SeqCst) && !running.swap(true, Ordering::SeqCst) {
            continue;
        }
        return;
    }
}

fn set_status(status: IndexStatus, on_status: &dyn Fn(IndexStatus)) {
    *STATUS.lock_recover() = status;
    on_status(status);
}

fn run_sync(on_status: &dyn Fn(IndexStatus)) -> SyncOutcome {
    let path = index_path();
    // GUI 独占写入，不让出；非 GUI 进程在来源之间看到新鲜的心跳就让出
    let interrupts = Interrupts::new(&path, !super::ownership::is_app(), None);
    run_leased(&index_lock::lock_path(&path), SYNC_LEASE_WAIT, || {
        // 格式版本更高时 sync_round 已记日志；GUI 这边没有别的可做
        let _ = sync_round(on_status, &interrupts);
    })
}

/// 持有写入租约执行 `round`（整轮，含整理与检查点），结束后释放。租约是进程内共享的
/// [`ProcessLease`]：这一轮里打开索引时的迁移、损坏修复直接共用它。
/// 等待上限内取不到租约（或锁库打不开）时不执行，返回 [`SyncOutcome::Deferred`]。
fn run_leased(lock: &Path, wait: Duration, round: impl FnOnce()) -> SyncOutcome {
    let lease = match ProcessLease::acquire(lock, wait) {
        Ok(Some(lease)) => lease,
        Ok(None) => {
            log::info!("另一个进程正在写会话正文索引，本轮同步推迟");
            return SyncOutcome::Deferred;
        }
        Err(e) => {
            log::warn!("获取会话正文索引写入租约失败，本轮同步推迟: {e}");
            return SyncOutcome::Deferred;
        }
    };
    round();
    drop(lease);
    SyncOutcome::Completed
}

/// 一轮同步怎么结束的
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncEnd {
    /// 所有来源都处理过了（单个来源失败只跳过），并记下了 `content_synced_at` 与
    /// `content_skipped_sources`
    Completed,
    /// 非 GUI 进程在来源之间看到了 GUI 的新鲜心跳，停下把写入交还 GUI
    Yielded,
    /// 到了调用方给的截止时间，在来源之间停下
    TimedOut,
    /// 「搜索消息正文」开关在同步途中被关掉了
    Disabled,
}

/// 一轮同步的结果。中途停下（让出、超时、开关关闭）时已写入的来源保留，
/// `content_synced_at` 与 `content_skipped_sources` 不更新，下一轮按指纹接着做
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncReport {
    pub end: SyncEnd,
    /// 本轮重建过正文的来源数
    pub changed: usize,
    /// 已处理（含未变化而跳过）的来源数
    pub processed: usize,
    /// 本轮扫描到的来源总数
    pub total: usize,
    /// 本轮已处理的来源里被跳过的数目（校验不通过、取指纹、读取或写入失败），见 [`SourceSync`]
    pub skipped: usize,
}

/// 同步一个来源的结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceSync {
    /// 指纹没变，没动
    Unchanged,
    /// 正文已按最新内容写入；批量模式下要等所在的那一批提交成功才算已重建，见 [`SourceWriter`]
    Rebuilt,
    /// 来源校验不通过、取指纹失败、读取失败或写入失败：保留旧正文与旧指纹，下一轮照常重试
    Skipped,
}

/// 来源之间的停止原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interrupt {
    Yield,
    Deadline,
}

/// 同步途中读 GUI 心跳的最短间隔（性能 spec「设计 4」，D105）
const HEARTBEAT_READ_INTERVAL: Duration = Duration::from_millis(500);

/// 一轮同步在来源之间做的检查：先看要不要把写入让给 GUI，再看截止时间。
/// 正在处理的那个来源不会被打断。
struct Interrupts {
    path: PathBuf,
    /// 本进程不是 GUI：GUI 的心跳新鲜时让出
    yield_to_app: bool,
    deadline: Option<Instant>,
    /// 上次读心跳的时间
    last_read: Cell<Option<Instant>>,
    /// 时钟与读心跳，测试里替换
    clock: Box<dyn Fn() -> Instant>,
    heartbeat_is_fresh: Box<dyn Fn(&Path) -> bool>,
}

impl Interrupts {
    fn new(path: &Path, yield_to_app: bool, deadline: Option<Instant>) -> Self {
        Self {
            path: path.to_path_buf(),
            yield_to_app,
            deadline,
            last_read: Cell::new(None),
            clock: Box::new(Instant::now),
            heartbeat_is_fresh: Box::new(super::ownership::app_heartbeat_is_fresh),
        }
    }

    /// 心跳最多每 [`HEARTBEAT_READ_INTERVAL`] 读一次，没到间隔时当作没有新鲜的心跳；
    /// 截止时间每次都查。
    fn check(&self) -> Option<Interrupt> {
        if SHUTDOWN.load(Ordering::SeqCst) {
            return Some(Interrupt::Deadline);
        }
        let now = (self.clock)();
        if self.yield_to_app
            && self
                .last_read
                .get()
                .is_none_or(|at| now.duration_since(at) >= HEARTBEAT_READ_INTERVAL)
        {
            self.last_read.set(Some(now));
            if (self.heartbeat_is_fresh)(&self.path) {
                return Some(Interrupt::Yield);
            }
        }
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            return Some(Interrupt::Deadline);
        }
        None
    }
}

/// 给非 GUI 调用方（CLI）的同步入口：在当前线程里同步执行一轮正文同步，含扫描与元数据快照
/// （走 `scan_for_index`），跑完才返回。调用方先经
/// [`decide_write`](super::ownership::decide_write) 取得写入权，并在调用期间一直持有 `grant`，
/// 这一轮直接共用它的租约。
///
/// 派发每个来源之前、每次写库之前检查一次：GUI 的心跳新鲜就让出（[`SyncEnd::Yielded`]），
/// 过了 `deadline` 就停下（[`SyncEnd::TimedOut`]）；正在解析或写入的来源不会被打断。中途停下时
/// 已写入的来源保留，已解析未写入的丢弃，`content_synced_at` 不更新。开关关闭时报
/// [`IndexError::Disabled`]，格式版本更高时报 [`IndexError::Newer`]，本进程已有一轮同步在跑时报
/// [`IndexError::Busy`]。
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub fn sync_blocking(
    _grant: &super::ownership::WriteGrant,
    deadline: Option<Instant>,
) -> Result<SyncReport, IndexError> {
    if !enabled() {
        return Err(IndexError::Disabled);
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err(IndexError::Busy);
    }
    let path = index_path();
    let interrupts = Interrupts::new(&path, !super::ownership::is_app(), deadline);
    let mut report = None;
    // 租约已由 grant 持有，这里只是共用，不等待
    let outcome = run_leased(&index_lock::lock_path(&path), Duration::ZERO, || {
        report = Some(sync_round(&|_| {}, &interrupts));
    });
    RUNNING.store(false, Ordering::SeqCst);
    release_idle_connection();
    match (outcome, report) {
        (SyncOutcome::Completed, Some(report)) => report,
        _ => Err(IndexError::Busy),
    }
}

/// 一轮完整的正文同步；调用方必须持有写入租约。格式版本更高时什么也不做，报
/// [`IndexError::Newer`]。
fn sync_round(
    on_status: &dyn Fn(IndexStatus),
    interrupts: &Interrupts,
) -> Result<SyncReport, IndexError> {
    let path = index_path();
    let (scan, children) = match scan_unless_newer(&path, || {
        let scan = super::scan_for_index();
        // 子来源（子代理转录）由同步自己找，不进扫描结果（spec「设计 3」）
        let children = super::children::discover(&scan.sessions);
        (scan, children)
    }) {
        Ok(found) => found,
        Err(error) => {
            log::warn!("会话正文索引不可用，本轮不同步: {error}");
            set_status(IndexStatus::default(), on_status);
            return Err(error);
        }
    };
    let mut revisions = super::search_revision::SqliteRevisions::default();
    sync_round_in(
        &INDEX,
        &path,
        &enabled,
        scan,
        children,
        ParseLimits::for_this_machine(),
        &mut |provider_id, source_path, parent, stored| {
            check_source(provider_id, source_path, parent, stored, &mut revisions)
        },
        &mut write_source_rows,
        &mut || interrupts.check(),
        &|status| set_status(status, on_status),
    )
}

/// 库的格式版本更高时报 [`IndexError::Newer`]，不调用 `scan`：扫描要遍历全部来源的目录，而这一轮
/// 注定写不进去。库不存在、读不出版本（如已损坏）时照常扫描，由同步本身处理。
fn scan_unless_newer<T>(path: &Path, scan: impl FnOnce() -> T) -> Result<T, IndexError> {
    if path.exists() {
        let _lifetime = INDEX_LIFETIME
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let found = SessionIndex::open_reader(path).and_then(|index| format_version(&index.conn));
        if let Ok(found) = found {
            refuse_newer(found)?;
        }
    }
    Ok(scan())
}

/// 解析用的工作线程最多几个（spec「设计 8」，D92）
const MAX_PARSE_WORKERS: usize = 4;
/// 同时在解析的来源大小之和的上限（字节，spec「设计 8」，D92）
const PARSE_BUDGET_BYTES: u64 = 64 * 1024 * 1024;

/// 一轮同步的解析并发（spec「设计 8」）与批量模式里一批的上限。同步用
/// [`ParseLimits::for_this_machine`]，测试可注入
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParseLimits {
    /// 工作线程数；小于 1 时按 1
    workers: usize,
    /// 同时在解析的来源大小之和不超过它；单个来源超过它时，等别的都解析完再单独解析
    budget: u64,
    /// 批量模式里一批写入的时长；0 就是每个来源写完就提交
    batch_span: Duration,
    /// 批量模式里一批留着的行的正文字节上限，达到就提前提交
    batch_bytes: usize,
}

impl ParseLimits {
    /// 工作线程 `min(可用核数 − 1, 4)`、至少 1；预算 64 MB；一批 500 ms、64 MB
    fn for_this_machine() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        Self {
            workers: cores.saturating_sub(1).clamp(1, MAX_PARSE_WORKERS),
            budget: PARSE_BUDGET_BYTES,
            batch_span: BATCH_SPAN,
            batch_bytes: BATCH_BYTES,
        }
    }
}

/// 解析一个来源：读出消息，产出各范围要写的行（含遮盖）。读取失败返回错误
type ParseFn<'p> = Box<dyn FnOnce() -> Result<SourceRows, String> + Send + 'p>;

/// 协调线程比完指纹后，一个来源的去向
enum Checked<'p> {
    /// 指纹没变：不解析，也不写
    Unchanged,
    /// 来源校验不通过或取指纹失败：保留旧正文与旧指纹，计入跳过
    Skipped,
    /// 指纹变了（或从没收录过）：解析后写入
    Changed(ParseJob<'p>),
}

/// 一个要重新解析的来源
struct ParseJob<'p> {
    /// 写入成功时存下的新指纹
    fingerprint: StoredFingerprint,
    /// 来源大小（字节），计入同时解析的预算
    size: u64,
    /// 文件类来源交给工作线程；SQLite 类来源在协调线程上解析（spec「设计 8」）
    on_worker: bool,
    parse: ParseFn<'p>,
}

/// 比指纹：`(provider_id, source_path, 子来源的 (父会话的 source_path, agent), 库里存的指纹)`
type CheckOne<'a, 'p> =
    dyn FnMut(&str, &str, Option<(&str, &str)>, Option<StoredFingerprint>) -> Checked<'p> + 'a;
/// 写入一个来源的事务体：`(连接, provider_id, source_path, 新指纹, 要写的行)`。事务由
/// [`SourceWriter`] 开；批量模式下同一个来源可能写两次（整批回滚后逐个重写）
type WriteOne<'a> =
    dyn FnMut(&Connection, &str, &str, StoredFingerprint, &SourceRows) -> rusqlite::Result<()> + 'a;

/// 一轮同步里的一个来源。子来源带 `(父会话的 source_path, agent)`
struct RoundSource {
    provider_id: String,
    source_path: String,
    parent: Option<(String, String)>,
}

impl RoundSource {
    fn parent(&self) -> Option<(&str, &str)> {
        self.parent
            .as_ref()
            .map(|(parent_path, agent)| (parent_path.as_str(), agent.as_str()))
    }
}

/// 一轮同步的来源列表：扫描结果里的主来源按原顺序去重，每个主来源后面紧跟它的子来源。
/// 父会话不在扫描结果里的子来源不收。同时返回本轮见到的全部来源（主来源与子来源）
fn round_sources(
    sessions: Vec<SessionMeta>,
    children: Vec<super::children::ChildSource>,
) -> (Vec<RoundSource>, HashSet<(String, String)>) {
    let mut children_of: HashMap<(String, String), Vec<super::children::ChildSource>> =
        HashMap::new();
    for child in children {
        children_of
            .entry((child.provider_id.clone(), child.parent_path.clone()))
            .or_default()
            .push(child);
    }
    let mut seen = HashSet::new();
    let mut sources = Vec::new();
    for session in sessions {
        let Some(source_path) = session.source_path else {
            continue;
        };
        let key = (session.provider_id, source_path);
        if !seen.insert(key.clone()) {
            continue;
        }
        let kids = children_of.remove(&key).unwrap_or_default();
        let (provider_id, source_path) = key;
        sources.push(RoundSource {
            provider_id,
            source_path,
            parent: None,
        });
        for child in kids {
            if seen.insert((child.provider_id.clone(), child.source_path.clone())) {
                sources.push(RoundSource {
                    provider_id: child.provider_id,
                    source_path: child.source_path,
                    parent: Some((child.parent_path, child.agent)),
                });
            }
        }
    }
    (sources, seen)
}

/// [`sync_round`] 的实现，索引槽、路径、开关、扫描结果、子来源、解析并发、比指纹、写库、
/// 来源之间的检查都可替换（测试用）。`check` 收到来源的 `(provider_id, source_path)`，子来源
/// 另带 `(父会话的 source_path, agent)`，还有库里存的指纹；比指纹、解析、写库怎么分工见
/// [`sync_sources`]，批量模式见 [`SourceWriter`]。`check`、`interrupt` 与 `report` 可能在一批
/// 写到一半、索引槽正锁着时被调用，不能再去取索引槽。
/// `report` 收到进度，总数含子来源。
#[allow(clippy::too_many_arguments)]
fn sync_round_in<'p>(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    is_enabled: &dyn Fn() -> bool,
    scan: super::SessionScan,
    children: super::children::ChildDiscovery,
    limits: ParseLimits,
    check: &mut CheckOne<'_, 'p>,
    write: &mut WriteOne<'_>,
    interrupt: &mut dyn FnMut() -> Option<Interrupt>,
    report: &dyn Fn(IndexStatus),
) -> Result<SyncReport, IndexError> {
    // 扫描不完整的来源：全部来源减去本轮完整的；`scan` 下面会被部分消耗，先算好
    let mut incomplete_providers: Vec<&'static str> = super::scanned_providers()
        .filter(|provider| !scan.complete_providers.contains(*provider))
        .collect();
    incomplete_providers.sort_unstable();
    incomplete_providers.dedup();
    let (sources, seen) = round_sources(scan.sessions, children.sources);
    let total = sources.len();
    let mut status = IndexStatus {
        running: true,
        processed: 0,
        total,
    };
    report(status);

    let bulk = match with_index_access(slot, path, is_enabled, APP_ACCESS, |index| {
        index.enter_bulk_mode()
    }) {
        Ok(bulk) => bulk,
        // 格式版本更高的库不读不写：这一轮什么也做不了，别再逐个解析会话
        Err(error @ IndexError::Newer { .. }) => {
            log::warn!("会话正文索引不可用，本轮不同步: {error}");
            status.running = false;
            report(status);
            return Err(error);
        }
        Err(IndexError::Disabled) => false,
        Err(error) => {
            log::warn!("判断会话正文索引是否处于批量建库失败，本轮按平时的方式写: {error}");
            false
        }
    };
    // 对齐到这一轮的模式；上一轮崩溃后留下的参数也在这里回到正轨
    let merge = if bulk { BULK_MERGE } else { DEFAULT_MERGE };
    if let Err(e) = with_index_in(slot, path, is_enabled, |index| {
        index.align_merge_settings(merge)
    }) {
        log::warn!("设置会话正文索引的合并参数失败: {e}");
    }
    let (removed, fingerprints) = match with_index_in(slot, path, is_enabled, |index| {
        let removed = index.retain_sources(
            &seen,
            &scan.complete_providers,
            &children.incomplete_parents,
        )?;
        let fingerprints = index.load_fingerprints()?;
        Ok((removed, fingerprints))
    }) {
        Ok((removed, fingerprints)) => (removed, Some(fingerprints)),
        Err(e) => {
            log::warn!("清理或预加载会话正文索引失败: {e}");
            (0, None)
        }
    };

    let mut writer = SourceWriter {
        slot,
        path,
        is_enabled,
        write,
        fingerprints,
        batch_span: bulk.then_some(limits.batch_span),
        batch_bytes: limits.batch_bytes,
        batch: None,
        rebuilt: 0,
        lost: 0,
    };
    let (end, tally) = sync_sources(
        &sources,
        limits,
        is_enabled,
        check,
        &mut writer,
        interrupt,
        &mut |processed| {
            if processed % PROGRESS_EVERY == 0 {
                report(IndexStatus {
                    running: true,
                    processed,
                    total,
                });
            }
        },
    );
    let Tally {
        changed,
        skipped,
        processed,
    } = tally;
    status.processed = processed;

    // 中途停下时尽快结束并释放租约：不整理，也不记同步完成时间与跳过数
    if end == SyncEnd::Completed {
        let synced_at = super::ownership::now_ms();
        let skipped_sources = i64::try_from(skipped).unwrap_or(i64::MAX);
        if let Err(e) = with_index_in(slot, path, is_enabled, |index| {
            index.idempotent_write(|conn| {
                for (key, value) in [
                    (schema::CONTENT_SYNCED_AT, synced_at),
                    (schema::CONTENT_SKIPPED_SOURCES, skipped_sources),
                ] {
                    conn.execute(
                        "INSERT INTO index_state (key, value) VALUES (?1, ?2)
                         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                        params![key, value],
                    )?;
                }
                delete_incomplete_provider_keys(conn)?;
                for provider in &incomplete_providers {
                    conn.execute(
                        "INSERT INTO index_state (key, value) VALUES (?1, 1)
                         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                        [format!("{}{provider}", schema::CONTENT_INCOMPLETE_PROVIDER)],
                    )?;
                }
                Ok(())
            })
        }) {
            log::warn!("记录会话正文同步完成时间失败: {e}");
        }
        if bulk || changed > 0 || removed > 0 {
            if let Err(e) = with_index_in(slot, path, is_enabled, |index| {
                if bulk {
                    index.leave_bulk_mode()
                } else {
                    index.checkpoint()
                }
            }) {
                log::warn!("整理会话正文索引失败: {e}");
            }
        }
    } else if bulk {
        // 标记留着，下一轮接着做；其间零星的写入用平时的合并参数。开关刚被关掉时也要改回，
        // 所以不看开关
        if let Err(e) = with_open_index(
            slot,
            path,
            APP_ACCESS,
            || Ok(()),
            |index| index.align_merge_settings(DEFAULT_MERGE),
        ) {
            log::warn!("恢复会话正文索引的合并参数失败: {e}");
        }
    }

    status.running = false;
    report(status);
    Ok(SyncReport {
        end,
        changed,
        processed: status.processed,
        total,
        skipped,
    })
}

/// 一轮里各来源的计数
#[derive(Debug, Default)]
struct Tally {
    changed: usize,
    skipped: usize,
    processed: usize,
}

impl Tally {
    /// 记下一个处理完的来源，并把已处理数交给 `on_processed`。已重建的来源要等事务提交成功
    /// 才算数，由 [`SourceWriter`] 计，结束时用 [`Self::settle`] 合进来
    fn add(&mut self, outcome: SourceSync, on_processed: &mut dyn FnMut(usize)) {
        match outcome {
            SourceSync::Unchanged | SourceSync::Rebuilt => {}
            SourceSync::Skipped => self.skipped += 1,
        }
        self.processed += 1;
        on_processed(self.processed);
    }

    /// 全部写入都有了结果：提交成功的算已重建，没能提交的算跳过
    fn settle(&mut self, writer: &SourceWriter<'_, '_>) {
        self.changed += writer.rebuilt;
        self.skipped += writer.lost;
    }
}

/// 写进当前这一批的一个来源。行留到这一批提交，整批回滚后要用它重写
struct BatchedSource<'a> {
    source: &'a RoundSource,
    fingerprint: StoredFingerprint,
    rows: SourceRows,
}

/// 批量模式里打开着的一批：一个写事务，期间一直拿着索引槽，本进程共用写连接的其他操作
/// （元数据快照、删除会话、清空正文）因此等它提交，落不进这个事务里
struct Batch<'a> {
    held: HeldIndex<'a>,
    /// 开始写第一个来源的时间
    started: Instant,
    /// 已写入、等着提交的来源，按写入顺序
    sources: Vec<BatchedSource<'a>>,
    /// `sources` 里留着的行的正文字节数
    bytes: usize,
}

impl Drop for Batch<'_> {
    /// 没有提交（或提交失败）就结束的批整个回滚，别让常驻连接停在打开的事务里；panic 时也走这里
    fn drop(&mut self) {
        let conn = &self.held.index().conn;
        if conn.is_autocommit() {
            return;
        }
        if let Err(error) = conn.execute_batch("ROLLBACK") {
            log::warn!("回滚会话正文索引的一批写入失败: {error}");
        }
        self.held.discard_if_stuck();
    }
}

/// 一轮同步的写库一侧（协调线程）。平时一个来源一个事务；批量模式（`batch_span` 有值）按批
/// 提交（性能 spec「设计 2」，D101）：
///
/// - 一批从第一个来源开始写算起满 `batch_span` 就提交：通常在当前来源写完时，写完后要等解析、
///   或后面都是没变化的来源时，到点也提交，不让别的写入方跟着等。留着的行达到 `batch_bytes`
///   时不等时长，提前提交
/// - 批内不设保存点：FTS5 每遇到一个新保存点就落一个段，等于没有按批。有来源写入失败时整批
///   回滚，再逐个重写，见 [`Self::rewrite_one_by_one`]
/// - BUSY 只会出现在批开头的 `BEGIN IMMEDIATE`，此时还没写任何东西，按 [`retry_busy`] 重试
struct SourceWriter<'a, 'w> {
    slot: &'a Mutex<Option<SessionIndex>>,
    path: &'a Path,
    is_enabled: &'a dyn Fn() -> bool,
    write: &'a mut WriteOne<'w>,
    /// 本轮同步开始时一次性预加载的 `indexed_sources` 指纹表；命中时 O(1) 内存查找，
    /// 避免空刷新对每个来源逐个拿锁查询 SQLite
    fingerprints: Option<HashMap<(String, String), StoredFingerprint>>,
    /// 批量模式下一批的时长；平时为 `None`
    batch_span: Option<Duration>,
    /// 批量模式下一批留着的行的正文字节上限
    batch_bytes: usize,
    /// 打开着的批；只在批量模式里有
    batch: Option<Batch<'a>>,
    /// 事务已提交的来源数
    rebuilt: usize,
    /// 交给了某一批、最后没能提交的来源数：整批没提交成，或逐个重写时仍失败
    lost: usize,
}

impl<'a> SourceWriter<'a, '_> {
    /// 库里存的指纹；优先查本轮预加载的内存表，不可用时回退走连接查询
    fn stored_fingerprint(&mut self, source: &RoundSource) -> Option<StoredFingerprint> {
        let (provider_id, source_path) = (&source.provider_id, &source.source_path);
        if let Some(map) = &self.fingerprints {
            return map
                .get(&(provider_id.clone(), source_path.clone()))
                .copied();
        }
        match &mut self.batch {
            Some(batch) => batch
                .held
                .index()
                .stored_fingerprint(provider_id, source_path)
                .ok(),
            None => with_index_in(self.slot, self.path, self.is_enabled, |index| {
                index.stored_fingerprint(provider_id, source_path)
            })
            .ok(),
        }
        .flatten()
    }

    /// 写入一个来源。批量模式下返回 `Ok` 只表示它已归某一批管，写没写成最后计在 `rebuilt` 或
    /// `lost` 里
    fn write(
        &mut self,
        source: &'a RoundSource,
        fingerprint: StoredFingerprint,
        rows: SourceRows,
    ) -> Result<(), String> {
        if self.batch_span.is_none() {
            self.write_alone(source, fingerprint, &rows)?;
            self.rebuilt += 1;
            return Ok(());
        }
        if self.batch.is_none() {
            self.begin().map_err(|error| error.to_string())?;
        }
        let batch = self.batch.as_mut().expect("a batch is open");
        let conn = &batch.held.index().conn;
        let result = (self.write)(
            conn,
            &source.provider_id,
            &source.source_path,
            fingerprint,
            &rows,
        );
        // 有些错误（磁盘满、IO 错误等）会让 SQLite 自己结束整个事务
        let ended = conn.is_autocommit();
        if let Err(error) = &result {
            if ended || is_corruption(error) {
                self.abandon(error);
                return Err(error.to_string());
            }
        }
        batch.bytes = batch.bytes.saturating_add(rows.text_bytes());
        batch.sources.push(BatchedSource {
            source,
            fingerprint,
            rows,
        });
        match result {
            Err(error) => self.rewrite_one_by_one(&error),
            Ok(()) if batch.bytes >= self.batch_bytes => self.commit_and_hand_off(),
            Ok(()) => self.commit_if_due(),
        }
        Ok(())
    }

    /// 用单独一个事务写入一个来源，索引槽只在这期间拿着
    fn write_alone(
        &mut self,
        source: &RoundSource,
        fingerprint: StoredFingerprint,
        rows: &SourceRows,
    ) -> Result<(), String> {
        with_index_in(self.slot, self.path, self.is_enabled, |index| {
            index.idempotent_write(|conn| {
                (self.write)(
                    conn,
                    &source.provider_id,
                    &source.source_path,
                    fingerprint,
                    rows,
                )
            })
        })
    }

    /// 打开着的批里有来源写入失败（最后一个）：整批回滚，再按原顺序逐个重写，每个来源一个
    /// 事务。仍失败的计入跳过，所以一个来源失败不连累同一批的其他来源
    fn rewrite_one_by_one(&mut self, error: &rusqlite::Error) {
        let Some(mut batch) = self.batch.take() else {
            return;
        };
        let sources = std::mem::take(&mut batch.sources);
        log::warn!(
            "会话正文索引的一批写入失败，回滚后逐个重写其中 {} 个来源: {error}",
            sources.len()
        );
        drop(batch);
        for BatchedSource {
            source,
            fingerprint,
            rows,
        } in sources
        {
            std::thread::sleep(BATCH_HANDOFF);
            match self.write_alone(source, fingerprint, &rows) {
                Ok(()) => self.rebuilt += 1,
                Err(error) => {
                    log::warn!("写入会话正文索引失败: {error}");
                    self.lost += 1;
                }
            }
        }
    }

    /// 开始一批：拿住索引槽，开写事务
    fn begin(&mut self) -> Result<(), IndexError> {
        let hold = || {
            hold_index(self.slot, self.path, APP_ACCESS, || {
                if (self.is_enabled)() {
                    Ok(())
                } else {
                    Err(IndexError::Disabled)
                }
            })
        };
        let mut held = hold()?;
        if held.exclusive.is_some() {
            // 刚打开写连接，生命周期锁是独占的；换成共享的再拿一整批，不挡住搜索
            drop(held);
            held = hold()?;
        }
        let begun = retry_busy(|| held.index().conn.execute_batch("BEGIN IMMEDIATE"));
        self.batch = Some(Batch {
            held,
            started: Instant::now(),
            sources: Vec::new(),
            bytes: 0,
        });
        if let Err(error) = begun {
            self.abandon(&error);
            return Err(error.into());
        }
        Ok(())
    }

    /// 离这一批该提交还有多久；没有打开着的批时为 `None`
    fn time_left(&self) -> Option<Duration> {
        let (batch, span) = (self.batch.as_ref()?, self.batch_span?);
        Some(span.saturating_sub(batch.started.elapsed()))
    }

    /// 这一批满了时长就提交
    fn commit_if_due(&mut self) {
        if self.time_left().is_some_and(|left| left.is_zero()) {
            self.commit_and_hand_off();
        }
    }

    /// 提交打开着的批，并让一让等着索引槽的线程：锁不保证公平，紧接着开下一批的话它们可能
    /// 一直抢不到
    fn commit_and_hand_off(&mut self) {
        self.commit();
        std::thread::sleep(BATCH_HANDOFF);
    }

    /// 提交打开着的批；没有就什么也不做
    fn commit(&mut self) {
        let Some(batch) = self.batch.as_mut() else {
            return;
        };
        match batch.held.index().conn.execute_batch("COMMIT") {
            Ok(()) => {
                self.rebuilt += batch.sources.len();
                self.batch = None;
            }
            Err(error) => self.abandon(&error),
        }
    }

    /// 放弃打开着的批：整批回滚，已写入的来源指纹没有更新，计入跳过，下一轮重试。
    /// 库损坏时接着修复
    fn abandon(&mut self, error: &rusqlite::Error) {
        let Some(mut batch) = self.batch.take() else {
            return;
        };
        let lost = batch.sources.len();
        if lost > 0 {
            log::warn!("会话正文索引的一批写入失败，其中 {lost} 个来源留到下一轮: {error}");
        }
        self.lost += lost;
        let generation = Arc::clone(&batch.held.index().generation);
        drop(batch);
        if is_corruption(error) {
            discard_corrupt_index(self.slot, self.path, Some(generation), APP_ACCESS);
        }
    }
}

/// 派发出去（或在协调线程上解析过）、还没写库的来源
struct Dispatched {
    /// 在本轮来源列表里的下标
    source: usize,
    fingerprint: StoredFingerprint,
}

/// 工作线程交回的结果：`None` 表示这一轮已经停下，没有解析
type ParseDone = (usize, Option<Result<SourceRows, String>>);

/// 协调线程记的解析状态
#[derive(Default)]
struct Parsing {
    /// 正在工作线程上解析的来源及其大小
    running: HashMap<usize, u64>,
    /// `running` 的大小之和
    bytes: u64,
    /// 解析完、还没写库的结果
    parsed: HashMap<usize, Result<SourceRows, String>>,
}

impl Parsing {
    /// 现在能不能再交给工作线程一个 `size` 字节的来源：有空闲的工作线程，并且没有在解析的，
    /// 或加上它不超过预算。超过预算的单个来源因此只在别的都解析完时单独解析
    fn fits(&self, size: u64, workers: usize, budget: u64) -> bool {
        self.running.len() < workers
            && (self.running.is_empty() || self.bytes.saturating_add(size) <= budget)
    }

    fn start(&mut self, source: usize, size: u64) {
        self.running.insert(source, size);
        self.bytes = self.bytes.saturating_add(size);
    }

    fn finish(&mut self, (source, result): ParseDone) {
        if let Some(size) = self.running.remove(&source) {
            self.bytes = self.bytes.saturating_sub(size);
        }
        let result = result.unwrap_or_else(|| Err("会话正文同步已停下，未解析".into()));
        self.parsed.insert(source, result);
    }

    /// 工作线程都已退出：还在解析的来源按解析失败处理
    fn abandon(&mut self) {
        for (source, _) in std::mem::take(&mut self.running) {
            self.parsed
                .insert(source, Err("会话正文解析线程意外退出".into()));
        }
        self.bytes = 0;
    }
}

/// 跑一个来源的解析。panic 按这个来源解析失败处理（计入跳过），不影响其他来源
fn run_parse(parse: ParseFn<'_>) -> Result<SourceRows, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(parse)).unwrap_or_else(|payload| {
        let reason = payload
            .downcast_ref::<&str>()
            .map(|reason| (*reason).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_default();
        Err(format!("解析会话时 panic: {reason}"))
    })
}

/// 工作线程：逐个接下解析任务，交回结果。这一轮已停下（`stopped`）时不再开始新的解析
fn parse_worker(
    jobs: &Mutex<mpsc::Receiver<(usize, ParseFn<'_>)>>,
    done: &mpsc::Sender<ParseDone>,
    stopped: &AtomicBool,
) {
    loop {
        let job = jobs.lock_recover().recv();
        let Ok((source, parse)) = job else {
            return;
        };
        let result = (!stopped.load(Ordering::SeqCst)).then(|| run_parse(parse));
        if done.send((source, result)).is_err() {
            return;
        }
    }
}

/// 逐个来源比指纹、解析、写库（spec「设计 8」）。
///
/// 协调线程（当前线程）按来源顺序比指纹。指纹变了的文件类来源交给 `limits.workers` 个工作线程
/// 解析，SQLite 类来源在协调线程上解析；写库都在协调线程上，按派发顺序经 `writer` 写入，
/// 停下时（无论为什么）先提交它打开着的批。
/// 同时在解析的来源大小之和不超过 `limits.budget`，超过预算的单个来源等别的都解析完再单独解析；
/// 派发出去、还没写库的来源不超过工作线程数的 2 倍。
///
/// 比每个来源的指纹之前、把等预算的来源交出去之前、每次写库之前检查开关与 `interrupt`：要停时
/// 不再派发，已解析未写库的结果丢弃（指纹没更新，下一轮重来），已写入的保留；正在解析的来源
/// 解析完才返回，结果同样丢弃。解析失败或 panic 的来源计入跳过。
fn sync_sources<'a, 'p>(
    sources: &'a [RoundSource],
    limits: ParseLimits,
    is_enabled: &dyn Fn() -> bool,
    check: &mut CheckOne<'_, 'p>,
    writer: &mut SourceWriter<'a, '_>,
    interrupt: &mut dyn FnMut() -> Option<Interrupt>,
    on_processed: &mut dyn FnMut(usize),
) -> (SyncEnd, Tally) {
    let workers = limits.workers.max(1);
    let max_pending = workers * 2;
    let mut tally = Tally::default();
    let mut halt = || {
        if !is_enabled() {
            return Some(SyncEnd::Disabled);
        }
        match interrupt()? {
            Interrupt::Yield => {
                log::info!("CC Switch 正在运行，会话正文同步让出写入");
                Some(SyncEnd::Yielded)
            }
            Interrupt::Deadline => Some(SyncEnd::TimedOut),
        }
    };
    let stopped = AtomicBool::new(false);
    let end = std::thread::scope(|scope| {
        // 0 容量：交出去时已有工作线程接手，任务不在队列里积压；
        // 直到真的遇到需要解析的文件来源时才懒启动工作线程，空刷新零线程开销
        let (jobs, job_rx) = mpsc::sync_channel::<(usize, ParseFn<'p>)>(0);
        let mut job_rx = Some(Arc::new(Mutex::new(job_rx)));
        let (done_tx, done) = mpsc::channel::<ParseDone>();
        let mut done_tx = Some(done_tx);

        let mut next = 0;
        // 比过指纹、在等预算或空闲工作线程的来源
        let mut waiting: Option<(usize, ParseJob<'p>)> = None;
        let mut pending: VecDeque<Dispatched> = VecDeque::new();
        let mut parsing = Parsing::default();
        let end = 'round: loop {
            // 派发：按来源顺序比指纹，能交给工作线程就交
            while pending.len() < max_pending {
                writer.commit_if_due();
                let (source, job, just_checked) = match waiting.take() {
                    Some((source, job)) => (source, job, false),
                    None => {
                        let Some(round_source) = sources.get(next) else {
                            break;
                        };
                        if let Some(end) = halt() {
                            break 'round end;
                        }
                        let source = next;
                        next += 1;
                        match check(
                            &round_source.provider_id,
                            &round_source.source_path,
                            round_source.parent(),
                            writer.stored_fingerprint(round_source),
                        ) {
                            Checked::Unchanged => {
                                tally.add(SourceSync::Unchanged, on_processed);
                                continue;
                            }
                            Checked::Skipped => {
                                tally.add(SourceSync::Skipped, on_processed);
                                continue;
                            }
                            Checked::Changed(job) => (source, job, true),
                        }
                    }
                };
                if !job.on_worker {
                    parsing.parsed.insert(source, run_parse(job.parse));
                    pending.push_back(Dispatched {
                        source,
                        fingerprint: job.fingerprint,
                    });
                    continue;
                }
                if !parsing.fits(job.size, workers, limits.budget) {
                    waiting = Some((source, job));
                    break;
                }
                if !just_checked {
                    if let Some(end) = halt() {
                        break 'round end;
                    }
                }
                if let (Some(rx), Some(tx)) = (job_rx.take(), done_tx.take()) {
                    for _ in 0..workers {
                        let rx = Arc::clone(&rx);
                        let tx = tx.clone();
                        let stopped = &stopped;
                        scope.spawn(move || parse_worker(&rx, &tx, stopped));
                    }
                }
                let ParseJob {
                    fingerprint,
                    size,
                    parse,
                    ..
                } = job;
                match jobs.send((source, parse)) {
                    Ok(()) => parsing.start(source, size),
                    Err(_) => {
                        parsing
                            .parsed
                            .insert(source, Err("没有可用的会话正文解析线程".into()));
                    }
                }
                pending.push_back(Dispatched {
                    source,
                    fingerprint,
                });
            }

            // 写库：按派发顺序，队首解析完就写
            let Some(front) = pending.front().map(|dispatched| dispatched.source) else {
                // 没有待写的来源时派发只会因为来源都比完了而停下
                break SyncEnd::Completed;
            };
            let mut received = false;
            while let Ok(result) = done.try_recv() {
                parsing.finish(result);
                received = true;
            }
            if !parsing.parsed.contains_key(&front) {
                // 队首还在解析：收到了别的结果就回去看能不能多派发，否则等任意一个结果回来
                // （有打开着的批时最多等到它该提交）
                if !received {
                    let result = match writer.time_left() {
                        Some(left) => done.recv_timeout(left),
                        None => done.recv().map_err(Into::into),
                    };
                    match result {
                        Ok(result) => parsing.finish(result),
                        Err(mpsc::RecvTimeoutError::Timeout) => writer.commit_if_due(),
                        Err(mpsc::RecvTimeoutError::Disconnected) => parsing.abandon(),
                    }
                }
                continue;
            }
            if let Some(end) = halt() {
                break 'round end;
            }
            let Dispatched {
                source,
                fingerprint,
            } = pending.pop_front().expect("pending has a front");
            let result = parsing
                .parsed
                .remove(&source)
                .expect("the front source is parsed");
            let outcome = write_parsed(result, |rows| {
                writer.write(&sources[source], fingerprint, rows)
            });
            tally.add(outcome, on_processed);
        };
        // 停下时还没开始的解析不再开始；已解析未写库的结果随 `parsing` 丢弃
        stopped.store(true, Ordering::SeqCst);
        // 在等工作线程退出之前提交，别让别的写入方多等
        writer.commit();
        end
    });
    tally.settle(writer);
    (end, tally)
}

/// 比指纹（协调线程）：指纹没变报 [`Checked::Unchanged`]；来源校验不通过或取指纹失败报
/// [`Checked::Skipped`]；变了（或从没收录过）就给出解析它的任务。`parent` 是子来源的
/// `(父会话的 source_path, agent)`：子来源只产出正文行，写进 `agent_*`；`stored` 是库里存的指纹
fn check_source(
    provider_id: &str,
    source_path: &str,
    parent: Option<(&str, &str)>,
    stored: Option<StoredFingerprint>,
    revisions: &mut super::search_revision::SqliteRevisions,
) -> Checked<'static> {
    let source = match content::validate_source(provider_id, source_path) {
        Ok(source) => source,
        Err(e) => {
            log::warn!("会话正文索引源校验不通过，跳过: {e}");
            return Checked::Skipped;
        }
    };
    let on_worker = !matches!(source.location, content::SourceLocation::Sqlite { .. });
    let fingerprint = if on_worker {
        cache::source_fingerprint(&source)
            .map(StoredFingerprint::from)
            .map_err(|e| e.to_string())
    } else {
        revisions.fingerprint(&source)
    };
    let fingerprint = match fingerprint {
        Ok(fingerprint) => fingerprint,
        Err(e) => {
            log::warn!("读取会话正文索引源指纹失败，跳过: {e}");
            return Checked::Skipped;
        }
    };
    if stored == Some(fingerprint) {
        return Checked::Unchanged;
    }
    let parent = parent.map(|(parent_path, agent)| (parent_path.to_string(), agent.to_string()));
    Checked::Changed(ParseJob {
        fingerprint,
        size: u64::try_from(fingerprint.len).unwrap_or(0),
        on_worker,
        parse: Box::new(move || {
            let messages = super::load_messages(&source.provider_id, &source.load_path())?;
            Ok(match parent {
                Some((parent_path, agent)) => SourceRows::child(parent_path, agent, &messages),
                None => SourceRows::main_with_source(&messages, &source),
            })
        }),
    })
}

/// 写库（协调线程）：解析成功就交给 `replace` 写入。解析（读取）失败或写入失败都报
/// [`SourceSync::Skipped`]，旧正文与旧指纹保留，下一轮照常重试
fn write_parsed(
    parsed: Result<SourceRows, String>,
    replace: impl FnOnce(SourceRows) -> Result<(), String>,
) -> SourceSync {
    // 读取失败可能只是暂时的：保留旧索引和指纹，让下次同步重试。
    let rows = match parsed {
        Ok(rows) => rows,
        Err(e) => {
            log::warn!("读取会话正文索引源失败: {e}");
            return SourceSync::Skipped;
        }
    };
    match replace(rows) {
        Ok(()) => SourceSync::Rebuilt,
        Err(e) => {
            log::warn!("写入会话正文索引失败: {e}");
            SourceSync::Skipped
        }
    }
}

/// 单个主来源一步走完比指纹、读取、产出行（[`SourceRows::main`]）、写库（测试用）；
/// 读取与写库的结果按同步用的 [`write_parsed`] 处理
#[cfg(test)]
fn index_changed_source(
    stored: Option<StoredFingerprint>,
    fingerprint: StoredFingerprint,
    load: impl FnOnce() -> Result<Vec<SessionMessage>, String>,
    replace: impl FnOnce(&SourceRows) -> Result<(), String>,
) -> SourceSync {
    if stored == Some(fingerprint) {
        return SourceSync::Unchanged;
    }
    write_parsed(load().map(|messages| SourceRows::main(&messages)), |rows| {
        replace(&rows)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_manager::model::EventKind;
    use std::fmt::Write as _;

    mod cancellation;
    mod scopes;
    mod words;

    fn fp(len: i64) -> StoredFingerprint {
        StoredFingerprint {
            modified_ns: Some(1),
            len,
        }
    }

    fn row(index: usize, text: impl Into<String>) -> MessageRow {
        MessageRow {
            index,
            role: "user",
            text: text.into(),
        }
    }

    /// 已删除的命中行数上限（`MAX_HIT_ROWS`）原来的值；测试数据要超过它才能覆盖旧问题
    const OLD_HIT_ROW_CAP: usize = 20_000;

    fn rows(texts: &[&str]) -> Vec<MessageRow> {
        texts
            .iter()
            .enumerate()
            .map(|(i, text)| row(i, *text))
            .collect()
    }

    fn sync_source(
        index: &mut SessionIndex,
        fingerprint: StoredFingerprint,
        load: impl FnOnce() -> Result<Vec<SessionMessage>, String>,
    ) -> SourceSync {
        let stored = index.stored_fingerprint("codex", "/a.jsonl").unwrap();
        index_changed_source(stored, fingerprint, load, |rows| {
            index
                .write_source("codex", "/a.jsonl", fingerprint, rows)
                .map_err(|e| e.to_string())
        })
    }

    /// 换实现之前的 `short_grams`，只用来对比词项集合
    fn reference_short_grams(normalized: &str) -> String {
        let mut terms = HashSet::new();
        let mut previous = None;
        for c in normalized.chars() {
            terms.insert((c, None));
            if let Some(p) = previous {
                terms.insert((p, Some(c)));
            }
            previous = Some(c);
        }
        let mut encoded = String::new();
        for (a, b) in terms {
            match b {
                Some(b) => {
                    write!(encoded, "b{:x}z{:x} ", a as u32, b as u32).unwrap();
                }
                None => {
                    write!(encoded, "u{:x} ", a as u32).unwrap();
                }
            }
        }
        encoded
    }

    #[test]
    fn short_grams_keep_the_same_term_set() {
        fn sorted(encoded: &str) -> Vec<&str> {
            let mut terms: Vec<_> = encoded.split_terminator(' ').collect();
            terms.sort_unstable();
            terms
        }

        for sample in [
            "cargo test --lib session_manager",
            "首次建库时短词项生成太慢",
            "done 🎉👍🏽 𠮷野家 \u{10ffff}",
            " \t\r\n.,;:!?\"'()[]{}<>，。：　\0\0",
            "aaaaaaaa哈哈哈哈",
            "a",
            "",
        ] {
            // 不经集合比较：新实现多出重复词项也要失败
            assert_eq!(
                sorted(&short_grams(sample, ShortTerms::All)),
                sorted(&reference_short_grams(sample)),
                "{sample:?}"
            );
        }
    }

    #[test]
    fn sqlite_sync_only_rebuilds_the_changed_session() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        for (provider, table) in [
            ("opencode", "part"),
            ("hermes", "messages"),
            ("mcode", "local_runtime_messages"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("sessions.db");
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(&format!(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE {table}(session_id TEXT, content TEXT, timestamp INTEGER);"
            ))
            .unwrap();
            for i in 0..50 {
                conn.execute(
                    &format!("INSERT INTO {table} VALUES (?1, 'original', NULL)"),
                    [i.to_string()],
                )
                .unwrap();
            }
            let mut index = SessionIndex::open_in_memory().unwrap();
            for (pass, expected) in [50, 0, 1, 0].into_iter().enumerate() {
                if pass == 2 {
                    // The source DB/WAL fingerprint changes for all 50 sessions,
                    // but only one session changed; no activity timestamp changes.
                    conn.execute(
                        &format!("UPDATE {table} SET content='edited' WHERE session_id='7'"),
                        [],
                    )
                    .unwrap();
                }
                let mut revisions = super::super::search_revision::SqliteRevisions::default();
                let mut loads = 0;
                let mut changed = 0;
                for i in 0..50 {
                    let id = i.to_string();
                    let source = content::ValidatedSource {
                        provider_id: provider.into(),
                        raw: id.clone(),
                        location: content::SourceLocation::Sqlite {
                            db: db.clone(),
                            session_id: id.clone(),
                        },
                    };
                    let fingerprint = revisions.fingerprint(&source).unwrap();
                    let stored = index.stored_fingerprint(provider, &id).unwrap();
                    changed += usize::from(
                        index_changed_source(
                            stored,
                            fingerprint,
                            || {
                                loads += 1;
                                let body: String = conn
                                    .query_row(
                                        &format!("SELECT content FROM {table} WHERE session_id=?1"),
                                        [&id],
                                        |row| row.get(0),
                                    )
                                    .unwrap();
                                Ok(vec![SessionMessage::from_blocks(
                                    "user",
                                    None,
                                    vec![SessionBlock::text(body)],
                                )])
                            },
                            |rows| {
                                index
                                    .write_source(provider, &id, fingerprint, rows)
                                    .map_err(|e| e.to_string())
                            },
                        ) == SourceSync::Rebuilt,
                    );
                }
                assert_eq!(
                    (loads, changed),
                    (expected, expected),
                    "{provider} pass {pass}"
                );
                assert_eq!(
                    revisions.opened_databases(),
                    usize::from(pass == 0 || pass == 2),
                    "unchanged databases must not be opened or rehashed"
                );
            }
            assert_eq!(index.search("edited", None, 10).unwrap().len(), 1);
        }
    }

    fn retain_scanned_claude(index: &mut SessionIndex, root: &Path) -> (usize, bool) {
        let mut status = super::super::providers::utils::ScanStatus::default();
        let sessions = super::super::providers::claude::scan_sessions_in_root(root, &mut status);
        let count = sessions.len();
        let seen = sessions
            .into_iter()
            .filter_map(|session| Some((session.provider_id, session.source_path?)))
            .collect();
        let complete = if status.incomplete {
            HashSet::new()
        } else {
            HashSet::from(["claude".into()])
        };
        index
            .retain_sources(&seen, &complete, &HashSet::new())
            .unwrap();
        (count, !status.incomplete)
    }

    #[test]
    #[cfg(unix)]
    fn unreadable_session_directory_preserves_index_until_successful_scan() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("projects");
        std::fs::create_dir(&root).unwrap();
        let path = root.join("session.jsonl");
        std::fs::write(&path, r#"{"sessionId":"session","type":"user","message":{"role":"user","content":"recovered body"}}"#).unwrap();
        let source = path.to_string_lossy().into_owned();
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source("claude", &source, fp(1), &rows(&["cached body"]))
            .unwrap();

        let permissions = std::fs::metadata(&root).unwrap().permissions();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o0)).unwrap();
        let read_error = std::fs::read_dir(&root).err();
        // Both the list refresh and the background sync encounter the outage.
        let list = super::super::providers::claude::scan_sessions_in_root(
            &root,
            &mut super::super::providers::utils::ScanStatus::default(),
        );
        let failed_scan = retain_scanned_claude(&mut index, &root);
        std::fs::set_permissions(&root, permissions).unwrap();
        assert!(
            read_error.is_some(),
            "regression requires an unprivileged test process"
        );
        assert!(list.is_empty());
        assert_eq!(failed_scan, (0, false));
        assert_eq!(index.search("cached body", None, 10).unwrap().len(), 1);
        assert_eq!(
            index.stored_fingerprint("claude", &source).unwrap(),
            Some(fp(1))
        );
        assert!(path.exists(), "raw session files must never be removed");

        // A fresh scan recovers normally, without losing the old fingerprint first.
        assert_eq!(retain_scanned_claude(&mut index, &root), (1, true));
        let stored = index.stored_fingerprint("claude", &source).unwrap();
        assert_eq!(
            index_changed_source(
                stored,
                fp(1),
                || panic!("unchanged source must not be reparsed"),
                |_| panic!("unchanged source must not be rewritten")
            ),
            SourceSync::Unchanged
        );
        assert_eq!(
            index_changed_source(
                stored,
                fp(2),
                || super::super::providers::claude::load_messages(&path),
                |rows| index
                    .write_source("claude", &source, fp(2), rows)
                    .map_err(|error| error.to_string())
            ),
            SourceSync::Rebuilt
        );
        assert_eq!(index.search("recovered body", None, 10).unwrap().len(), 1);

        // A real external deletion, including deletion of the final session, still prunes.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(retain_scanned_claude(&mut index, &root), (0, true));
        assert!(index.search("body", None, 10).unwrap().is_empty());
        assert_eq!(index.stored_fingerprint("claude", &source).unwrap(), None);
    }

    #[test]
    fn incomplete_provider_does_not_block_successful_empty_provider_cleanup() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source(
                "claude",
                "/unreadable.jsonl",
                fp(1),
                &rows(&["keep this body"]),
            )
            .unwrap();
        index
            .replace_source("claude", "/visible.jsonl", fp(2), &rows(&["visible body"]))
            .unwrap();
        index
            .replace_source("codex", "/deleted.jsonl", fp(3), &rows(&["deleted body"]))
            .unwrap();
        let seen = HashSet::from([("claude".into(), "/visible.jsonl".into())]);
        index
            .retain_sources(&seen, &HashSet::from(["codex".into()]), &HashSet::new())
            .unwrap();
        assert_eq!(index.search("body", None, 10).unwrap().len(), 2);
        assert_eq!(
            index
                .stored_fingerprint("claude", "/unreadable.jsonl")
                .unwrap(),
            Some(fp(1))
        );
        assert_eq!(
            index.stored_fingerprint("codex", "/deleted.jsonl").unwrap(),
            None
        );
        index
            .retain_sources(
                &seen,
                &HashSet::from(["claude".into(), "codex".into()]),
                &HashSet::new(),
            )
            .unwrap();
        assert_eq!(index.search("body", None, 10).unwrap().len(), 1);
        assert_eq!(
            index
                .stored_fingerprint("claude", "/unreadable.jsonl")
                .unwrap(),
            None
        );
    }

    #[test]
    fn invalid_directory_is_not_a_successful_empty_scan() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("projects");
        std::fs::write(&root, "not a directory").unwrap();
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source("claude", "/old.jsonl", fp(1), &rows(&["cached body"]))
            .unwrap();
        assert_eq!(retain_scanned_claude(&mut index, &root), (0, false));
        assert_eq!(
            index.stored_fingerprint("claude", "/old.jsonl").unwrap(),
            Some(fp(1))
        );
        std::fs::remove_file(&root).unwrap();
        assert_eq!(retain_scanned_claude(&mut index, &root), (0, true));
        assert_eq!(
            index.stored_fingerprint("claude", "/old.jsonl").unwrap(),
            None
        );
    }

    #[test]
    fn failed_initial_load_retries_unchanged_source() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        let mut attempts = 0;
        let mut load = || {
            attempts += 1;
            if attempts == 1 {
                Err("temporary read failure".to_string())
            } else {
                Ok(vec![SessionMessage::from_blocks(
                    "user",
                    None,
                    vec![SessionBlock::text("retry searchable content")],
                )])
            }
        };

        let first = sync_source(&mut index, fp(1), &mut load);
        let second = sync_source(&mut index, fp(1), &mut load);
        assert_eq!(attempts, 2, "failed loads must not cache the fingerprint");
        assert_eq!(first, SourceSync::Skipped);
        assert_eq!(second, SourceSync::Rebuilt);
        assert_eq!(index.search("searchable", None, 10).unwrap().len(), 1);
        assert_eq!(
            sync_source(&mut index, fp(1), || {
                panic!("successfully indexed sources should still be skipped")
            }),
            SourceSync::Unchanged
        );
    }

    #[test]
    fn failed_refresh_preserves_previous_rows_and_fingerprint() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source("codex", "/a.jsonl", fp(1), &rows(&["previous content"]))
            .unwrap();

        let changed = sync_source(&mut index, fp(2), || Err("temporary read failure".into()));
        assert_eq!(index.search("previous", None, 10).unwrap().len(), 1);
        assert_eq!(
            index.stored_fingerprint("codex", "/a.jsonl").unwrap(),
            Some(fp(1))
        );
        assert_eq!(changed, SourceSync::Skipped);

        // A successful empty source must still replace the old rows and fingerprint.
        assert_eq!(
            sync_source(&mut index, fp(2), || Ok(Vec::new())),
            SourceSync::Rebuilt
        );
        assert!(index.search("previous", None, 10).unwrap().is_empty());
        assert_eq!(
            index.stored_fingerprint("codex", "/a.jsonl").unwrap(),
            Some(fp(2))
        );
    }

    #[test]
    fn message_rows_keeps_user_and_assistant_text_only() {
        let mut injected =
            SessionMessage::from_blocks("user", None, vec![SessionBlock::text("AGENTS.md 内容")]);
        injected.injected = true;
        let messages = vec![
            SessionMessage::from_blocks("user", None, vec![SessionBlock::text("问一下跑马灯")]),
            injected,
            SessionMessage::from_blocks(
                "assistant",
                None,
                vec![
                    SessionBlock::Thinking {
                        text: "内部思考".into(),
                        summary: None,
                        redacted: false,
                        duration_ms: None,
                        full: None,
                    },
                    SessionBlock::text("第一段"),
                    SessionBlock::event(EventKind::Info, Some("事件".into()), None),
                    SessionBlock::text("第二段"),
                ],
            ),
            SessionMessage {
                role: "tool".into(),
                content: "工具输出".into(),
                ..SessionMessage::default()
            },
            SessionMessage {
                role: "assistant".into(),
                content: "旧格式正文".into(),
                ..SessionMessage::default()
            },
            SessionMessage::from_blocks("user", None, vec![SessionBlock::text("   ")]),
        ];

        assert_eq!(
            message_rows(&messages),
            vec![
                MessageRow {
                    index: 0,
                    role: "user",
                    text: "问一下跑马灯".to_string()
                },
                MessageRow {
                    index: 2,
                    role: "assistant",
                    text: "第一段\n第二段".to_string()
                },
                MessageRow {
                    index: 4,
                    role: "assistant",
                    text: "旧格式正文".to_string()
                },
            ]
        );
    }

    #[test]
    fn message_rows_truncates_long_text() {
        let long = "字".repeat(MAX_ROW_CHARS + 10);
        let messages = vec![SessionMessage::from_blocks(
            "user",
            None,
            vec![SessionBlock::text(long)],
        )];
        assert_eq!(
            message_rows(&messages)[0].text.chars().count(),
            MAX_ROW_CHARS
        );
    }

    #[test]
    fn unicode_search_uses_whole_string_lowercase_for_every_query_length() {
        for (text, query, expected) in [
            ("ςabc", "σab", false),
            ("ſabc", "sab", false),
            ("ΟΣ", "ος", true),
            ("ΟΣΑ", "οσα", true),
            ("ΟΣΑ", "ος", false),
            ("İabc", "i\u{307}a", true),
            ("İabc", "ia", false),
            ("İabc", "i", true),
            ("😀中文跑马灯", "中文", true),
            ("😀中文跑马灯", "跑马灯", true),
            ("a%_b", "%_", true),
            ("plain", "%_", false),
        ] {
            let mut index = SessionIndex::open_in_memory().unwrap();
            index
                .replace_source("codex", "/synthetic", fp(1), &rows(&[text]))
                .unwrap();
            assert_eq!(
                !index.search(query, None, 10).unwrap().is_empty(),
                expected,
                "text={text:?}, query={query:?}"
            );
        }
    }

    #[test]
    fn unicode_nonmatches_do_not_exhaust_the_hit_budget() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        let mut messages: Vec<MessageRow> = (0..OLD_HIT_ROW_CAP).map(|i| row(i, "ſabc")).collect();
        messages.push(row(OLD_HIT_ROW_CAP, "sab target"));
        index
            .replace_source("codex", "/synthetic", fp(1), &messages)
            .unwrap();
        for query in ["sab", "sa"] {
            let hits = index.search(query, None, 10).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].match_count, 1);
            assert_eq!(hits[0].snippets[0].message_index, OLD_HIT_ROW_CAP);
        }
    }

    #[test]
    fn unicode_index_rebuilds_the_previous_tokenizer_schema() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE message_text USING fts5(text, tokenize='trigram');
            INSERT INTO message_text(text) VALUES ('stale'); PRAGMA user_version=1;",
        )
        .unwrap();
        let mut index = SessionIndex::init(conn, None, SCHEMA, || Ok(None)).unwrap();
        assert_eq!(
            index
                .conn
                .query_row("SELECT count(*) FROM message_text", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        index
            .replace_source("codex", "/synthetic", fp(1), &rows(&["ΟΣ"]))
            .unwrap();
        assert_eq!(index.search("ος", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn unicode_snippet_highlights_preserve_full_source_case_context() {
        let text = format!("A{}Σ", "\u{301}".repeat(100));
        let (snippet, highlights) = make_highlighted_snippet(&text, "ς", DEFAULT_SNIPPET_CHARS);
        assert!(!snippet.to_lowercase().contains('ς'));
        assert_eq!(highlights, vec![ContentHighlight { start: 31, end: 32 }]);
        assert_eq!(
            snippet.encode_utf16().nth(highlights[0].start),
            Some('Σ' as u16)
        );
    }

    #[test]
    fn unicode_snippet_highlights_survive_whitespace_and_emoji() {
        let (snippet, highlights) = make_highlighted_snippet(
            "😀 İ\n\t  X and İ\n\t  X",
            "i\u{307}\n\t  x",
            DEFAULT_SNIPPET_CHARS,
        );
        assert_eq!(snippet, "😀 İ X and İ X");
        assert_eq!(
            highlights,
            vec![
                ContentHighlight { start: 3, end: 6 },
                ContentHighlight { start: 11, end: 14 }
            ]
        );
    }

    #[test]
    fn unicode_snippet_ranges_keep_supplementary_and_overlapping_expansions_intact() {
        let (snippet, highlights) = make_highlighted_snippet("😀𐐀 x𐐨", "𐐨", DEFAULT_SNIPPET_CHARS);
        assert_eq!(snippet, "😀𐐀 x𐐨");
        assert_eq!(
            highlights,
            vec![
                ContentHighlight { start: 2, end: 4 },
                ContentHighlight { start: 6, end: 8 }
            ]
        );
        let (snippet, highlights) =
            make_highlighted_snippet("İİİ", "\u{307}i", DEFAULT_SNIPPET_CHARS);
        assert_eq!(snippet, "İİİ");
        assert_eq!(highlights, vec![ContentHighlight { start: 0, end: 3 }]);
    }

    #[test]
    fn unicode_snippets_map_expanded_lowercase_back_to_original_characters() {
        for (prefix, text, query) in [
            ("İ".repeat(140), "😀ΟΣ", "ος"),
            ("中".repeat(140), "İabc", "i\u{307}a"),
        ] {
            let original = format!("{prefix}{text}{}", "尾".repeat(140));
            let snippet = make_snippet(&original, query);
            assert!(snippet.contains(text), "{snippet:?}");
            assert!(snippet.starts_with('…'));
        }
    }

    #[test]
    fn search_matches_chinese_substrings_including_two_char_queries() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source(
                "codex",
                "/a.jsonl",
                fp(1),
                &rows(&["开头", "中间讨论了跑马灯的滚动速度", "结尾"]),
            )
            .unwrap();
        index
            .replace_source(
                "claude",
                "/b.jsonl",
                fp(1),
                &rows(&["排版时注意正交的布局"]),
            )
            .unwrap();

        let hits = index.search("跑马灯", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].provider_id, "codex");
        assert_eq!(hits[0].source_path, "/a.jsonl");
        assert_eq!(hits[0].snippets.len(), 1);
        assert_eq!(hits[0].snippets[0].message_index, 1);
        assert!(hits[0].snippets[0].text.contains("跑马灯"));

        // 两个字：走无正文的短词索引
        let hits = index.search("正交", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source_path, "/b.jsonl");

        assert!(index.search("不存在的词", None, 10).unwrap().is_empty());
    }

    #[test]
    fn search_is_case_insensitive_and_escapes_special_characters() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source(
                "claude",
                "/a.jsonl",
                fp(1),
                &rows(&[
                    "call useSessionSearch() here",
                    "100% done",
                    "a \"quoted\" word",
                ]),
            )
            .unwrap();

        assert_eq!(index.search("USESESSIONSEARCH", None, 10).unwrap().len(), 1);
        assert_eq!(index.search("0%", None, 10).unwrap().len(), 1);
        assert_eq!(index.search("%", None, 10).unwrap().len(), 1);
        assert_eq!(index.search("_", None, 10).unwrap().len(), 0);
        assert_eq!(index.search("\"quoted\"", None, 10).unwrap().len(), 1);
        assert_eq!(index.search("AND OR NOT", None, 10).unwrap().len(), 0);
    }

    #[test]
    fn search_folds_non_ascii_case_for_long_and_short_queries() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source(
                "claude",
                "/a.jsonl",
                fp(1),
                &rows(&["Ordered an Éclair", "Привет мир"]),
            )
            .unwrap();

        // trigram 路径
        assert_eq!(index.search("éclair", None, 10).unwrap().len(), 1);
        assert_eq!(index.search("ÉCLAIR", None, 10).unwrap().len(), 1);
        assert_eq!(index.search("ПРИВЕТ", None, 10).unwrap().len(), 1);
        // 不足 3 个字符：在规范化短词索引上匹配
        let hits = index.search("éc", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].snippets[0].text.contains("Éclair"));
        assert_eq!(index.search("ПР", None, 10).unwrap().len(), 1);
        assert_eq!(index.search("ÉX", None, 10).unwrap().len(), 0);
    }

    #[test]
    fn search_aggregates_per_session_and_filters_providers() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source(
                "codex",
                "/a.jsonl",
                fp(1),
                &rows(&["deploy one", "nothing", "deploy two"]),
            )
            .unwrap();
        index
            .replace_source("claude", "/b.jsonl", fp(1), &rows(&["deploy three"]))
            .unwrap();

        let hits = index.search("deploy", None, 10).unwrap();
        assert_eq!(hits.len(), 2);
        let codex = hits.iter().find(|hit| hit.provider_id == "codex").unwrap();
        assert_eq!(codex.match_count, 2);
        let mut indexes: Vec<usize> = codex.snippets.iter().map(|s| s.message_index).collect();
        indexes.sort_unstable();
        assert_eq!(indexes, vec![0, 2]);

        let only_claude: HashSet<String> = ["claude".to_string()].into_iter().collect();
        let hits = index.search("deploy", Some(&only_claude), 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].provider_id, "claude");

        assert_eq!(index.search("deploy", None, 1).unwrap().len(), 1);
    }

    #[test]
    fn search_caps_snippets_per_session_but_counts_every_match() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        let texts: Vec<String> = (0..5).map(|i| format!("deploy step {i}")).collect();
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        index
            .replace_source("codex", "/a.jsonl", fp(1), &rows(&texts))
            .unwrap();

        let hits = index.search("deploy", None, 10).unwrap();
        assert_eq!(hits[0].match_count, 5);
        assert_eq!(hits[0].snippets.len(), MAX_SNIPPETS_PER_SESSION);
    }

    /// 一个会话 30,000 条命中，另有 50 个会话各 1 条。大会话最后写入（来源 id 最大），
    /// 消息也更短（bm25 更好），所以无论按 rank 还是按 rowid 降序，它的全部命中都排在
    /// 最前面：旧的命中行数上限会让它吃光预算，只剩一个会话。
    fn index_with_one_dominant_session() -> SessionIndex {
        let mut index = SessionIndex::open_in_memory().unwrap();
        for i in 0..50 {
            index
                .replace_source(
                    "codex",
                    &format!("/small/{i}.jsonl"),
                    fp(1),
                    &rows(&["needle xy appears once in this much longer message body"]),
                )
                .unwrap();
        }
        let big: Vec<MessageRow> = (0..30_000).map(|i| row(i, "needle xy")).collect();
        index
            .replace_source("claude", "/big.jsonl", fp(1), &big)
            .unwrap();
        index
    }

    #[test]
    fn search_keeps_every_session_when_hits_exceed_the_old_row_cap() {
        let index = index_with_one_dominant_session();
        // 3 字以上走 trigram（按 rank），2 字走短词索引（按 rowid 降序）
        for query in ["needle", "xy"] {
            let result = index
                .search_with_totals(query, None, DEFAULT_LIMIT)
                .unwrap();
            assert_eq!(result.hits.len(), 51, "query {query}");
            assert_eq!(result.total_sessions, 51, "query {query}");
            assert_eq!(result.total_matches, 30_050, "query {query}");
            assert!(!result.truncated, "query {query}");
            let big = &result.hits[0];
            assert_eq!(big.source_path, "/big.jsonl", "query {query}");
            assert_eq!(big.match_count, 30_000, "query {query}");
            assert_eq!(
                big.snippets.len(),
                MAX_SNIPPETS_PER_SESSION,
                "query {query}"
            );
            assert!(
                result.hits[1..]
                    .iter()
                    .all(|hit| hit.match_count == 1 && hit.snippets.len() == 1),
                "query {query}"
            );
            let sessions: HashSet<&str> = result
                .hits
                .iter()
                .map(|hit| hit.source_path.as_str())
                .collect();
            assert_eq!(sessions.len(), 51, "query {query}");
        }
        // 短查询的摘录按消息序号倒序（最近的在前）
        let short = index.search("xy", None, DEFAULT_LIMIT).unwrap();
        let indexes: Vec<usize> = short[0].snippets.iter().map(|s| s.message_index).collect();
        assert_eq!(indexes, vec![29_999, 29_998, 29_997]);
    }

    #[test]
    fn search_truncates_sessions_after_aggregation() {
        let index = index_with_one_dominant_session();
        for query in ["needle", "xy"] {
            let result = index.search_with_totals(query, None, 10).unwrap();
            assert_eq!(result.hits.len(), 10, "query {query}");
            assert_eq!(result.total_sessions, 51, "query {query}");
            assert_eq!(result.total_matches, 30_050, "query {query}");
            assert!(result.truncated, "query {query}");
            assert_eq!(result.hits[0].match_count, 30_000, "query {query}");
        }
        // 恰好等于 limit 时不算截断
        let exact = index.search_with_totals("needle", None, 51).unwrap();
        assert_eq!(exact.hits.len(), 51);
        assert!(!exact.truncated);
    }

    /// 给一个来源写一行 `session_meta`（标题固定为 `title <session_id>`）
    fn put_meta(
        conn: &Connection,
        provider_id: &str,
        session_id: &str,
        source_path: &str,
        project_dir: Option<&str>,
        created_at: Option<i64>,
        last_active_at: Option<i64>,
    ) {
        conn.execute(
            "INSERT INTO session_meta (provider_id, session_id, source_path, title,
                                       project_dir, created_at, last_active_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                provider_id,
                session_id,
                source_path,
                format!("title {session_id}"),
                project_dir,
                created_at,
                last_active_at
            ],
        )
        .unwrap();
    }

    fn search_by(
        index: &SessionIndex,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
    ) -> SearchHits {
        index
            .search_cancellable(query, filter, limit, &SearchTask::default())
            .unwrap()
    }

    fn hit_paths(result: &SearchHits) -> Vec<&str> {
        result
            .hits
            .iter()
            .map(|hit| hit.source_path.as_str())
            .collect()
    }

    fn recent() -> SearchFilter {
        SearchFilter {
            rank: SearchRank::Recent,
            ..SearchFilter::default()
        }
    }

    #[test]
    fn search_orders_by_last_active_when_ranked_recent() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        // 来源 id 按写入顺序 1..=5；bm25 下正文越短越靠前，与活跃时间的顺序故意不同
        let sources: [(&str, &[&str]); 5] = [
            ("/a.jsonl", &["needle one", "needle two", "needle three"]),
            (
                "/b.jsonl",
                &["needle with a much longer body than the others here"],
            ),
            ("/c.jsonl", &["needle"]),
            ("/d.jsonl", &["needle in a source without metadata"]),
            ("/e.jsonl", &["needle in a source without any time"]),
        ];
        for (path, texts) in sources {
            index
                .replace_source("codex", path, fp(1), &rows(texts))
                .unwrap();
        }
        put_meta(
            &index.conn,
            "codex",
            "a",
            "/a.jsonl",
            Some("/w"),
            Some(10),
            Some(300),
        );
        // 没有 last_active_at 时按 created_at
        put_meta(&index.conn, "codex", "b", "/b.jsonl", None, Some(500), None);
        put_meta(&index.conn, "codex", "c", "/c.jsonl", None, None, Some(100));
        // d 不在 session_meta；e 在但两个时间都没有：都排在有时间的会话之后，按来源 id 降序
        put_meta(&index.conn, "codex", "e", "/e.jsonl", None, None, None);

        let result = search_by(&index, "needle", &recent(), 10);
        assert_eq!(result.rank, SearchRank::Recent);
        assert_eq!(
            hit_paths(&result),
            ["/b.jsonl", "/a.jsonl", "/c.jsonl", "/e.jsonl", "/d.jsonl"]
        );
        assert_eq!(result.total_sessions, 5);
        assert_eq!(result.total_matches, 7);
        assert!(!result.truncated);
        // 会话内摘录按消息序号降序（最近的在前）
        let a = &result.hits[1];
        let indexes: Vec<usize> = a.snippets.iter().map(|s| s.message_index).collect();
        assert_eq!(indexes, vec![2, 1, 0]);
        assert_eq!(a.match_count, 3);
        // 命中带上元数据；元数据表里没有的来源为 None
        let session = a.session.as_ref().unwrap();
        assert_eq!(session.session_id, "a");
        assert_eq!(session.provider_id, "codex");
        assert_eq!(session.title.as_deref(), Some("title a"));
        assert_eq!(session.project_dir.as_deref(), Some("/w"));
        assert_eq!(session.created_at, Some(10));
        assert_eq!(session.last_active_at, Some(300));
        assert_eq!(session.source_path.as_deref(), Some("/a.jsonl"));
        assert!(result.hits[4].session.is_none());

        // 截断在排序之后：留下最近活跃的两个，统计覆盖全部
        let top = search_by(&index, "needle", &recent(), 2);
        assert_eq!(hit_paths(&top), ["/b.jsonl", "/a.jsonl"]);
        assert_eq!(top.total_sessions, 5);
        assert_eq!(top.total_matches, 7);
        assert!(top.truncated);

        // bm25（GUI 的排序）不受元数据影响：短正文在前，摘录按 rank
        let bm25 = search_by(&index, "needle", &SearchFilter::default(), 10);
        assert_eq!(bm25.rank, SearchRank::Bm25);
        assert_eq!(bm25.hits[0].source_path, "/c.jsonl");
        assert_ne!(hit_paths(&bm25), hit_paths(&result));
        assert_eq!(
            bm25,
            index.search_with_totals("needle", None, 10).unwrap(),
            "the default filter is the GUI search"
        );
    }

    #[test]
    fn short_query_falls_back_to_recent_rank() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        {
            let mut index = SessionIndex::open(&path).unwrap();
            // 先写的来源 id 小，但最近活跃；按原来的来源 id 降序它会排在后面
            index
                .replace_source("codex", "/old-id.jsonl", fp(1), &rows(&["xy 1", "xy 2"]))
                .unwrap();
            index
                .replace_source("codex", "/new-id.jsonl", fp(1), &rows(&["xy"]))
                .unwrap();
            put_meta(
                &index.conn,
                "codex",
                "old",
                "/old-id.jsonl",
                None,
                None,
                Some(2_000),
            );
            put_meta(
                &index.conn,
                "codex",
                "new",
                "/new-id.jsonl",
                None,
                None,
                Some(1_000),
            );
            set_state(&index.conn, schema::CONTENT_SYNCED_AT, 222);
        }
        let slot = Mutex::new(None);
        let search = |query: &str, rank: SearchRank, access: Access| {
            search_filtered_in(
                &slot,
                &path,
                || true,
                access,
                query,
                &SearchFilter {
                    rank,
                    ..SearchFilter::default()
                },
                10,
                &SearchTask::default(),
            )
        };

        for access in [Access::ReadOnly, APP_ACCESS] {
            for query in ["xy", "x"] {
                let result = search(query, SearchRank::Bm25, access).unwrap();
                assert_eq!(result.rank, SearchRank::Recent, "query {query}");
                let paths: Vec<&str> = result.hits.iter().map(|h| h.source_path.as_str()).collect();
                assert_eq!(paths, ["/old-id.jsonl", "/new-id.jsonl"], "query {query}");
                // 摘录也按最近活跃的规则：消息序号降序
                let indexes: Vec<usize> = result.hits[0]
                    .snippets
                    .iter()
                    .map(|s| s.message_index)
                    .collect();
                assert_eq!(indexes, vec![1, 0], "query {query}");
                assert_eq!(result.synced_at, Some(222), "query {query}");
                assert_eq!(result.total_sessions, 2);
                assert_eq!(result.total_matches, 3);
            }
            // 3 字以上照常用请求的排序
            let long = search("xy 1", SearchRank::Bm25, access).unwrap();
            assert_eq!(long.rank, SearchRank::Bm25);
            assert_eq!(long.hits.len(), 1);
            assert_eq!(long.synced_at, Some(222));
        }

        // 无命中时也带出同步时间与实际排序
        let none = search("zz", SearchRank::Bm25, Access::ReadOnly).unwrap();
        assert!(none.hits.is_empty());
        assert_eq!((none.rank, none.synced_at), (SearchRank::Recent, Some(222)));

        // 开关关闭时报错，不返回空结果（D18）；GUI 的入口照旧返回空结果
        let disabled = search_filtered_in(
            &slot,
            &path,
            || false,
            Access::ReadOnly,
            "xy",
            &SearchFilter::default(),
            10,
            &SearchTask::default(),
        );
        assert!(
            matches!(disabled, Err(IndexError::Disabled)),
            "{disabled:?}"
        );
        let gui = search_in(&slot, &path, || false, "xy", None, 10).unwrap();
        assert!(gui.hits.is_empty());

        // 从未完整同步过时 synced_at 为 None
        let missing = dir.path().join("fresh.db");
        SessionIndex::open(&missing)
            .unwrap()
            .replace_source("codex", "/a.jsonl", fp(1), &rows(&["xy"]))
            .unwrap();
        let fresh = search_filtered_in(
            &Mutex::new(None),
            &missing,
            || true,
            Access::ReadOnly,
            "xy",
            &SearchFilter::default(),
            10,
            &SearchTask::default(),
        )
        .unwrap();
        assert_eq!(fresh.hits.len(), 1);
        assert_eq!(fresh.synced_at, None);
    }

    #[test]
    fn search_filters_by_project_time_and_excluded_sessions() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        let sources = [
            ("codex", "/p1.jsonl"),
            ("codex", "/p2.jsonl"),
            ("claude", "/p3.jsonl"),
            ("codex", "/p4.jsonl"),
            ("codex", "/orphan.jsonl"),
        ];
        for (provider, path) in sources {
            index
                .replace_source(provider, path, fp(1), &rows(&["needle here"]))
                .unwrap();
        }
        put_meta(
            &index.conn,
            "codex",
            "s1",
            "/p1.jsonl",
            Some("/w/app"),
            None,
            Some(1_000),
        );
        put_meta(
            &index.conn,
            "codex",
            "s2",
            "/p2.jsonl",
            Some("/w/app/sub"),
            None,
            Some(2_000),
        );
        put_meta(
            &index.conn,
            "claude",
            "s3",
            "/p3.jsonl",
            Some("/w/apple"),
            None,
            Some(3_000),
        );
        // 没有 last_active_at：时间条件按 created_at
        put_meta(
            &index.conn,
            "codex",
            "s4",
            "/p4.jsonl",
            Some("/w/app/"),
            Some(1_500),
            None,
        );
        // 同一来源的另一行元数据（更早）：只用最近那一行过滤和排序，按 session_id 排除时也算
        put_meta(
            &index.conn,
            "codex",
            "s1-old",
            "/p1.jsonl",
            Some("/x"),
            None,
            Some(10),
        );
        // /orphan.jsonl 只在 indexed_sources 里

        let filter = |edit: &dyn Fn(&mut SearchFilter)| {
            let mut filter = recent();
            edit(&mut filter);
            filter
        };
        for query in ["needle", "ne"] {
            let check = |filter: SearchFilter, expected: &[&str]| {
                let result = search_by(&index, query, &filter, 10);
                assert_eq!(hit_paths(&result), expected, "query {query}, {filter:?}");
                assert_eq!(result.total_sessions, expected.len(), "query {query}");
                assert_eq!(result.total_matches, expected.len(), "query {query}");
                assert!(!result.truncated);
            };
            // 没有条件：元数据表里没有的来源照常返回（没有时间，排在最后）
            check(
                recent(),
                &[
                    "/p3.jsonl",
                    "/p2.jsonl",
                    "/p4.jsonl",
                    "/p1.jsonl",
                    "/orphan.jsonl",
                ],
            );
            // 项目：等于该目录或在其下，结尾分隔符无关；/w/apple 不算；没有元数据的不返回
            for dir in ["/w/app", "/w/app/"] {
                check(
                    filter(&|f| f.project_dir = Some(dir.into())),
                    &["/p2.jsonl", "/p4.jsonl", "/p1.jsonl"],
                );
            }
            check(filter(&|f| f.project_dir = Some("/x".into())), &[]);
            // 时间：两端都含，取不到 last_active_at 用 created_at
            check(
                filter(&|f| f.since = Some(1_500)),
                &["/p3.jsonl", "/p2.jsonl", "/p4.jsonl"],
            );
            check(
                filter(&|f| f.until = Some(1_500)),
                &["/p4.jsonl", "/p1.jsonl"],
            );
            check(
                filter(&|f| {
                    f.since = Some(1_500);
                    f.until = Some(1_500);
                }),
                &["/p4.jsonl"],
            );
            // 排除：session_id 或 source_path 完全相等；同一来源任一行的 session_id 都算
            check(
                filter(&|f| f.exclude_sessions = vec!["s2".into(), "/p3.jsonl".into()]),
                &["/p4.jsonl", "/p1.jsonl", "/orphan.jsonl"],
            );
            check(
                filter(&|f| f.exclude_sessions = vec!["s1-old".into(), "/orphan.jsonl".into()]),
                &["/p3.jsonl", "/p2.jsonl", "/p4.jsonl"],
            );
            check(
                filter(&|f| f.exclude_sessions = vec!["s".into(), "/p1".into()]),
                &[
                    "/p3.jsonl",
                    "/p2.jsonl",
                    "/p4.jsonl",
                    "/p1.jsonl",
                    "/orphan.jsonl",
                ],
            );
            // 组合：应用 + 项目 + 时间 + 排除
            check(
                filter(&|f| {
                    f.providers = Some(vec!["codex".into()]);
                    f.project_dir = Some("/w".into());
                    f.since = Some(1_000);
                    f.exclude_sessions = vec!["s4".into()];
                }),
                &["/p2.jsonl", "/p1.jsonl"],
            );
            check(filter(&|f| f.providers = Some(Vec::new())), &[]);

            // 过滤先于截断：不过滤时第一名是 /w/apple 的会话，过滤后截断仍留下目录下最近的会话
            let result = search_by(
                &index,
                query,
                &filter(&|f| f.project_dir = Some("/w/app".into())),
                1,
            );
            assert_eq!(hit_paths(&result), ["/p2.jsonl"], "query {query}");
            assert_eq!(result.total_sessions, 3);
            assert_eq!(result.total_matches, 3);
            assert!(result.truncated);
            // bm25 排序时过滤同样生效
            let result = search_by(
                &index,
                query,
                &SearchFilter {
                    since: Some(2_000),
                    ..SearchFilter::default()
                },
                10,
            );
            let mut paths = hit_paths(&result);
            paths.sort_unstable();
            assert_eq!(paths, ["/p2.jsonl", "/p3.jsonl"], "query {query}");
        }
    }

    #[test]
    fn search_filters_to_the_given_sessions() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        let sources = [
            ("codex", "/p1.jsonl"),
            ("codex", "/p2.jsonl"),
            ("claude", "/p3.jsonl"),
            ("codex", "/p4.jsonl"),
            ("codex", "/orphan.jsonl"),
        ];
        for (provider, path) in sources {
            index
                .replace_source(provider, path, fp(1), &rows(&["needle here"]))
                .unwrap();
        }
        put_meta(
            &index.conn,
            "codex",
            "s1",
            "/p1.jsonl",
            None,
            None,
            Some(1_000),
        );
        put_meta(
            &index.conn,
            "codex",
            "s2",
            "/p2.jsonl",
            None,
            None,
            Some(2_000),
        );
        put_meta(
            &index.conn,
            "claude",
            "s3",
            "/p3.jsonl",
            None,
            None,
            Some(3_000),
        );
        put_meta(
            &index.conn,
            "codex",
            "s4",
            "/p4.jsonl",
            None,
            None,
            Some(4_000),
        );
        // 同一来源的另一行元数据：按 session_id 限定时任一行都算，与排除相同
        put_meta(
            &index.conn,
            "codex",
            "s1-old",
            "/p1.jsonl",
            None,
            None,
            Some(10),
        );
        // /orphan.jsonl 只在 indexed_sources 里

        let filter = |edit: &dyn Fn(&mut SearchFilter)| {
            let mut filter = recent();
            edit(&mut filter);
            filter
        };
        // 3 字以上走 trigram，2 字走短词索引
        for query in ["needle", "ne"] {
            let check = |filter: SearchFilter, expected: &[&str]| {
                let result = search_by(&index, query, &filter, 10);
                assert_eq!(hit_paths(&result), expected, "query {query}, {filter:?}");
                assert_eq!(result.total_sessions, expected.len(), "query {query}");
                assert_eq!(result.total_matches, expected.len(), "query {query}");
                assert!(!result.truncated);
            };
            // 按 session_id、按 source_path 都能限定；没有元数据的来源按 source_path 也能限定
            check(filter(&|f| f.sessions = vec!["s2".into()]), &["/p2.jsonl"]);
            check(
                filter(&|f| f.sessions = vec!["/p3.jsonl".into()]),
                &["/p3.jsonl"],
            );
            check(
                filter(&|f| f.sessions = vec!["/orphan.jsonl".into()]),
                &["/orphan.jsonl"],
            );
            check(
                filter(&|f| f.sessions = vec!["s1-old".into(), "s4".into()]),
                &["/p4.jsonl", "/p1.jsonl"],
            );
            // 完全相等才算
            check(
                filter(&|f| f.sessions = vec!["s".into(), "/p1".into()]),
                &[],
            );
            // 与排除同时给同一个 id：两者都生效，结果为空
            check(
                filter(&|f| {
                    f.sessions = vec!["s2".into()];
                    f.exclude_sessions = vec!["s2".into()];
                }),
                &[],
            );
            check(
                filter(&|f| {
                    f.sessions = vec!["s2".into(), "/p3.jsonl".into()];
                    f.exclude_sessions = vec!["/p2.jsonl".into()];
                }),
                &["/p3.jsonl"],
            );
            // 与其他条件取交集
            check(
                filter(&|f| {
                    f.sessions = vec!["s1".into(), "s3".into()];
                    f.providers = Some(vec!["codex".into()]);
                }),
                &["/p1.jsonl"],
            );

            // 过滤先于截断：total_sessions 只数被限定的会话
            let result = search_by(
                &index,
                query,
                &filter(&|f| f.sessions = vec!["s1".into(), "s2".into(), "/p3.jsonl".into()]),
                1,
            );
            assert_eq!(hit_paths(&result), ["/p3.jsonl"], "query {query}");
            assert_eq!(result.total_sessions, 3, "query {query}");
            assert_eq!(result.total_matches, 3, "query {query}");
            assert!(result.truncated, "query {query}");
            // bm25 排序时同样生效
            let result = search_by(
                &index,
                query,
                &SearchFilter {
                    sessions: vec!["s4".into()],
                    ..SearchFilter::default()
                },
                10,
            );
            assert_eq!(hit_paths(&result), ["/p4.jsonl"], "query {query}");
        }
    }

    #[test]
    fn snippets_per_session_follow_the_filter() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        let eight: Vec<String> = (0..8).map(|i| format!("deploy step {i}")).collect();
        let eight: Vec<&str> = eight.iter().map(String::as_str).collect();
        index
            .replace_source("codex", "/eight.jsonl", fp(1), &rows(&eight))
            .unwrap();
        let many: Vec<String> = (0..30).map(|i| format!("deploy item {i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        index
            .replace_source("codex", "/many.jsonl", fp(1), &rows(&many))
            .unwrap();

        let run = |query: &str, rank: SearchRank, per_session: usize| {
            let filter = SearchFilter {
                rank,
                snippets_per_session: per_session,
                ..SearchFilter::default()
            };
            let result = search_by(&index, query, &filter, 10);
            assert_eq!(result.total_sessions, 2, "query {query}");
            assert_eq!(result.total_matches, 38, "query {query}");
            let find = |path: &str| {
                result
                    .hits
                    .iter()
                    .find(|hit| hit.source_path == path)
                    .cloned()
                    .unwrap()
            };
            (find("/eight.jsonl"), find("/many.jsonl"))
        };
        // 3 字以上走 trigram，2 字走短词索引
        for query in ["deploy", "de"] {
            for rank in [SearchRank::Recent, SearchRank::Bm25] {
                for (per_session, eight_count, many_count) in
                    [(0, 0, 0), (5, 5, 5), (20, 8, 20), (99, 8, 20)]
                {
                    let (eight, many) = run(query, rank, per_session);
                    let context = format!("query {query}, {rank:?}, {per_session}");
                    assert_eq!(eight.match_count, 8, "{context}");
                    assert_eq!(many.match_count, 30, "{context}");
                    assert_eq!(eight.snippets.len(), eight_count, "{context}");
                    assert_eq!(many.snippets.len(), many_count, "{context}");
                    assert_eq!(eight.provider_id, "codex", "{context}");
                }
            }
            // recent 下摘录按消息序号降序
            let (eight, many) = run(query, SearchRank::Recent, 5);
            let indexes: Vec<usize> = eight.snippets.iter().map(|s| s.message_index).collect();
            assert_eq!(indexes, vec![7, 6, 5, 4, 3], "query {query}");
            let indexes: Vec<usize> = many.snippets.iter().map(|s| s.message_index).collect();
            assert_eq!(indexes, vec![29, 28, 27, 26, 25], "query {query}");
            let (eight, _) = run(query, SearchRank::Recent, 99);
            let indexes: Vec<usize> = eight.snippets.iter().map(|s| s.message_index).collect();
            assert_eq!(indexes, (0..8).rev().collect::<Vec<_>>(), "query {query}");
        }
        // 为 0 时命中照常带元数据
        put_meta(
            &index.conn,
            "codex",
            "s8",
            "/eight.jsonl",
            None,
            None,
            Some(1),
        );
        let (eight, _) = run("deploy", SearchRank::Recent, 0);
        assert_eq!(eight.session.unwrap().session_id, "s8");
    }

    #[test]
    fn snippets_carry_the_message_role() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        let rows = vec![
            MessageRow {
                index: 0,
                role: "user",
                text: "how do I deploy xy".into(),
            },
            MessageRow {
                index: 1,
                role: "assistant",
                text: "run the deploy script for xy".into(),
            },
        ];
        index
            .replace_source("codex", "/a.jsonl", fp(1), &rows)
            .unwrap();

        for (query, filter) in [
            ("deploy", SearchFilter::default()),
            ("deploy", recent()),
            ("xy", SearchFilter::default()),
        ] {
            let result = search_by(&index, query, &filter, 10);
            let mut roles: Vec<(usize, &str)> = result.hits[0]
                .snippets
                .iter()
                .map(|s| (s.message_index, s.role.as_str()))
                .collect();
            roles.sort_unstable();
            assert_eq!(roles, [(0, "user"), (1, "assistant")], "query {query}");
        }

        // GUI 收到的 JSON：摘录多了 role，命中不带元数据
        let hit = &search_by(&index, "deploy", &recent(), 10).hits[0];
        let json = serde_json::to_value(hit).unwrap();
        assert_eq!(json["snippets"][0]["role"], "assistant");
        assert_eq!(json["snippets"][0]["messageIndex"], 1);
        assert!(json.get("session").is_none(), "{json}");
        assert_eq!(
            serde_json::to_value(SearchRank::Recent).unwrap(),
            serde_json::json!("recent")
        );
        assert_eq!(
            serde_json::to_value(SearchRank::Bm25).unwrap(),
            serde_json::json!("bm25")
        );
    }

    #[test]
    fn provider_filter_applies_before_the_hit_row_cap() {
        // 截断现在按会话数：其他应用的会话排在前面并超过 limit，
        // 选中应用的唯一会话仍要在过滤后留下来，统计也只算过滤后的会话。
        let mut index = SessionIndex::open_in_memory().unwrap();
        // 先插入选中应用的会话（短词路径按来源 id 倒序，它排在最后），正文更长（rank 更差）
        index
            .replace_source(
                "codex",
                "/codex.jsonl",
                fp(1),
                &rows(&["needle xy Éclair target"]),
            )
            .unwrap();
        let noise: Vec<MessageRow> = (0..OLD_HIT_ROW_CAP + 5)
            .map(|i| row(i, "needle xy Éclair"))
            .collect();
        index
            .replace_source("claude", "/claude.jsonl", fp(1), &noise)
            .unwrap();
        for i in 0..12 {
            index
                .replace_source(
                    "claude",
                    &format!("/claude/{i}.jsonl"),
                    fp(1),
                    &rows(&["needle xy Éclair"]),
                )
                .unwrap();
        }

        let only_codex: HashSet<String> = ["codex".to_string()].into_iter().collect();
        for query in ["needle", "xy", "éc"] {
            // 不过滤时选中应用的会话被截掉，说明下面的结果确实依赖「先过滤再截断」
            let all = index.search_with_totals(query, None, 10).unwrap();
            assert_eq!(all.total_sessions, 14, "query {query}");
            assert!(all.truncated, "query {query}");
            assert!(
                all.hits.iter().all(|hit| hit.provider_id == "claude"),
                "query {query}"
            );

            let result = index
                .search_with_totals(query, Some(&only_codex), 10)
                .unwrap();
            assert_eq!(result.hits.len(), 1, "query {query}");
            assert_eq!(result.hits[0].provider_id, "codex", "query {query}");
            assert_eq!(result.total_sessions, 1, "query {query}");
            assert_eq!(result.total_matches, 1, "query {query}");
            assert!(!result.truncated, "query {query}");
        }
        let nobody: HashSet<String> = ["gemini".to_string()].into_iter().collect();
        assert_eq!(
            index
                .search_with_totals("needle", Some(&nobody), 10)
                .unwrap(),
            SearchHits::default()
        );
    }

    #[test]
    fn removing_index_files_ignores_only_missing_files_and_attempts_every_file() {
        use std::io::{Error, ErrorKind};

        for failure in [
            None,
            Some(ErrorKind::PermissionDenied),
            Some(ErrorKind::Other),
        ] {
            for failed_file in 0..3 {
                let path = Path::new(INDEX_FILE);
                let mut attempted = Vec::new();
                let result = remove_index_files_with(path, |file| {
                    let position = attempted.len();
                    attempted.push(file.to_path_buf());
                    if position == failed_file {
                        if let Some(kind) = failure {
                            return Err(Error::from(kind));
                        }
                    }
                    Err(Error::from(ErrorKind::NotFound))
                });
                assert_eq!(result.err().map(|e| e.kind()), failure);
                assert_eq!(
                    attempted,
                    [
                        INDEX_FILE.to_string(),
                        format!("{INDEX_FILE}-wal"),
                        format!("{INDEX_FILE}-shm")
                    ]
                    .map(PathBuf::from),
                );
            }
        }
    }

    #[test]
    fn clear_failure_drops_index_resets_status_and_keeps_disabled_writers_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        // 索引位置被目录占着：打不开（非损坏类错误），清空失败，而且什么都不能删
        fs::create_dir(&path).unwrap();
        for suffix in ["-wal", "-shm"] {
            fs::write(dir.path().join(format!("{INDEX_FILE}{suffix}")), b"fixture").unwrap();
        }
        let slot = Mutex::new(Some(SessionIndex::open_in_memory().unwrap()));
        let status = Mutex::new(IndexStatus {
            running: true,
            processed: 1,
            total: 2,
        });
        let enabled = AtomicBool::new(false);

        assert!(clear_in(&slot, &status, &path, APP_ACCESS).is_err());
        assert!(slot.lock_recover().is_none());
        assert_eq!(*status.lock_recover(), IndexStatus::default());
        // 清空是库内操作：失败时不删除任何文件
        for suffix in ["-wal", "-shm"] {
            let file = dir.path().join(format!("{INDEX_FILE}{suffix}"));
            assert_eq!(fs::read(&file).unwrap(), b"fixture", "{suffix}");
        }
        assert!(
            with_index_in(&slot, &path, || enabled.load(Ordering::SeqCst), |_| Ok(())).is_err()
        );
        assert!(!enabled.load(Ordering::SeqCst));
        assert!(path.is_dir());
    }

    #[test]
    fn non_corruption_errors_preserve_the_index() {
        let index = SessionIndex::open_in_memory().unwrap();
        let slot = Mutex::new(Some(index));
        let result: Result<(), String> = with_index_in(
            &slot,
            Path::new("unused-index-path"),
            || true,
            |_| Err(rusqlite::Error::InvalidQuery),
        );
        assert!(result.is_err());
        assert!(slot.lock_recover().is_some());
    }

    #[test]
    fn search_recovers_from_corrupt_fts_segments() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        for (table, query) in [
            ("message_text_data", "needle"),
            ("message_short_data", "代"),
        ] {
            assert_search_recovers_from_corrupt_fts_segments(table, query);
        }
    }

    fn assert_search_recovers_from_corrupt_fts_segments(table: &str, query: &str) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        {
            let mut index = SessionIndex::open(&path).unwrap();
            index
                .replace_source("codex", "/synthetic", fp(1), &rows(&["代理 needle"]))
                .unwrap();
            index
                .conn
                .execute(
                    &format!("UPDATE {table} SET block = x'00' WHERE id > 10"),
                    [],
                )
                .unwrap();
        }
        // Opening succeeds even though reading the FTS segment fails.
        let index = SessionIndex::open(&path).unwrap();
        assert_eq!(
            index
                .search(query, None, 10)
                .unwrap_err()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseCorrupt)
        );
        let slot = Mutex::new(Some(index));
        assert!(search_in(&slot, &path, || true, query, None, 10).is_err());
        assert!(slot.lock_recover().is_none());
        // 损坏的正文在释放锁之前就已在库内重建掉（文件保留），下一次搜索不再报错
        assert!(path.exists(), "the corrupt cache is rebuilt in place");
        assert!(search_in(&slot, &path, || true, query, None, 10)
            .unwrap()
            .hits
            .is_empty());
        with_index_in(
            &slot,
            &path,
            || true,
            |index| index.replace_source("codex", "/synthetic", fp(1), &rows(&["代理 needle"])),
        )
        .unwrap();
        assert_eq!(
            search_in(&slot, &path, || true, query, None, 10)
                .unwrap()
                .hits
                .len(),
            1
        );
    }

    #[test]
    fn stale_corruption_cleanup_preserves_a_rebuilt_index() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let index = SessionIndex::open(&path).unwrap();
        let generation = Arc::clone(&index.generation);
        let slot = Mutex::new(Some(index));
        discard_corrupt_index(&slot, &path, Some(Arc::clone(&generation)), APP_ACCESS);
        assert!(slot.lock_recover().is_none());
        assert!(path.exists(), "corruption is repaired in place");
        with_index_in(
            &slot,
            &path,
            || true,
            |index| index.replace_source("codex", "/synthetic", fp(1), &rows(&["needle"])),
        )
        .unwrap();
        discard_corrupt_index(&slot, &path, Some(generation), APP_ACCESS);
        assert!(
            slot.lock_recover().is_some(),
            "a stale cleanup keeps the new connection"
        );
        assert!(path.exists());
        assert_eq!(
            search_in(&slot, &path, || true, "needle", None, 10)
                .unwrap()
                .hits
                .len(),
            1
        );
    }

    #[test]
    fn search_reports_reader_open_failures_instead_of_empty_hits() {
        let dir = tempfile::tempdir().unwrap();
        // An already-initialized writer must not hide failures on the independent reader.
        let slot = Mutex::new(Some(SessionIndex::open_in_memory().unwrap()));
        let error = search_in(&slot, dir.path(), || true, "needle", None, 10)
            .expect_err("opening a directory as a read-only index must report an error");
        assert!(!error.trim().is_empty());
        assert!(slot.lock_recover().is_some());
    }

    #[test]
    fn search_reports_candidate_and_snippet_sql_failures_instead_of_empty_hits() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        for table in ["message_short", "message_body"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(INDEX_FILE);
            let mut index = SessionIndex::open(&path).unwrap();
            index
                .replace_source("codex", "/synthetic", fp(1), &rows(&["代理 needle"]))
                .unwrap();
            // Missing short postings fail candidate selection; missing text fails
            // the later snippet batch after the short-query candidates were found.
            index
                .conn
                .execute_batch(&format!("DROP TABLE {table}"))
                .unwrap();
            let slot = Mutex::new(Some(index));
            let error = search_in(&slot, &path, || true, "代", None, 10)
                .expect_err("SQL failures must not look like an ordinary empty result");
            assert!(error.contains(table), "{error}");
            assert!(slot.lock_recover().is_some());
            assert!(
                path.exists(),
                "non-corruption errors must preserve the cache"
            );
        }
    }

    #[test]
    fn search_reports_missing_snippet_rows_instead_of_partial_hits() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let mut index = SessionIndex::open(&path).unwrap();
        index
            .replace_source(
                "codex",
                "/synthetic",
                fp(1),
                &rows(&["代理 first", "代理 second"]),
            )
            .unwrap();
        // Simulate inconsistent short postings: the batch finds one text row,
        // but must report the missing row just as a per-row query would.
        index
            .conn
            .execute(
                "DELETE FROM message_body WHERE id = (SELECT MAX(id) FROM message_body)",
                [],
            )
            .unwrap();
        assert!(matches!(
            index.search("代", None, 10),
            Err(rusqlite::Error::QueryReturnedNoRows)
        ));
        let slot = Mutex::new(Some(index));
        let error = search_in(&slot, &path, || true, "代", None, 10)
            .expect_err("a missing snippet row must not produce partial or empty hits");
        assert!(error.contains(&rusqlite::Error::QueryReturnedNoRows.to_string()));
    }

    #[test]
    fn search_reports_index_failures_instead_of_empty_hits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        // 索引文件位置被一个目录占着：打不开，也删不掉
        fs::create_dir(&path).unwrap();
        let slot = Mutex::new(None);
        let enabled = AtomicBool::new(true);

        let result = search_in(
            &slot,
            &path,
            || enabled.load(Ordering::SeqCst),
            "needle",
            None,
            10,
        );
        // 空命中会被界面当成「正文里没有这个词」，这里必须报错
        let error = result.expect_err("an unreadable index must not look empty");
        assert!(!error.trim().is_empty(), "the failure needs a reason");

        // 索引只是缓存：挡路的目录挪开后，界面上的「重试」要能自愈
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        fs::remove_dir(&path).unwrap();
        let recovered = search_in(
            &slot,
            &path,
            || enabled.load(Ordering::SeqCst),
            "needle",
            None,
            10,
        )
        .expect("the retry must rebuild the index");
        assert!(recovered.hits.is_empty());

        // 功能关着时不算失败：没有索引是正常状态
        enabled.store(false, Ordering::SeqCst);
        let empty = search_in(
            &slot,
            &path,
            || enabled.load(Ordering::SeqCst),
            "needle",
            None,
            10,
        )
        .expect("a disabled search is not a failure");
        assert!(empty.hits.is_empty());
    }

    #[test]
    fn removing_index_files_deletes_existing_files_and_can_be_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        for suffix in ["", "-wal", "-shm"] {
            fs::write(dir.path().join(format!("{INDEX_FILE}{suffix}")), b"fixture").unwrap();
        }
        remove_index_files(&path).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        remove_index_files(&path).unwrap();
    }

    #[test]
    fn disabling_while_a_writer_waits_for_the_lock_keeps_content_out() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;

        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot: Arc<Mutex<Option<SessionIndex>>> = Arc::new(Mutex::new(None));
        let enabled = Arc::new(AtomicBool::new(true));
        with_index_in(
            &slot,
            &path,
            || true,
            |index| index.replace_source("codex", "/old.jsonl", fp(1), &rows(&["old words"])),
        )
        .unwrap();

        // 模拟 clear：持锁期间关闭开关、库内清空正文；写入线程此时已经在等锁
        let mut guard = slot.lock_recover();
        let writer = {
            let slot = Arc::clone(&slot);
            let enabled = Arc::clone(&enabled);
            let path = path.clone();
            std::thread::spawn(move || {
                with_index_in(
                    &slot,
                    &path,
                    || enabled.load(Ordering::SeqCst),
                    |index| index.replace_source("codex", "/a.jsonl", fp(1), &rows(&["secret"])),
                )
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        enabled.store(false, Ordering::SeqCst);
        write_transaction(&guard.as_mut().unwrap().conn, clear_content).unwrap();
        drop(guard);

        assert_eq!(
            writer.join().unwrap().unwrap_err(),
            IndexError::Disabled.to_string()
        );
        assert!(path.exists(), "clearing keeps the file");
        let index = SessionIndex::open(&path).unwrap();
        assert_eq!(index.stored_fingerprint("codex", "/a.jsonl").unwrap(), None);
        assert!(index.search("secret", None, 10).unwrap().is_empty());
        assert!(index.search("old words", None, 10).unwrap().is_empty());
    }

    fn source_id(index: &SessionIndex, source_path: &str) -> i64 {
        index
            .conn
            .query_row(
                "SELECT id FROM indexed_sources WHERE source_path = ?1",
                [source_path],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// 一个来源在 message_body、message_text、message_short 里各有几行
    fn content_rows(index: &SessionIndex, source_id: i64) -> [i64; 3] {
        [
            "SELECT count(*) FROM message_body WHERE id >= ?1 AND id < ?2",
            "SELECT count(*) FROM message_text WHERE rowid >= ?1 AND rowid < ?2",
            "SELECT count(*) FROM message_short WHERE rowid >= ?1 AND rowid < ?2",
        ]
        .map(|sql| {
            index
                .conn
                .query_row(
                    sql,
                    params![source_id << ROW_SHIFT, (source_id + 1) << ROW_SHIFT],
                    |row| row.get(0),
                )
                .unwrap()
        })
    }

    #[test]
    fn replace_and_remove_only_touch_one_source() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source(
                "codex",
                "/a.jsonl",
                fp(1),
                &rows(&["old words", "old filler"]),
            )
            .unwrap();
        index
            .replace_source("codex", "/b.jsonl", fp(1), &rows(&["old words too"]))
            .unwrap();
        let (a, b) = (source_id(&index, "/a.jsonl"), source_id(&index, "/b.jsonl"));
        assert_eq!(content_rows(&index, a), [2, 2, 2]);
        assert_eq!(content_rows(&index, b), [1, 1, 1]);

        index
            .replace_source("codex", "/a.jsonl", fp(2), &rows(&["new words"]))
            .unwrap();
        assert_eq!(
            index.stored_fingerprint("codex", "/a.jsonl").unwrap(),
            Some(fp(2))
        );
        // 三张表里 /a 的旧行一起换掉，/b 原样不动
        assert_eq!(content_rows(&index, a), [1, 1, 1]);
        assert_eq!(content_rows(&index, b), [1, 1, 1]);
        let body: Vec<String> = {
            let mut stmt = index
                .conn
                .prepare("SELECT text FROM message_body ORDER BY id")
                .unwrap();
            let texts = stmt.query_map([], |row| row.get(0)).unwrap();
            texts.collect::<rusqlite::Result<_>>().unwrap()
        };
        assert_eq!(body, ["new words", "old words too"]);
        let hits = index.search("old words", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source_path, "/b.jsonl");
        let hits = index.search("ol", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source_path, "/b.jsonl");

        index.remove_source("codex", "/b.jsonl").unwrap();
        assert!(index.search("old words", None, 10).unwrap().is_empty());
        assert_eq!(index.stored_fingerprint("codex", "/b.jsonl").unwrap(), None);
        assert_eq!(content_rows(&index, a), [1, 1, 1]);
        assert_eq!(content_rows(&index, b), [0, 0, 0]);

        let keep: HashSet<(String, String)> = HashSet::new();
        index
            .retain_sources(
                &keep,
                &HashSet::from(["claude".into(), "codex".into()]),
                &HashSet::new(),
            )
            .unwrap();
        assert!(index.search("new words", None, 10).unwrap().is_empty());
        assert_eq!(content_rows(&index, a), [0, 0, 0]);
    }

    /// `PRAGMA table_info` 里每列的（名字、类型、NOT NULL、主键序号）
    fn columns(conn: &Connection, table: &str) -> Vec<(String, String, bool, i64)> {
        let mut stmt = conn
            .prepare("SELECT name, type, \"notnull\", pk FROM pragma_table_info(?1)")
            .unwrap();
        let columns = stmt
            .query_map([table], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap();
        columns.collect::<rusqlite::Result<_>>().unwrap()
    }

    #[test]
    fn schema_v7_stores_body_once_and_indexes_normalized_first() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        let version: i64 = index
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 7);

        let messages = vec![
            SessionMessage::from_blocks("user", None, vec![SessionBlock::text("Deploy 代理 ΟΣ")]),
            SessionMessage {
                role: "tool".into(),
                content: "工具输出".into(),
                ..SessionMessage::default()
            },
            SessionMessage::from_blocks("assistant", None, vec![SessionBlock::text("Done 完成")]),
        ];
        index
            .replace_source("codex", "/a.jsonl", fp(1), &message_rows(&messages))
            .unwrap();
        let id = source_id(&index, "/a.jsonl");

        // 正文只在 message_body 里存一份：每条消息一行，带角色，原文不做大小写折叠
        let body: Vec<(i64, String, String)> = {
            let mut stmt = index
                .conn
                .prepare("SELECT id, role, text FROM message_body ORDER BY id")
                .unwrap();
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap();
            rows.collect::<rusqlite::Result<_>>().unwrap()
        };
        assert_eq!(
            body,
            [
                (id << ROW_SHIFT, "user".into(), "Deploy 代理 ΟΣ".into()),
                (
                    (id << ROW_SHIFT) + 2,
                    "assistant".into(),
                    "Done 完成".into()
                ),
            ]
        );

        // message_text 是 contentless 表，只有 normalized 一列（被索引列就是首列）
        assert_eq!(
            columns(&index.conn, "message_text"),
            [("normalized".into(), String::new(), false, 0)]
        );
        let tables: HashSet<String> = {
            let mut stmt = index
                .conn
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
                .unwrap();
            let names = stmt.query_map([], |row| row.get(0)).unwrap();
            names.collect::<rusqlite::Result<_>>().unwrap()
        };
        for shadow in ["message_text_content", "message_short_content"] {
            assert!(!tables.contains(shadow), "{shadow} must not exist");
        }
        let stored: Vec<Option<String>> = {
            let mut stmt = index
                .conn
                .prepare("SELECT normalized FROM message_text ORDER BY rowid")
                .unwrap();
            let rows = stmt.query_map([], |row| row.get(0)).unwrap();
            rows.collect::<rusqlite::Result<_>>().unwrap()
        };
        assert_eq!(stored, [None, None], "contentless FTS keeps no text");
        // 三张正文表的 rowid 一致
        for table in ["message_text", "message_short"] {
            let rowids: Vec<i64> = {
                let mut stmt = index
                    .conn
                    .prepare(&format!("SELECT rowid FROM {table} ORDER BY rowid"))
                    .unwrap();
                let rows = stmt.query_map([], |row| row.get(0)).unwrap();
                rows.collect::<rusqlite::Result<_>>().unwrap()
            };
            assert_eq!(rowids, [id << ROW_SHIFT, (id << ROW_SHIFT) + 2], "{table}");
        }

        // 搜索仍按 normalized 匹配，摘录来自 message_body 的原文
        let hits = index.search("deploy 代理 ος", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippets[0].text, "Deploy 代理 ΟΣ");
        let hits = index.search("完成", None, 10).unwrap();
        assert_eq!(hits[0].snippets[0].message_index, 2);
        assert_eq!(hits[0].snippets[0].text, "Done 完成");

        // 其余各表的列与 spec「设计 1」一致
        let column = |name: &str, ty: &str, not_null: bool, pk: i64| {
            (name.to_string(), ty.to_string(), not_null, pk)
        };
        assert_eq!(
            columns(&index.conn, "message_body"),
            [
                column("id", "INTEGER", false, 1),
                column("role", "TEXT", true, 0),
                column("text", "TEXT", true, 0),
            ]
        );
        assert_eq!(
            columns(&index.conn, "indexed_sources"),
            [
                column("id", "INTEGER", false, 1),
                column("provider_id", "TEXT", true, 0),
                column("source_path", "TEXT", true, 0),
                column("modified_ns", "INTEGER", false, 0),
                column("len", "INTEGER", true, 0),
                column("parent_path", "TEXT", false, 0),
                column("agent", "TEXT", false, 0),
            ]
        );
        assert_eq!(
            columns(&index.conn, "session_meta"),
            [
                column("provider_id", "TEXT", true, 1),
                column("session_id", "TEXT", true, 2),
                column("source_path", "TEXT", true, 3),
                column("title", "TEXT", false, 0),
                column("summary", "TEXT", false, 0),
                column("project_dir", "TEXT", false, 0),
                column("created_at", "INTEGER", false, 0),
                column("last_active_at", "INTEGER", false, 0),
                column("resume_command", "TEXT", false, 0),
                column("list_modified_ns", "INTEGER", false, 0),
                column("list_len", "INTEGER", false, 0),
            ]
        );
        assert_eq!(
            columns(&index.conn, "index_state"),
            [
                column("key", "TEXT", true, 1),
                column("value", "INTEGER", true, 0),
            ]
        );
        let source_path_default: Option<String> = index
            .conn
            .query_row(
                "SELECT dflt_value FROM pragma_table_info('session_meta')
                 WHERE name = 'source_path'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(source_path_default.as_deref(), Some("''"));
        let indexes: Vec<(String, String)> = {
            let mut stmt = index
                .conn
                .prepare(
                    "SELECT name, sql FROM sqlite_master
                     WHERE type = 'index' AND tbl_name = 'session_meta' AND sql IS NOT NULL
                     ORDER BY name",
                )
                .unwrap();
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap();
            rows.collect::<rusqlite::Result<_>>().unwrap()
        };
        assert_eq!(indexes.len(), 2);
        assert_eq!(indexes[0].0, "session_meta_active");
        assert!(indexes[0].1.contains("(last_active_at DESC)"));
        assert_eq!(indexes[1].0, "session_meta_source");
        assert!(indexes[1].1.contains("(provider_id, source_path)"));
        for (table, without_rowid) in [("session_meta", true), ("index_state", true)] {
            let sql: String = index
                .conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE name = ?1",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(sql.contains("WITHOUT ROWID"), without_rowid, "{table}");
        }
    }

    // ── 每个范围一组表（spec「设计 4」，D81–D83）──────────────────────────────

    /// 主来源的行：正文行按下标、角色 user；工具行带下标、角色 assistant
    fn main_rows(text: &[&str], tool: &[(usize, &str)]) -> SourceRows {
        SourceRows::Main {
            text: rows(text),
            tool: tool
                .iter()
                .map(|(index, text)| MessageRow {
                    index: *index,
                    role: "assistant",
                    text: text.to_string(),
                })
                .collect(),
        }
    }

    fn child_rows(parent_path: &str, agent: &str, text: &[&str]) -> SourceRows {
        SourceRows::Child {
            parent_path: parent_path.into(),
            agent: agent.into(),
            text: rows(text),
        }
    }

    /// 一个来源在九张正文表里各有几行：按 text、tool、agent 分组，组内按 body、text、short
    fn group_rows(index: &SessionIndex, source_id: i64) -> [[i64; 3]; 3] {
        TABLE_GROUPS.map(|group| {
            [group.body, group.text, group.short].map(|table| {
                index
                    .conn
                    .query_row(
                        &format!("SELECT count(*) FROM {table} WHERE rowid >= ?1 AND rowid < ?2"),
                        params![source_id << ROW_SHIFT, (source_id + 1) << ROW_SHIFT],
                        |row| row.get(0),
                    )
                    .unwrap()
            })
        })
    }

    /// 九张正文表各有几行，排列同 [`group_rows`]
    fn group_counts(conn: &Connection) -> [[i64; 3]; 3] {
        TABLE_GROUPS.map(|group| {
            [group.body, group.text, group.short]
                .map(|table| count(conn, &format!("SELECT count(*) FROM {table}")))
        })
    }

    fn rowids(conn: &Connection, table: &str) -> Vec<i64> {
        let mut stmt = conn
            .prepare(&format!("SELECT rowid FROM {table} ORDER BY rowid"))
            .unwrap();
        let ids = stmt.query_map([], |row| row.get(0)).unwrap();
        ids.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn bodies(conn: &Connection, table: &str) -> Vec<(i64, String, String)> {
        let mut stmt = conn
            .prepare(&format!("SELECT id, role, text FROM {table} ORDER BY id"))
            .unwrap();
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn parent_of(index: &SessionIndex, source_path: &str) -> (Option<String>, Option<String>) {
        index
            .conn
            .query_row(
                "SELECT parent_path, agent FROM indexed_sources WHERE source_path = ?1",
                [source_path],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    fn tool_call(id: &str, raw_name: &str, title: &str) -> SessionBlock {
        SessionBlock::ToolCall {
            id: id.into(),
            raw_name: raw_name.into(),
            kind: crate::session_manager::model::ToolKind::Other,
            title: title.into(),
            detail: None,
            server: None,
            input_preview: String::new(),
            input_total_len: 0,
            input_full: None,
            diff: None,
            by_user: false,
        }
    }

    #[test]
    fn schema_v7_has_one_table_group_per_scope() {
        let index = SessionIndex::open_in_memory().unwrap();
        assert_eq!(format_version(&index.conn).unwrap(), 7);
        assert_eq!(INDEX_VERSION, 7);
        let sql_of = |name: &str| -> Option<String> {
            index
                .conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [name],
                    |row| row.get(0),
                )
                .optional()
                .unwrap()
        };
        let mut tables = 0;
        for group in TABLE_GROUPS {
            for (table, base) in [
                (group.body, TEXT_TABLES.body),
                (group.text, TEXT_TABLES.text),
                (group.short, TEXT_TABLES.short),
            ] {
                // 定义与 message_* 只差表名
                let sql = sql_of(table).unwrap_or_else(|| panic!("{table} is missing"));
                assert_eq!(sql, sql_of(base).unwrap().replace(base, table), "{table}");
                assert_eq!(columns(&index.conn, table), columns(&index.conn, base));
                // 属于正文索引：格式版本更低时删掉重建
                assert!(
                    SCHEMA
                        .iter()
                        .any(|known| known.name == table && known.content),
                    "{table}"
                );
                tables += 1;
            }
            // contentless：没有存原文的影子表
            for table in [group.text, group.short] {
                assert!(sql_of(&format!("{table}_content")).is_none(), "{table}");
            }
        }
        assert_eq!(tables, 9);
        assert_eq!(
            column_names(&index.conn, "indexed_sources"),
            [
                "id",
                "provider_id",
                "source_path",
                "modified_ns",
                "len",
                "parent_path",
                "agent"
            ]
        );
    }

    #[test]
    fn rows_are_routed_by_scope() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        let messages = vec![
            SessionMessage::from_blocks("user", None, vec![SessionBlock::text("text zero")]),
            SessionMessage::from_blocks(
                "assistant",
                None,
                vec![
                    SessionBlock::text("text one"),
                    tool_call("c1", "Bash", "cargo test routed"),
                ],
            ),
            SessionMessage::from_blocks(
                "assistant",
                None,
                vec![tool_call("c2", "Read", "/src/lib.rs")],
            ),
        ];
        index
            .write_source("claude", "/main.jsonl", fp(1), &SourceRows::main(&messages))
            .unwrap();
        let child_messages = vec![SessionMessage::from_blocks(
            "assistant",
            None,
            vec![
                SessionBlock::text("agent zero"),
                tool_call("c3", "Bash", "cargo build"),
            ],
        )];
        index
            .write_source(
                "claude",
                "/main/subagents/agent-a.jsonl",
                fp(1),
                &SourceRows::child("/main.jsonl", "agent-a", &child_messages),
            )
            .unwrap();
        let main = source_id(&index, "/main.jsonl");
        let child = source_id(&index, "/main/subagents/agent-a.jsonl");
        let id = |source: i64, message: i64| (source << ROW_SHIFT) + message;

        // 主来源：正文行只在 message_*，工具行只在 tool_*；子来源：正文行只在 agent_*，不产出工具行
        assert_eq!(group_rows(&index, main), [[2, 2, 2], [2, 2, 2], [0, 0, 0]]);
        assert_eq!(group_rows(&index, child), [[0, 0, 0], [0, 0, 0], [1, 1, 1]]);
        assert_eq!(
            bodies(&index.conn, "message_body"),
            [
                (id(main, 0), "user".into(), "text zero".into()),
                (id(main, 1), "assistant".into(), "text one".into()),
            ]
        );
        assert_eq!(
            bodies(&index.conn, "tool_body"),
            [
                (
                    id(main, 1),
                    "assistant".into(),
                    "[Bash] cargo test routed".into()
                ),
                (id(main, 2), "assistant".into(), "[Read] /src/lib.rs".into()),
            ]
        );
        assert_eq!(
            bodies(&index.conn, "agent_body"),
            [(id(child, 0), "assistant".into(), "agent zero".into())]
        );
        // 同一条消息的正文行与工具行 rowid 相同；每组里三张表的 rowid 一致
        assert!(rowids(&index.conn, "message_text").contains(&id(main, 1)));
        assert!(rowids(&index.conn, "tool_text").contains(&id(main, 1)));
        for group in TABLE_GROUPS {
            let ids = rowids(&index.conn, group.body);
            assert_eq!(rowids(&index.conn, group.text), ids, "{}", group.text);
            assert_eq!(rowids(&index.conn, group.short), ids, "{}", group.short);
        }
        // 各组的 FTS 表按 normalized 建了倒排
        for (table, query, expected) in [
            ("message_text", "TEXT ONE", vec![id(main, 1)]),
            ("tool_text", "cargo test routed", vec![id(main, 1)]),
            ("agent_text", "agent zero", vec![id(child, 0)]),
            ("tool_text", "agent zero", vec![]),
        ] {
            let found: Vec<i64> = {
                let mut stmt = index
                    .conn
                    .prepare(&format!(
                        "SELECT rowid FROM {table} WHERE {table} MATCH ?1 ORDER BY rowid"
                    ))
                    .unwrap();
                let ids = stmt
                    .query_map([match_expression(&query.to_lowercase())], |row| row.get(0))
                    .unwrap();
                ids.collect::<rusqlite::Result<_>>().unwrap()
            };
            assert_eq!(found, expected, "{table} {query}");
        }
        // 子来源记下父会话与 agent，主来源没有
        assert_eq!(parent_of(&index, "/main.jsonl"), (None, None));
        assert_eq!(
            parent_of(&index, "/main/subagents/agent-a.jsonl"),
            (Some("/main.jsonl".into()), Some("agent-a".into()))
        );
        // 搜索本卡不变：仍只搜正文
        assert_eq!(index.search("text one", None, 10).unwrap().len(), 1);
        assert!(index.search("cargo test", None, 10).unwrap().is_empty());
        assert!(index.search("agent zero", None, 10).unwrap().is_empty());
    }

    #[test]
    fn tool_short_index_only_holds_non_ascii_terms() {
        const TEXT: &str = "cargo 构建 ok失败";
        let mut index = SessionIndex::open_in_memory().unwrap();
        // 第二条工具行没有任何可收的词项
        index
            .write_source(
                "claude",
                "/main.jsonl",
                fp(1),
                &main_rows(&[TEXT], &[(0, TEXT), (1, "cargo test")]),
            )
            .unwrap();
        index
            .write_source(
                "claude",
                "/main/agent-a.jsonl",
                fp(1),
                &child_rows("/main.jsonl", "agent-a", &[TEXT]),
            )
            .unwrap();
        let holds = |index: &SessionIndex, table: &str, term: &str| -> bool {
            index
                .conn
                .query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE {table} MATCH ?1)"),
                    [short_query(term)],
                    |row| row.get(0),
                )
                .unwrap()
        };
        // 纯 ASCII 的一元、二元词项（含空格）只有工具行不收
        for term in ["c", "k", " ", "ca", "go", "o ", "ok"] {
            assert!(!holds(&index, "tool_short", term), "{term:?}");
            assert!(holds(&index, "message_short", term), "{term:?}");
            assert!(holds(&index, "agent_short", term), "{term:?}");
        }
        // 含非 ASCII 字符的都收，包括一个 ASCII 加一个中文
        for term in ["构", "败", "构建", "失败", " 构", "建 ", "k失"] {
            for table in ["tool_short", "message_short", "agent_short"] {
                assert!(holds(&index, table, term), "{table} {term:?}");
            }
        }

        // 没有词项的工具行也占一行，三张表一致；替换、删除来源后没有残留
        let main = source_id(&index, "/main.jsonl");
        assert_eq!(group_rows(&index, main), [[1; 3], [2; 3], [0; 3]]);
        index
            .write_source(
                "claude",
                "/main.jsonl",
                fp(2),
                &main_rows(&[], &[(4, "ls -la")]),
            )
            .unwrap();
        assert_eq!(group_rows(&index, main), [[0; 3], [1; 3], [0; 3]]);
        assert!(!holds(&index, "tool_short", "构建"));
        index.remove_source("claude", "/main.jsonl").unwrap();
        assert_eq!(group_rows(&index, main), [[0; 3]; 3]);
    }

    #[test]
    fn short_ascii_queries_skip_the_tool_scope() {
        const TEXT: &str = "run rg心跳 now";
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .write_source("claude", "/text.jsonl", fp(1), &main_rows(&[TEXT], &[]))
            .unwrap();
        index
            .write_source(
                "claude",
                "/tool.jsonl",
                fp(1),
                &main_rows(&[], &[(0, TEXT)]),
            )
            .unwrap();
        index
            .write_source(
                "claude",
                "/agent/agent-a.jsonl",
                fp(1),
                &child_rows("/agent.jsonl", "agent-a", &[TEXT]),
            )
            .unwrap();
        let scoped = |scopes: &[SearchScope]| SearchFilter {
            rank: SearchRank::Recent,
            scopes: scopes.to_vec(),
            ..SearchFilter::default()
        };
        let paths = |query: &str, scopes: &[SearchScope]| -> Vec<String> {
            let result = search_by(&index, query, &scoped(scopes), 10);
            let mut paths: Vec<String> =
                hit_paths(&result).into_iter().map(str::to_owned).collect();
            paths.sort_unstable();
            assert_eq!(result.total_sessions, paths.len(), "{query:?}");
            paths
        };
        let all = scoped(&SearchScope::ALL);

        // 判断用的是去掉首尾空白、折叠之后的查询（U+212A 折叠成 `k`）
        for query in ["rg", "RG", " rg ", "r", "g", "\u{212a}"] {
            assert_eq!(
                all.searched_scopes(query),
                [SearchScope::Text, SearchScope::Agent],
                "{query:?}"
            );
            assert!(scoped(&[SearchScope::Tool])
                .searched_scopes(query)
                .is_empty());
            assert!(paths(query, &[SearchScope::Tool]).is_empty(), "{query:?}");
        }
        for query in ["rg", "RG", " rg ", "r"] {
            assert_eq!(
                paths(query, &SearchScope::ALL),
                ["/agent.jsonl", "/text.jsonl"],
                "{query:?}"
            );
        }
        // 含中文的短查询、3 个字符以上的查询照常搜工具行
        for query in ["心跳", "心", "g心", "G心", "run"] {
            assert_eq!(all.searched_scopes(query), SearchScope::ALL, "{query:?}");
            assert_eq!(
                paths(query, &SearchScope::ALL),
                ["/agent.jsonl", "/text.jsonl", "/tool.jsonl"],
                "{query:?}"
            );
            assert_eq!(paths(query, &[SearchScope::Tool]), ["/tool.jsonl"]);
        }
        // GUI 用的默认条件只有正文，不受影响
        assert_eq!(
            SearchFilter::default().searched_scopes("rg"),
            [SearchScope::Text]
        );
        assert_eq!(index.search("rg", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn recent_rank_puts_sessions_with_text_matches_first() {
        const TEXT: &str = "needle 心跳";
        let mut index = SessionIndex::open_in_memory().unwrap();
        // 收录顺序、活跃时间与分档的顺序故意不同；活跃时间为 None 的不写元数据
        let sources: [(&str, SourceRows, Option<i64>); 7] = [
            ("/text-untimed", main_rows(&[TEXT], &[]), None),
            ("/text-old", main_rows(&[TEXT], &[]), Some(300)),
            ("/text-new", main_rows(&[TEXT], &[(1, TEXT)]), Some(500)),
            ("/tool-old", main_rows(&["other"], &[(1, TEXT)]), Some(400)),
            ("/tool-new", main_rows(&["other"], &[(1, TEXT)]), Some(900)),
            ("/agent", main_rows(&["other"], &[]), Some(800)),
            ("/agent/sub", child_rows("/agent", "agent-a", &[TEXT]), None),
        ];
        for (path, source, active) in sources {
            index.write_source("claude", path, fp(1), &source).unwrap();
            if active.is_some() {
                put_meta(&index.conn, "claude", path, path, None, None, active);
            }
        }
        let run = |query: &str, rank: SearchRank, scopes: &[SearchScope], limit: usize| {
            let filter = SearchFilter {
                rank,
                scopes: scopes.to_vec(),
                ..SearchFilter::default()
            };
            let result = search_by(&index, query, &filter, limit);
            assert_eq!(result.rank, SearchRank::Recent, "{query:?}");
            result
        };

        // 1–2 字查询即使请求 bm25 也按 recent，同样分档
        for (query, rank) in [
            ("needle", SearchRank::Recent),
            ("心跳", SearchRank::Bm25),
            ("心", SearchRank::Bm25),
        ] {
            // 正文有命中的在前（没有活跃时间的也在前一档），档内按活跃时间降序
            let all = run(query, rank, &SearchScope::ALL, 10);
            let expected = [
                "/text-new",
                "/text-old",
                "/text-untimed",
                "/tool-new",
                "/agent",
                "/tool-old",
            ];
            assert_eq!(hit_paths(&all), expected, "{query:?}");
            assert!(!all.truncated);

            // 截断在分档之后，统计仍覆盖全部会话
            for limit in [2, 4] {
                let top = run(query, rank, &SearchScope::ALL, limit);
                assert_eq!(hit_paths(&top), expected[..limit], "{query:?}");
                assert_eq!((top.total_sessions, top.text_sessions), (6, 3));
                assert_eq!(top.total_matches, 7);
                assert!(top.truncated);
            }

            // 只搜正文、或没搜正文时只有一档，就是按活跃时间降序
            let text = run(query, rank, &[SearchScope::Text], 10);
            assert_eq!(
                hit_paths(&text),
                ["/text-new", "/text-old", "/text-untimed"],
                "{query:?}"
            );
            let rest = run(query, rank, &[SearchScope::Tool, SearchScope::Agent], 10);
            assert_eq!(
                hit_paths(&rest),
                ["/tool-new", "/agent", "/text-new", "/tool-old"],
                "{query:?}"
            );
            assert_eq!(rest.text_sessions, 0);
        }
    }

    #[test]
    fn replace_and_remove_touch_every_table_group_of_one_source() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .write_source(
                "codex",
                "/a.jsonl",
                fp(1),
                &main_rows(
                    &["a text 0", "a text 1"],
                    &[(0, "[Bash] a tool 0"), (1, "[Bash] a tool 1")],
                ),
            )
            .unwrap();
        index
            .write_source(
                "codex",
                "/b.jsonl",
                fp(1),
                &main_rows(&["b text"], &[(0, "[Bash] b tool")]),
            )
            .unwrap();
        index
            .write_source(
                "codex",
                "/a/agent-x.jsonl",
                fp(1),
                &child_rows("/a.jsonl", "agent-x", &["x 0", "x 1", "x 2"]),
            )
            .unwrap();
        let a = source_id(&index, "/a.jsonl");
        let b = source_id(&index, "/b.jsonl");
        let x = source_id(&index, "/a/agent-x.jsonl");
        const NONE: [i64; 3] = [0, 0, 0];
        assert_eq!(group_rows(&index, a), [[2, 2, 2], [2, 2, 2], NONE]);
        assert_eq!(group_rows(&index, b), [[1, 1, 1], [1, 1, 1], NONE]);
        assert_eq!(group_rows(&index, x), [NONE, NONE, [3, 3, 3]]);

        // 替换 /a：它在每组里的旧行一起换掉，指纹更新；/b 与子来源不动
        index
            .write_source(
                "codex",
                "/a.jsonl",
                fp(2),
                &main_rows(&["a new"], &[(3, "[Read] a new tool")]),
            )
            .unwrap();
        assert_eq!(
            index.stored_fingerprint("codex", "/a.jsonl").unwrap(),
            Some(fp(2))
        );
        assert_eq!(group_rows(&index, a), [[1, 1, 1], [1, 1, 1], NONE]);
        assert_eq!(
            bodies(&index.conn, "tool_body")
                .into_iter()
                .map(|(id, _, text)| (id, text))
                .collect::<Vec<_>>(),
            [
                ((a << ROW_SHIFT) + 3, "[Read] a new tool".to_string()),
                (b << ROW_SHIFT, "[Bash] b tool".to_string()),
            ]
        );
        assert_eq!(group_rows(&index, b), [[1, 1, 1], [1, 1, 1], NONE]);
        assert_eq!(group_rows(&index, x), [NONE, NONE, [3, 3, 3]]);

        // 只有正文行的旧入口也清掉这个来源的工具行
        index
            .replace_source("codex", "/b.jsonl", fp(2), &rows(&["b only text"]))
            .unwrap();
        assert_eq!(group_rows(&index, b), [[1, 1, 1], NONE, NONE]);
        assert_eq!(parent_of(&index, "/b.jsonl"), (None, None));

        // 替换子来源：只动它在 agent_* 里的行
        index
            .write_source(
                "codex",
                "/a/agent-x.jsonl",
                fp(2),
                &child_rows("/a.jsonl", "agent-x", &["x new"]),
            )
            .unwrap();
        assert_eq!(group_rows(&index, x), [NONE, NONE, [1, 1, 1]]);
        assert_eq!(group_rows(&index, a), [[1, 1, 1], [1, 1, 1], NONE]);
        assert_eq!(
            parent_of(&index, "/a/agent-x.jsonl"),
            (Some("/a.jsonl".into()), Some("agent-x".into()))
        );

        // 删除 /a：九张表里它的行都没了，指纹也没了；其他来源不变
        index.remove_source("codex", "/a.jsonl").unwrap();
        assert_eq!(index.stored_fingerprint("codex", "/a.jsonl").unwrap(), None);
        assert_eq!(group_rows(&index, a), [NONE, NONE, NONE]);
        assert_eq!(group_rows(&index, b), [[1, 1, 1], NONE, NONE]);
        assert_eq!(group_rows(&index, x), [NONE, NONE, [1, 1, 1]]);

        index.remove_source("codex", "/a/agent-x.jsonl").unwrap();
        assert_eq!(group_rows(&index, x), [NONE, NONE, NONE]);
        let keep: HashSet<(String, String)> = HashSet::new();
        index
            .retain_sources(&keep, &HashSet::from(["codex".into()]), &HashSet::new())
            .unwrap();
        assert_eq!(group_counts(&index.conn), [NONE, NONE, NONE]);
    }

    #[test]
    fn clear_rebuild_and_compact_cover_every_table_group() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let fill = |path: &Path| {
            let mut index = SessionIndex::open(path).unwrap();
            index
                .write_source(
                    "codex",
                    "/a.jsonl",
                    fp(1),
                    &main_rows(&["needle text"], &[(0, "[Bash] needle tool")]),
                )
                .unwrap();
            index
                .write_source(
                    "codex",
                    "/a/agent-x.jsonl",
                    fp(1),
                    &child_rows("/a.jsonl", "agent-x", &["needle agent"]),
                )
                .unwrap();
            set_state(&index.conn, schema::CONTENT_SYNCED_AT, 222);
            // 整理覆盖六张 FTS 表，不报错，也不丢行
            index.compact().unwrap();
            assert_eq!(group_counts(&index.conn), [[1, 1, 1]; 3]);
        };
        const EMPTY: [[i64; 3]; 3] = [[0, 0, 0]; 3];

        // 清空正文
        fill(&path);
        clear_in(
            &Mutex::new(None),
            &IndexStatus::default().into(),
            &path,
            APP_ACCESS,
        )
        .unwrap();
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(group_counts(&conn), EMPTY);
        assert_eq!(count(&conn, "SELECT count(*) FROM indexed_sources"), 0);
        assert_eq!(state(&conn, schema::CONTENT_SYNCED_AT), None);
        drop(conn);

        // 格式重建（格式版本更低）
        fill(&path);
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", INDEX_VERSION - 1)
            .unwrap();
        let index = SessionIndex::open(&path).unwrap();
        assert_eq!(format_version(&index.conn).unwrap(), INDEX_VERSION);
        assert_eq!(group_counts(&index.conn), EMPTY);
        assert_eq!(
            count(&index.conn, "SELECT count(*) FROM indexed_sources"),
            0
        );
        assert!(schema::missing(&index.conn, SCHEMA).unwrap().is_empty());
        drop(index);

        // 损坏后的库内重建：删掉全部表，按当前格式建回九张空表
        fill(&path);
        rebuild_in_place(&path).unwrap();
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(format_version(&conn).unwrap(), INDEX_VERSION);
        assert!(schema::missing(&conn, SCHEMA).unwrap().is_empty());
        assert_eq!(group_counts(&conn), EMPTY);
        assert_eq!(count(&conn, "SELECT count(*) FROM indexed_sources"), 0);
    }

    #[test]
    fn reopening_a_v6_index_rebuilds_content_and_keeps_meta() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        // 一个 v6 的库：表结构与 v7 相同，三个范围都有数据，工具行是按旧规则遮的
        {
            let conn = Connection::open(&path).unwrap();
            for table in SCHEMA {
                conn.execute_batch(table.create).unwrap();
                for index in table.indexes {
                    conn.execute_batch(index.create).unwrap();
                }
            }
            conn.execute_batch(
                "INSERT INTO indexed_sources (id, provider_id, source_path, modified_ns, len)
                 VALUES (1, 'codex', '/a.jsonl', 1, 1);",
            )
            .unwrap();
            for scope in ["message", "tool", "agent"] {
                conn.execute_batch(&format!(
                    "INSERT INTO {scope}_body (id, role, text)
                     VALUES (16777216, 'tool', '密码：persisted-needle');
                     INSERT INTO {scope}_text (rowid, normalized)
                     VALUES (16777216, '密码：persisted-needle');
                     INSERT INTO {scope}_short (rowid, grams) VALUES (16777216, 'x');",
                ))
                .unwrap();
            }
            assert_eq!(group_counts(&conn), [[1, 1, 1]; 3]);
            insert_meta(&conn, "a", "First");
            insert_meta(&conn, "b", "Second");
            set_state(&conn, "app_heartbeat_at", 111);
            set_state(&conn, "future_key", 7);
            set_state(&conn, schema::CONTENT_SYNCED_AT, 222);
            set_state(&conn, schema::CONTENT_SKIPPED_SOURCES, 3);
            conn.pragma_update(None, "user_version", 6).unwrap();
        }
        // 只读：按「未建立」处理，不改动
        assert!(matches!(
            search_as(&Mutex::new(None), &path, Access::ReadOnly, "needle"),
            Err(IndexError::NotBuilt)
        ));
        assert_eq!(version_of(&path), 6);

        // 有写入权：升到 v7，正文表清空并按 v7 重建；session_meta 与无关的 key 保留
        let mut index = SessionIndex::open(&path).unwrap();
        assert_eq!(format_version(&index.conn).unwrap(), 7);
        assert!(schema::missing(&index.conn, SCHEMA).unwrap().is_empty());
        assert_eq!(count(&index.conn, "SELECT count(*) FROM session_meta"), 2);
        assert_eq!(
            meta_titles(&index.conn),
            [
                ("a".into(), Some("First".into())),
                ("b".into(), Some("Second".into()))
            ]
        );
        assert_eq!(
            count(&index.conn, "SELECT count(*) FROM indexed_sources"),
            0
        );
        assert_eq!(group_counts(&index.conn), [[0, 0, 0]; 3]);
        assert_eq!(state(&index.conn, schema::CONTENT_SYNCED_AT), None);
        assert_eq!(state(&index.conn, schema::CONTENT_SKIPPED_SOURCES), None);
        assert_eq!(state(&index.conn, "app_heartbeat_at"), Some(111));
        assert_eq!(state(&index.conn, "future_key"), Some(7));
        assert!(column_names(&index.conn, "indexed_sources").contains(&"parent_path".into()));
        // 之后照常按 v7 写入
        index
            .write_source(
                "codex",
                "/a/agent-x.jsonl",
                fp(1),
                &child_rows("/a.jsonl", "agent-x", &["needle again"]),
            )
            .unwrap();
        assert_eq!(group_counts(&index.conn)[2], [1, 1, 1]);
    }

    #[cfg(unix)]
    #[test]
    fn index_files_are_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let loosen = |path: &Path| {
            fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let lock = index_lock::lock_path(&path);

        // 新建的库文件与锁库都是 0600；SQLite 的 -wal 沿用库文件的权限
        let mut index = SessionIndex::open(&path).unwrap();
        index
            .write_source("codex", "/a.jsonl", fp(1), &main_rows(&["private"], &[]))
            .unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&lock), 0o600);
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        let wal = PathBuf::from(wal);
        if wal.exists() {
            assert_eq!(mode(&wal), 0o600);
        }
        drop(index);

        // 已存在、权限更宽的文件：打开写连接时收紧库文件，取租约时收紧锁库
        loosen(&path);
        loosen(&lock);
        let index = SessionIndex::open(&path).unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(
            mode(&lock),
            0o644,
            "an up-to-date index takes no lease on open"
        );
        let lease = lease_for(&path, APP_ACCESS).unwrap();
        assert_eq!(mode(&lock), 0o600);
        drop(lease);
        drop(index);

        // 只读路径不改权限
        loosen(&path);
        drop(SessionIndex::open_reader(&path).unwrap());
        assert_eq!(mode(&path), 0o644);
    }

    // ── 两层版本策略、库内清空与损坏恢复（spec「设计 4」）──────────────────

    /// 取租约只等 100ms 的写入权，用来验证「取不到租约就不做」
    const SHORT_WAIT: Access = Access::Writer {
        lease_wait: Duration::from_millis(100),
    };

    /// 另一个进程持有的写入租约：直接取锁库，不经过本进程的共享登记
    fn foreign_lease(path: &Path) -> WriterLease {
        WriterLease::acquire(&index_lock::lock_path(path), Duration::ZERO)
            .unwrap()
            .expect("the lease is free")
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn state(conn: &Connection, key: &str) -> Option<i64> {
        conn.query_row(
            "SELECT value FROM index_state WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
    }

    fn set_state(conn: &Connection, key: &str, value: i64) {
        conn.execute(
            "INSERT INTO index_state (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .unwrap();
    }

    fn insert_meta(conn: &Connection, session_id: &str, title: &str) {
        conn.execute(
            "INSERT INTO session_meta (provider_id, session_id, source_path, title)
             VALUES ('codex', ?1, ?2, ?3)",
            params![session_id, format!("/{session_id}.jsonl"), title],
        )
        .unwrap();
    }

    fn meta_titles(conn: &Connection) -> Vec<(String, Option<String>)> {
        let mut stmt = conn
            .prepare("SELECT session_id, title FROM session_meta ORDER BY session_id")
            .unwrap();
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn version_of(path: &Path) -> i64 {
        format_version(&SessionIndex::open_reader(path).unwrap().conn).unwrap()
    }

    fn column_names(conn: &Connection, table: &str) -> Vec<String> {
        columns(conn, table).into_iter().map(|c| c.0).collect()
    }

    /// 四张正文表各有几行
    fn content_counts(conn: &Connection) -> [i64; 4] {
        [
            "SELECT count(*) FROM indexed_sources",
            "SELECT count(*) FROM message_body",
            "SELECT count(*) FROM message_text",
            "SELECT count(*) FROM message_short",
        ]
        .map(|sql| count(conn, sql))
    }

    /// 库文件的身份：在原处重建时不变，删掉重建后改变（只在 Unix 上可比较）
    #[cfg(unix)]
    fn file_id(path: &Path) -> Option<u64> {
        use std::os::unix::fs::MetadataExt;
        Some(fs::metadata(path).unwrap().ino())
    }

    #[cfg(not(unix))]
    fn file_id(_path: &Path) -> Option<u64> {
        None
    }

    fn search_as(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        access: Access,
        query: &str,
    ) -> Result<ContentSearchResult, IndexError> {
        app_search(
            slot,
            path,
            || true,
            access,
            query,
            &SearchFilter::default(),
            10,
            &SearchTask::default(),
        )
    }

    /// 写一份带正文、元数据、心跳与 content_synced_at 的索引，然后关闭
    fn populated_index(path: &Path) {
        let mut index = SessionIndex::open(path).unwrap();
        index
            .replace_source("codex", "/a.jsonl", fp(1), &rows(&["persisted needle"]))
            .unwrap();
        insert_meta(&index.conn, "a", "First");
        set_state(&index.conn, "app_heartbeat_at", 111);
        set_state(&index.conn, schema::CONTENT_SYNCED_AT, 222);
    }

    #[test]
    fn a_newer_format_is_refused_before_scanning() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let scans = Cell::new(0);
        let scan = || scans.set(scans.get() + 1);

        // 库还不存在、当前格式、已损坏：照常扫描
        scan_unless_newer(&path, scan).unwrap();
        drop(SessionIndex::open(&path).unwrap());
        scan_unless_newer(&path, scan).unwrap();
        let broken = dir.path().join("broken.db");
        fs::write(&broken, b"not a database".repeat(100)).unwrap();
        scan_unless_newer(&broken, scan).unwrap();
        assert_eq!(scans.get(), 3);

        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", INDEX_VERSION + 1)
            .unwrap();
        assert!(matches!(
            scan_unless_newer(&path, scan),
            Err(IndexError::Newer { .. })
        ));
        assert_eq!(scans.get(), 3, "no scan for a newer format");
    }

    #[test]
    fn opening_a_newer_format_refuses_reads_and_writes_and_keeps_its_data() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        populated_index(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", INDEX_VERSION + 1)
                .unwrap();
            conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
        }
        let before = fs::read(&path).unwrap();
        let is_newer = |error: &IndexError| {
            matches!(
                error,
                IndexError::Newer { found, supported }
                    if *found == INDEX_VERSION + 1 && *supported == INDEX_VERSION
            )
        };

        let slot = Mutex::new(None);
        let write = with_index_access(
            &slot,
            &path,
            || true,
            APP_ACCESS,
            |index| index.replace_source("codex", "/b.jsonl", fp(1), &rows(&["new text"])),
        );
        assert!(is_newer(&write.unwrap_err()));
        assert!(slot.lock_recover().is_none());
        for access in [APP_ACCESS, Access::ReadOnly] {
            assert!(is_newer(
                &search_as(&slot, &path, access, "needle").unwrap_err()
            ));
            assert!(is_newer(
                &search_as(&slot, &path, access, "ne").unwrap_err()
            ));
        }
        assert!(is_newer(
            &clear_in(&slot, &IndexStatus::default().into(), &path, APP_ACCESS).unwrap_err()
        ));
        assert!(is_newer(
            &clear_leftover_content_in(
                &slot,
                &IndexStatus::default().into(),
                &path,
                || false,
                APP_ACCESS
            )
            .unwrap_err()
        ));
        assert!(is_newer(&SessionIndex::open(&path).err().unwrap()));
        // GUI 拿到的文字说明了原因
        let message = with_index_in(&slot, &path, || true, |_| Ok(())).unwrap_err();
        assert!(message.contains("newer version"), "{message}");

        // 库里的一切原样保留：文件逐字节不变（连日志模式都没改）
        assert_eq!(fs::read(&path).unwrap(), before);
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(format_version(&conn).unwrap(), INDEX_VERSION + 1);
        assert_eq!(content_counts(&conn), [1, 1, 1, 1]);
        assert_eq!(meta_titles(&conn), [("a".into(), Some("First".into()))]);
        assert_eq!(state(&conn, schema::CONTENT_SYNCED_AT), Some(222));
    }

    #[test]
    fn reopening_with_an_older_format_rebuilds_content_and_keeps_meta() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        populated_index(&path);
        {
            let conn = Connection::open(&path).unwrap();
            set_state(&conn, "future_key", 7);
            conn.pragma_update(None, "user_version", INDEX_VERSION - 1)
                .unwrap();
        }
        let slot = Mutex::new(None);

        // 没有写入权：按「未建立」处理，什么都不改
        assert!(matches!(
            search_as(&slot, &path, Access::ReadOnly, "needle"),
            Err(IndexError::NotBuilt)
        ));
        assert!(matches!(
            with_index_access(&slot, &path, || true, Access::ReadOnly, |_| Ok(())),
            Err(IndexError::ReadOnly)
        ));
        // 有写入权但取不到租约：不重建
        let held = foreign_lease(&path);
        assert!(matches!(
            with_index_access(&slot, &path, || true, SHORT_WAIT, |_| Ok(())),
            Err(IndexError::Busy)
        ));
        drop(held);
        assert_eq!(version_of(&path), INDEX_VERSION - 1);
        assert_eq!(
            content_counts(&SessionIndex::open_reader(&path).unwrap().conn),
            [1, 1, 1, 1]
        );

        // 持租约重建：正文清空、格式版本写上；元数据与库内状态保留，只删 content_synced_at
        let index = SessionIndex::open(&path).unwrap();
        assert_eq!(format_version(&index.conn).unwrap(), INDEX_VERSION);
        assert!(index.search("persisted", None, 10).unwrap().is_empty());
        assert_eq!(index.stored_fingerprint("codex", "/a.jsonl").unwrap(), None);
        assert_eq!(content_counts(&index.conn), [0, 0, 0, 0]);
        assert_eq!(
            meta_titles(&index.conn),
            [("a".into(), Some("First".into()))]
        );
        assert_eq!(state(&index.conn, "app_heartbeat_at"), Some(111));
        assert_eq!(state(&index.conn, "future_key"), Some(7));
        assert_eq!(state(&index.conn, schema::CONTENT_SYNCED_AT), None);
    }

    #[test]
    fn unknown_columns_tables_and_keys_are_ignored_and_preserved() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        populated_index(&path);
        // 更新的程序在同一格式版本下加了列、表、key
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "ALTER TABLE session_meta ADD COLUMN pinned INTEGER;
                 UPDATE session_meta SET pinned = 7;
                 ALTER TABLE indexed_sources ADD COLUMN origin TEXT;
                 UPDATE indexed_sources SET origin = 'newer program';
                 CREATE TABLE future_table (note TEXT);
                 INSERT INTO future_table (note) VALUES ('kept');",
            )
            .unwrap();
            set_state(&conn, "future_key", 42);
        }
        let unknown_survives = |conn: &Connection| {
            assert_eq!(format_version(conn).unwrap(), INDEX_VERSION);
            assert_eq!(count(conn, "SELECT pinned FROM session_meta"), 7);
            assert_eq!(meta_titles(conn), [("a".into(), Some("First".into()))]);
            assert!(column_names(conn, "indexed_sources").contains(&"origin".into()));
            assert_eq!(
                conn.query_row("SELECT note FROM future_table", [], |row| row
                    .get::<_, String>(0))
                    .unwrap(),
                "kept"
            );
            assert_eq!(state(conn, "future_key"), Some(42));
            assert_eq!(state(conn, "app_heartbeat_at"), Some(111));
        };

        // 同步：更新已有来源只改已知列，新来源照常插入
        let slot = Mutex::new(None);
        with_index_access(
            &slot,
            &path,
            || true,
            APP_ACCESS,
            |index| {
                index.replace_source("codex", "/a.jsonl", fp(2), &rows(&["updated needle"]))?;
                index.replace_source("codex", "/b.jsonl", fp(1), &rows(&["second needle"]))?;
                unknown_survives(&index.conn);
                let origins: Vec<Option<String>> = {
                    let mut stmt = index
                        .conn
                        .prepare("SELECT origin FROM indexed_sources ORDER BY source_path")?;
                    let rows = stmt.query_map([], |row| row.get(0))?;
                    rows.collect::<rusqlite::Result<_>>()?
                };
                assert_eq!(origins, [Some("newer program".into()), None]);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            search_as(&slot, &path, APP_ACCESS, "needle")
                .unwrap()
                .hits
                .len(),
            2
        );

        // 清空正文：陌生内容都还在
        clear_in(&slot, &IndexStatus::default().into(), &path, APP_ACCESS).unwrap();
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(content_counts(&conn), [0, 0, 0, 0]);
        unknown_survives(&conn);
        drop(conn);

        // 重新打开（检测已知列）也不碰陌生内容
        let index = SessionIndex::open(&path).unwrap();
        unknown_survives(&index.conn);
    }

    /// 测试专用的「已知列」清单：模拟一个更新的程序，它在 session_meta 上多认识两列、
    /// 多认识一张带索引的表
    fn newer_schema() -> Vec<KnownTable> {
        let leak = |columns: Vec<schema::KnownColumn>| -> &'static [schema::KnownColumn] {
            Box::leak(columns.into_boxed_slice())
        };
        let mut tables: Vec<KnownTable> = SCHEMA.to_vec();
        let meta = tables
            .iter_mut()
            .find(|table| table.name == "session_meta")
            .unwrap();
        let mut columns = meta.columns.to_vec();
        columns.push(schema::KnownColumn {
            name: "pinned",
            definition: "INTEGER NOT NULL DEFAULT 0",
            default: "0",
        });
        columns.push(schema::KnownColumn {
            name: "branch",
            definition: "TEXT",
            default: "NULL",
        });
        meta.columns = leak(columns);
        tables.push(KnownTable {
            name: "session_tag",
            create: "CREATE TABLE IF NOT EXISTS session_tag (
                 session_id TEXT NOT NULL,
                 tag TEXT NOT NULL
             );",
            columns: leak(vec![
                schema::KnownColumn {
                    name: "session_id",
                    definition: "TEXT NOT NULL",
                    default: "NULL",
                },
                schema::KnownColumn {
                    name: "tag",
                    definition: "TEXT NOT NULL",
                    default: "NULL",
                },
            ]),
            indexes: Box::leak(Box::new([schema::KnownIndex {
                name: "session_tag_by_tag",
                create: "CREATE INDEX IF NOT EXISTS session_tag_by_tag ON session_tag (tag);",
            }])),
            content: false,
        });
        tables
    }

    #[test]
    fn missing_known_columns_are_added_on_write_open() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        populated_index(&path);
        let newer = newer_schema();
        let body_ids = |conn: &Connection| -> String {
            conn.query_row("SELECT group_concat(id) FROM message_body", [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        let original_columns = column_names(
            &SessionIndex::open_reader(&path).unwrap().conn,
            "session_meta",
        );

        // 什么都不缺时不需要租约：别的进程持着租约也能照常打开
        let held = foreign_lease(&path);
        SessionIndex::open_with(&path, SCHEMA, SHORT_WAIT).unwrap();
        // 缺列要持租约才补；取不到就不补
        assert!(matches!(
            SessionIndex::open_with(&path, &newer, SHORT_WAIT),
            Err(IndexError::Busy)
        ));
        drop(held);
        assert!(matches!(
            SessionIndex::open_with(&path, &newer, Access::ReadOnly),
            Err(IndexError::ReadOnly)
        ));
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(column_names(&conn, "session_meta"), original_columns);
        assert!(!schema::table_exists(&conn, "session_tag").unwrap());
        let ids_before = body_ids(&conn);
        drop(conn);

        let index = SessionIndex::open_with(&path, &newer, APP_ACCESS).unwrap();
        let mut expected = original_columns.clone();
        expected.extend(["pinned".to_string(), "branch".to_string()]);
        assert_eq!(column_names(&index.conn, "session_meta"), expected);
        assert_eq!(
            index
                .conn
                .query_row(
                    "SELECT title, pinned, branch FROM session_meta WHERE session_id = 'a'",
                    [],
                    |row| Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, Option<String>>(2)?
                    )),
                )
                .unwrap(),
            ("First".into(), 0, None)
        );
        assert!(schema::table_exists(&index.conn, "session_tag").unwrap());
        assert_eq!(
            count(
                &index.conn,
                "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'session_tag_by_tag'"
            ),
            1
        );
        assert!(schema::missing(&index.conn, &newer).unwrap().is_empty());
        // 格式版本不变，正文没有被重建
        assert_eq!(format_version(&index.conn).unwrap(), INDEX_VERSION);
        assert_eq!(body_ids(&index.conn), ids_before);
        assert_eq!(
            index.stored_fingerprint("codex", "/a.jsonl").unwrap(),
            Some(fp(1))
        );
        assert_eq!(index.search("persisted", None, 10).unwrap().len(), 1);
        assert_eq!(state(&index.conn, schema::CONTENT_SYNCED_AT), Some(222));
        drop(index);

        // 补过的库在当前程序看来只是多了不认识的列与表，照常打开
        let index = SessionIndex::open(&path).unwrap();
        assert_eq!(index.search("persisted", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn reader_tolerates_missing_known_columns() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        populated_index(&path);
        let newer = newer_schema();
        let meta = newer.iter().find(|t| t.name == "session_meta").unwrap();
        let tags = newer.iter().find(|t| t.name == "session_tag").unwrap();

        // 只读连接（写连接全部关闭之后才打开）
        let reader = SessionIndex::open_reader(&path).unwrap();
        let list = schema::select_list(&reader.conn, meta).unwrap().unwrap();
        assert!(list.ends_with("0 AS pinned, NULL AS branch"), "{list}");
        let row: (String, String, Option<String>, i64, Option<String>) = reader
            .conn
            .query_row(
                &format!("SELECT {list} FROM session_meta WHERE session_id = 'a'"),
                [],
                |row| {
                    Ok((
                        row.get("session_id")?,
                        row.get("source_path")?,
                        row.get("title")?,
                        row.get("pinned")?,
                        row.get("branch")?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            ("a".into(), "/a.jsonl".into(), Some("First".into()), 0, None)
        );
        // 缺整张表时按「没有数据」处理
        assert_eq!(schema::select_list(&reader.conn, tags).unwrap(), None);
        // 只读路径的正文搜索也照常
        let slot = Mutex::new(None);
        let hits = search_as(&slot, &path, Access::ReadOnly, "needle")
            .unwrap()
            .hits;
        assert_eq!(hits.len(), 1);
        assert!(
            slot.lock_recover().is_none(),
            "no writer connection was opened"
        );
        // 读取没有改动库
        assert_eq!(column_names(&reader.conn, "session_meta").len(), 11);
        assert!(!schema::missing(&reader.conn, &newer).unwrap().is_empty());
    }

    #[test]
    fn clear_truncates_content_in_place_and_keeps_meta() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let status = Mutex::new(IndexStatus {
            running: true,
            processed: 1,
            total: 2,
        });
        // 库文件不存在时什么也不做，也不创建文件
        clear_in(&Mutex::new(None), &status, &path, APP_ACCESS).unwrap();
        assert!(!path.exists());

        populated_index(&path);
        let slot = Mutex::new(None);
        with_index_access(
            &slot,
            &path,
            || true,
            APP_ACCESS,
            |index| index.replace_source("codex", "/b.jsonl", fp(1), &rows(&["other 代理"])),
        )
        .unwrap();
        let id = file_id(&path);

        // 没有写入权或取不到租约：不清空
        assert!(matches!(
            clear_in(&slot, &status, &path, Access::ReadOnly),
            Err(IndexError::ReadOnly)
        ));
        let held = foreign_lease(&path);
        assert!(matches!(
            clear_in(&slot, &status, &path, SHORT_WAIT),
            Err(IndexError::Busy)
        ));
        drop(held);
        assert!(slot.lock_recover().is_some());
        assert_eq!(
            search_as(&slot, &path, APP_ACCESS, "needle")
                .unwrap()
                .hits
                .len(),
            1
        );

        *status.lock_recover() = IndexStatus {
            running: true,
            processed: 1,
            total: 2,
        };
        clear_in(&slot, &status, &path, APP_ACCESS).unwrap();
        assert!(slot.lock_recover().is_none());
        assert_eq!(*status.lock_recover(), IndexStatus::default());
        assert!(path.exists(), "clearing keeps the file");
        assert_eq!(file_id(&path), id, "the same file is truncated in place");
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(content_counts(&conn), [0, 0, 0, 0]);
        assert_eq!(meta_titles(&conn), [("a".into(), Some("First".into()))]);
        assert_eq!(state(&conn, "app_heartbeat_at"), Some(111));
        assert_eq!(state(&conn, schema::CONTENT_SYNCED_AT), None);
        assert_eq!(format_version(&conn).unwrap(), INDEX_VERSION);
        drop(conn);
        for query in ["needle", "代理", "代"] {
            assert!(search_as(&slot, &path, APP_ACCESS, query)
                .unwrap()
                .hits
                .is_empty());
        }
        // 清空后照常写入
        with_index_access(
            &slot,
            &path,
            || true,
            APP_ACCESS,
            |index| index.replace_source("codex", "/c.jsonl", fp(1), &rows(&["fresh needle"])),
        )
        .unwrap();
        assert_eq!(
            search_as(&slot, &path, APP_ACCESS, "needle")
                .unwrap()
                .hits
                .len(),
            1
        );
    }

    #[test]
    fn startup_clears_leftover_content_when_the_switch_is_off() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let status = Mutex::new(IndexStatus::default());
        let leftover = |enabled: bool| {
            clear_leftover_content_in(&slot, &status, &path, || enabled, APP_ACCESS).unwrap()
        };

        // 没有库文件：什么也不做，也不创建
        assert!(!leftover(false));
        assert!(!path.exists());

        populated_index(&path);
        // 开关开着：正文是正常的，不动
        assert!(!leftover(true));
        assert_eq!(
            content_counts(&SessionIndex::open_reader(&path).unwrap().conn),
            [1, 1, 1, 1]
        );
        // 开关关着而正文非空：清空一次；元数据和心跳保留
        assert!(leftover(false));
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(content_counts(&conn), [0, 0, 0, 0]);
        assert_eq!(meta_titles(&conn), [("a".into(), Some("First".into()))]);
        assert_eq!(state(&conn, "app_heartbeat_at"), Some(111));
        drop(conn);
        // 正文已经是空的：不再清空，也不需要写入权
        assert!(
            !clear_leftover_content_in(&slot, &status, &path, || false, Access::ReadOnly).unwrap()
        );

        // 旧格式留下的正文同样清掉（重建成当前格式）
        {
            let mut index = SessionIndex::open(&path).unwrap();
            index
                .replace_source("codex", "/old.jsonl", fp(1), &rows(&["old needle"]))
                .unwrap();
            index
                .conn
                .pragma_update(None, "user_version", INDEX_VERSION - 1)
                .unwrap();
        }
        assert!(leftover(false));
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(format_version(&conn).unwrap(), INDEX_VERSION);
        assert_eq!(content_counts(&conn), [0, 0, 0, 0]);
        assert_eq!(meta_titles(&conn), [("a".into(), Some("First".into()))]);
    }

    #[test]
    fn corrupt_index_is_rebuilt_in_place_and_file_is_removed_only_as_last_resort() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);

        // 1. 能打开、但 FTS 段损坏：先库内重建
        populated_index(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE message_text_data SET block = x'00' WHERE id > 10",
                [],
            )
            .unwrap();
            conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
        }
        let corrupt = fs::read(&path).unwrap();
        let id = file_id(&path);
        let slot = Mutex::new(None);
        // 没有写入权：只报错，文件原样保留
        let error = search_as(&slot, &path, Access::ReadOnly, "needle").unwrap_err();
        assert!(error.is_corruption(), "{error}");
        assert_eq!(fs::read(&path).unwrap(), corrupt);
        // 有写入权但取不到租约：同样只报错
        let held = foreign_lease(&path);
        let error = search_as(&slot, &path, SHORT_WAIT, "needle").unwrap_err();
        assert!(error.is_corruption(), "{error}");
        drop(held);
        assert!(slot.lock_recover().take().is_some());
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(content_counts(&conn), [1, 1, 1, 1]);
        assert_eq!(meta_titles(&conn).len(), 1);
        drop(conn);
        // 持租约：库内重建（删掉全部表后按当前格式重建），文件还是原来那个
        let error = search_as(&slot, &path, APP_ACCESS, "needle").unwrap_err();
        assert!(error.is_corruption(), "{error}");
        assert!(slot.lock_recover().is_none());
        assert!(path.exists());
        assert_eq!(file_id(&path), id, "rebuilt in place, not deleted");
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(format_version(&conn).unwrap(), INDEX_VERSION);
        assert_eq!(content_counts(&conn), [0, 0, 0, 0]);
        assert!(schema::missing(&conn, SCHEMA).unwrap().is_empty());
        drop(conn);
        assert!(search_as(&slot, &path, APP_ACCESS, "needle")
            .unwrap()
            .hits
            .is_empty());
        with_index_access(
            &slot,
            &path,
            || true,
            APP_ACCESS,
            |index| index.replace_source("codex", "/a.jsonl", fp(1), &rows(&["repaired needle"])),
        )
        .unwrap();
        assert_eq!(
            search_as(&slot, &path, APP_ACCESS, "needle")
                .unwrap()
                .hits
                .len(),
            1
        );
        *slot.lock_recover() = None;

        // 2. 文件已经不是数据库：库内重建做不到，持租约时才删除文件
        let garbage = b"this file is not a SQLite database at all".repeat(200);
        fs::write(&path, &garbage).unwrap();
        let garbage_id = file_id(&path);
        // 一直打开旧文件：否则删除后它的 inode 可能马上分给新文件，下面的比较就不成立
        #[cfg(unix)]
        let _garbage_file = fs::File::open(&path).unwrap();
        assert!(matches!(
            with_index_access(&slot, &path, || true, Access::ReadOnly, |_| Ok(())),
            Err(IndexError::ReadOnly)
        ));
        let error = search_as(&slot, &path, Access::ReadOnly, "needle").unwrap_err();
        assert!(error.is_corruption(), "{error}");
        let held = foreign_lease(&path);
        let error = with_index_access(&slot, &path, || true, SHORT_WAIT, |_| Ok(())).unwrap_err();
        assert!(error.is_corruption(), "{error}");
        let error = search_as(&slot, &path, SHORT_WAIT, "needle").unwrap_err();
        assert!(error.is_corruption(), "{error}");
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), garbage, "kept without the lease");
        assert!(slot.lock_recover().is_none());

        with_index_access(
            &slot,
            &path,
            || true,
            APP_ACCESS,
            |index| index.replace_source("codex", "/a.jsonl", fp(1), &rows(&["new needle"])),
        )
        .unwrap();
        if garbage_id.is_some() {
            assert_ne!(file_id(&path), garbage_id, "the unusable file was replaced");
        }
        assert_eq!(version_of(&path), INDEX_VERSION);
        assert_eq!(
            search_as(&slot, &path, APP_ACCESS, "needle")
                .unwrap()
                .hits
                .len(),
            1
        );

        // 非损坏类错误不删任何东西（见 non_corruption_errors_preserve_the_index、
        // search_reports_index_failures_instead_of_empty_hits）
    }

    #[test]
    fn first_match_char_offset_counts_original_characters() {
        assert_eq!(first_match_char_offset("abc", ""), None);
        assert_eq!(first_match_char_offset("abc", "zz"), None);
        assert_eq!(
            first_match_char_offset("xx BEGIN IMMEDIATE yy", "begin immediate"),
            Some(3)
        );
        assert_eq!(
            first_match_char_offset("前缀的关键词在这里", "关键词"),
            Some(3)
        );
        // İ 小写展开为两个字符，偏移仍按原文字符计
        assert_eq!(first_match_char_offset("İİİ target", "target"), Some(4));
    }

    #[test]
    fn query_words_split_fold_and_dedupe() {
        let words = |query: &str| query_words(query).map(|words| words.join("|"));
        // 半角、全角空格与换行都拆，首尾空白不算；标点是普通字符
        assert_eq!(
            words("  Foo\u{3000}重建\n\tbar "),
            Some("foo|重建|bar".into())
        );
        assert_eq!(words("foo - \"bar\""), Some("foo|-|\"bar\"".into()));
        // 大小写不同的重复词只留第一个，顺序不变；去重后只剩一个词仍然启用
        assert_eq!(words("B a b A c"), Some("b|a|c".into()));
        assert_eq!(words("ÉCOLE école"), Some("école".into()));
        // 只有一段（或没有）时不启用
        for query in ["foo", " foo\n", "搜索历史", "", " \u{3000}"] {
            assert_eq!(words(query), None, "{query:?}");
        }
        // 上限按去重后的个数算
        let numbered = |count: usize| {
            (0..count)
                .map(|i| format!("w{i}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let sixteen = query_words(&format!("{} W0 w1", numbered(16))).unwrap();
        assert_eq!(sixteen.len(), 16);
        assert_eq!(query_words(&numbered(17)), None);
    }

    #[test]
    fn first_match_char_offset_falls_back_to_the_words() {
        // 有整串时与只按整串找相同，哪怕前面有更短的一段
        assert_eq!(first_match_char_offset("ba xx a b", "a b"), Some(6));
        // 没有整串：最短一段的起点，一样短时取最靠前的
        assert_eq!(
            first_match_char_offset("foo .... bar .. foo", "foo bar"),
            Some(9)
        );
        assert_eq!(
            first_match_char_offset("x bar,foo,bar,foo", "foo bar"),
            Some(2)
        );
        // 词与自身重叠的出现处也算；一个词可以落在另一个词里面
        assert_eq!(first_match_char_offset("哈哈哈x", "x 哈哈"), Some(1));
        assert_eq!(first_match_char_offset("a xsearch", "sea search"), Some(3));
        // 小写展开不影响按原文字符计的位置
        assert_eq!(
            first_match_char_offset("İİ😀Target İX", "x target"),
            Some(3)
        );
        // 词不全：最先出现的那个词；一个都没有或超过 16 个词：没有
        assert_eq!(first_match_char_offset("..b..a", "a b zz"), Some(2));
        assert_eq!(first_match_char_offset("..b..a", "yy zz"), None);
        let many: Vec<String> = ('a'..='q').map(String::from).collect();
        assert_eq!(first_match_char_offset("..b..a", &many.join(" ")), None);
    }

    /// 与逐一比较全部组合的写法结果相同（文本小、字母少，重复与重叠都很多）
    #[test]
    fn tightest_span_matches_a_brute_force_search() {
        let words = ["aba", "b", "aa", "cab"];
        let mut seed = 7u32;
        for _ in 0..2_000 {
            let text: String = (0..14)
                .map(|_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    ['a', 'b', 'c'][(seed >> 16) as usize % 3]
                })
                .collect();
            let folded = FoldedText::new(&text);
            let occurrences: Vec<_> = words.iter().map(|word| folded.word_ranges(word)).collect();
            let brute = (1..=text.len())
                .flat_map(|len| (0..=text.len() - len).map(move |start| (start, start + len)))
                .find(|&(start, end)| words.iter().all(|word| text[start..end].contains(word)));
            assert_eq!(tightest_span(&occurrences), brute, "{text}");
        }
    }

    #[test]
    fn snippet_centers_on_the_match_and_collapses_whitespace() {
        let text = format!(
            "{}\n\n关键词 出现在这里{}",
            "前".repeat(50),
            "后".repeat(200)
        );
        let snippet = make_snippet(&text, "关键词");
        assert!(snippet.starts_with('…'));
        assert!(snippet.ends_with('…'));
        assert!(snippet.contains(" 关键词 出现在这里"));
        assert!(!snippet.contains('\n'));

        assert_eq!(make_snippet("Hello World", "world"), "Hello World");
        assert_eq!(make_snippet("short", "missing"), "short");
    }

    #[test]
    fn snippet_context_follows_the_filter() {
        let text = format!("{} needle {}", "a".repeat(600), "b".repeat(3000));
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source("codex", "/long.jsonl", fp(1), &rows(&[text.as_str()]))
            .unwrap();
        let snippet_for = |query: &str, chars: Option<usize>| {
            let mut filter = SearchFilter::default();
            if let Some(chars) = chars {
                filter.snippet_chars = chars;
            }
            let result = search_by(&index, query, &filter, 10);
            assert_eq!(result.hits.len(), 1, "query {query}");
            result.hits[0].snippets[0].clone()
        };
        let highlighted = |snippet: &ContentSnippet| -> Vec<String> {
            let units: Vec<u16> = snippet.text.encode_utf16().collect();
            snippet
                .highlights
                .iter()
                .map(|range| String::from_utf16(&units[range.start..range.end]).unwrap())
                .collect()
        };

        // 默认值的摘录与改动前（前 30、后 90）逐字节相同
        // 命中前 30 个字符是 29 个 a 和一个空格，命中后 90 个字符是一个空格和 89 个 b
        let expected = format!("…{} needle {}…", "a".repeat(29), "b".repeat(89));
        let default = snippet_for("needle", None);
        assert_eq!(default.text, expected);
        assert_eq!(
            default.highlights,
            vec![ContentHighlight { start: 31, end: 37 }]
        );
        assert_eq!(make_snippet(&text, "needle"), expected);
        assert_eq!(snippet_for("needle", Some(DEFAULT_SNIPPET_CHARS)), default);

        // 3 字以上走 trigram，2 字走短词索引
        for query in ["needle", "ne"] {
            let default = snippet_for(query, None);
            // n 为 400：前 100、后 300，比默认长，仍含命中词，高亮仍指向命中词
            let long = snippet_for(query, Some(400));
            assert!(long.text.chars().count() > default.text.chars().count());
            assert!(long.text.contains("needle"), "query {query}");
            assert_eq!(highlighted(&long), [query], "query {query}");
            assert_eq!(
                long.text,
                format!(
                    "…{} needle {}…",
                    "a".repeat(99),
                    // 命中后 300 个字符：命中词之后的余下字母、一个空格、其余是 b
                    "b".repeat(300 - ("needle".len() - query.len()) - 1)
                ),
                "query {query}"
            );
            // 超出范围按边界：10 按 40，5000 按 2000
            let short = snippet_for(query, Some(10));
            assert_eq!(
                short,
                snippet_for(query, Some(MIN_SNIPPET_CHARS)),
                "query {query}"
            );
            assert_eq!(
                short.text,
                make_highlighted_snippet(&text, query, MIN_SNIPPET_CHARS).0
            );
            assert!(short.text.chars().count() < default.text.chars().count());
            assert_eq!(highlighted(&short), [query], "query {query}");
            assert_eq!(
                snippet_for(query, Some(5000)),
                snippet_for(query, Some(MAX_SNIPPET_CHARS)),
                "query {query}"
            );
        }

        // 没有命中时从开头取 n 个字符
        assert_eq!(
            make_highlighted_snippet(&text, "missing", 400).0,
            format!("{}…", "a".repeat(400))
        );
    }

    #[test]
    fn short_postings_are_literal_and_follow_replacement_and_deletion() {
        let mut index = SessionIndex::open_in_memory().unwrap();
        index
            .replace_source(
                "codex",
                "/short",
                fp(1),
                &rows(&["代理 报错 路由 😀x 0% _ İ ΟΣ"]),
            )
            .unwrap();
        for query in [
            "代", "代理", "报错", "路由", "😀", "😀x", "0%", "_", "i", "ς",
        ] {
            assert_eq!(index.search(query, None, 10).unwrap().len(), 1, "{query}");
        }
        for query in ["理代", "%_", "x😀", "δ"] {
            assert!(index.search(query, None, 10).unwrap().is_empty());
        }
        index
            .replace_source("codex", "/short", fp(2), &rows(&["新词"]))
            .unwrap();
        assert!(index.search("代理", None, 10).unwrap().is_empty());
        assert_eq!(index.search("新词", None, 10).unwrap().len(), 1);
        index.remove_source("codex", "/short").unwrap();
        assert!(index.search("新词", None, 10).unwrap().is_empty());
    }

    #[test]
    fn wal_reader_searches_while_writer_holds_uncommitted_changes() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let mut writer = SessionIndex::open(&path).unwrap();
        writer
            .replace_source("codex", "/a", fp(1), &rows(&["代理 needle"]))
            .unwrap();
        let slot = Arc::new(Mutex::new(Some(writer)));
        let mut guard = slot.lock_recover();
        let writer = guard.as_mut().unwrap();
        let tx = writer.conn.transaction().unwrap();
        tx.execute("UPDATE indexed_sources SET source_path='/uncommitted'", [])
            .unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        let reader_slot = Arc::clone(&slot);
        let reader = std::thread::spawn(move || {
            let hits = search_in(&reader_slot, &path, || true, "代理", None, 10)
                .unwrap()
                .hits;
            assert_eq!(hits[0].source_path, "/a");
            send.send(()).unwrap();
        });
        let completed = recv.recv_timeout(std::time::Duration::from_secs(2));
        tx.rollback().unwrap();
        drop(guard);
        reader.join().unwrap();
        completed.expect("reader must finish before writer releases its transaction");
    }

    #[test]
    fn release_idle_connection_respects_locks_and_reopens_transparently() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let mut writer = SessionIndex::open(&path).unwrap();
        writer
            .replace_source("codex", "/idle-test", fp(1), &rows(&["idle needle"]))
            .unwrap();
        let lifetime = RwLock::new(());
        let slot = Mutex::new(Some(writer));
        let running = AtomicBool::new(true);

        // 后台同步仍在跑时不释放
        release_idle_connection_in(&lifetime, &slot, &running);
        assert!(slot.lock_recover().is_some());

        // 有活跃搜索读者持 lifetime 读锁时非阻塞跳过
        running.store(false, Ordering::SeqCst);
        let reader_guard = lifetime
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        release_idle_connection_in(&lifetime, &slot, &running);
        assert!(slot.lock_recover().is_some());
        drop(reader_guard);

        // 空闲且无读者时正常关闭常驻连接
        release_idle_connection_in(&lifetime, &slot, &running);
        assert!(slot.lock_recover().is_none());

        // 下一次搜索能够透明重开并命中既有索引
        let hits = search_in(&slot, &path, || true, "idle needle", None, 10)
            .unwrap()
            .hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source_path, "/idle-test");
        assert!(slot.lock_recover().is_some());
    }

    fn busy_error() -> rusqlite::Error {
        rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY), None)
    }

    #[test]
    fn write_transactions_begin_immediate() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let mut index = SessionIndex::open(&path).unwrap();
        index
            .replace_source("codex", "/a", fp(1), &rows(&["alpha"]))
            .unwrap();
        let other = SessionIndex::open(&path).unwrap();
        other.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        replace_source_rows(&other.conn, "codex", "/b", fp(1), &rows(&["beta"])).unwrap();

        // 不等锁时：在开始处失败，事务体一条语句都没执行，连接也没有停在事务里
        index.conn.busy_timeout(Duration::ZERO).unwrap();
        let mut ran = 0;
        let error = write_transaction(&index.conn, |_| {
            ran += 1;
            Ok(())
        })
        .unwrap_err();
        assert!(index_lock::is_busy(&error), "unexpected error: {error}");
        assert_eq!(ran, 0);
        assert!(index.conn.is_autocommit());
        // 替换、删除一个来源走同一个原语：同样拿不到写锁、什么也没改
        let error = index
            .replace_source("codex", "/a", fp(2), &rows(&["changed"]))
            .unwrap_err();
        assert!(index_lock::is_busy(&error), "unexpected error: {error}");
        let error = index.remove_source("codex", "/a").unwrap_err();
        assert!(index_lock::is_busy(&error), "unexpected error: {error}");
        assert!(index.conn.is_autocommit());
        assert_eq!(
            index.stored_fingerprint("codex", "/a").unwrap(),
            Some(fp(1))
        );

        // 正常等锁时：等对方提交后才开始，事务体执行一次，且看得到对方刚提交的数据
        index.conn.busy_timeout(WRITE_BUSY_TIMEOUT).unwrap();
        let committer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            other.conn.execute_batch("COMMIT").unwrap();
        });
        let mut ran = 0;
        let seen = write_transaction(&index.conn, |conn| {
            ran += 1;
            let seen: i64 =
                conn.query_row("SELECT count(*) FROM indexed_sources", [], |row| row.get(0))?;
            replace_source_rows(conn, "codex", "/a", fp(2), &rows(&["changed"]))?;
            Ok(seen)
        })
        .unwrap();
        committer.join().unwrap();
        assert_eq!(ran, 1);
        assert_eq!(
            seen, 2,
            "the transaction starts after the other writer commits"
        );
        assert_eq!(
            index.stored_fingerprint("codex", "/a").unwrap(),
            Some(fp(2))
        );
        assert_eq!(index.search("beta", None, 10).unwrap().len(), 1);
        assert_eq!(index.search("changed", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn busy_retry_replays_the_whole_transaction_only() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let mut index = SessionIndex::open(&path).unwrap();
        index
            .replace_source("codex", "/a", fp(1), &rows(&["old text"]))
            .unwrap();
        index
            .replace_source("codex", "/other", fp(1), &rows(&["other text"]))
            .unwrap();

        // 第一次尝试把整个事务体做完才遇到 BUSY：回滚后整体重来，结果与只做一次相同
        let mut attempts = 0;
        index
            .idempotent_write(|conn| {
                attempts += 1;
                replace_source_rows(conn, "codex", "/a", fp(2), &rows(&["new one", "new two"]))?;
                if attempts == 1 {
                    Err(busy_error())
                } else {
                    Ok(())
                }
            })
            .unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(content_rows(&index, source_id(&index, "/a")), [2, 2, 2]);
        assert!(index.search("old", None, 10).unwrap().is_empty());
        assert_eq!(index.search("new", None, 10).unwrap().len(), 1);
        assert_eq!(
            index.stored_fingerprint("codex", "/a").unwrap(),
            Some(fp(2))
        );
        assert_eq!(content_rows(&index, source_id(&index, "/other")), [1, 1, 1]);

        // 非 BUSY 错误不重试
        let mut attempts = 0;
        let error = index
            .idempotent_write(|_| {
                attempts += 1;
                Err::<(), _>(rusqlite::Error::QueryReturnedNoRows)
            })
            .unwrap_err();
        assert_eq!(attempts, 1);
        assert!(matches!(error, rusqlite::Error::QueryReturnedNoRows));

        // 一直 BUSY：最多重试 3 次，之后返回 BUSY 原样
        let mut attempts = 0;
        let error = index
            .idempotent_write(|_| {
                attempts += 1;
                Err::<(), _>(busy_error())
            })
            .unwrap_err();
        assert_eq!(attempts, 1 + BUSY_RETRY_DELAYS.len());
        assert!(index_lock::is_busy(&error));

        // 另一个连接一直持有写锁：每次尝试都在开头等满 1 秒，在总预算内放弃，数据不变
        let blocker = Connection::open(&path).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let started = Instant::now();
        let error = index
            .replace_source("codex", "/a", fp(3), &rows(&["blocked"]))
            .unwrap_err();
        let elapsed = started.elapsed();
        blocker.execute_batch("ROLLBACK").unwrap();
        assert!(index_lock::is_busy(&error), "unexpected error: {error}");
        assert!(
            elapsed >= Duration::from_secs(3),
            "gave up after {elapsed:?}"
        );
        assert!(
            elapsed <= BUSY_RETRY_BUDGET + Duration::from_millis(500),
            "gave up after {elapsed:?}"
        );
        assert!(index.conn.is_autocommit());
        assert_eq!(
            index.stored_fingerprint("codex", "/a").unwrap(),
            Some(fp(2))
        );
        assert!(index.search("blocked", None, 10).unwrap().is_empty());
    }

    #[test]
    fn rollback_failure_does_not_mask_the_primary_error() {
        let index = SessionIndex::open_in_memory().unwrap();
        let conn = &index.conn;
        let probe = "INSERT INTO index_state (key, value) VALUES ('probe', 1)";
        let failing_work = |conn: &Connection| -> rusqlite::Result<()> {
            conn.execute(probe, [])?;
            conn.execute("INSERT INTO no_such_table (x) VALUES (1)", [])?;
            Ok(())
        };

        // 回滚本身失败：返回的仍是事务体的错误，回滚错误只进日志
        let mut ran = 0;
        let error = write_transaction_with(
            conn,
            |conn| {
                ran += 1;
                failing_work(conn)
            },
            |_| {
                Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
                    Some("injected rollback failure".into()),
                ))
            },
        )
        .unwrap_err();
        assert_eq!(ran, 1);
        assert!(error.to_string().contains("no_such_table"), "{error}");
        assert!(!error.to_string().contains("injected"), "{error}");
        // 注入的回滚没有真正执行，事务还开着，由测试收尾
        assert!(!conn.is_autocommit());
        conn.execute_batch("ROLLBACK").unwrap();

        // 真实回滚：原始错误照样返回，事务里已执行的写入全部撤销
        let error = write_transaction(conn, failing_work).unwrap_err();
        assert!(error.to_string().contains("no_such_table"), "{error}");
        assert!(conn.is_autocommit());
        let probes: i64 = conn
            .query_row(
                "SELECT count(*) FROM index_state WHERE key = 'probe'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(probes, 0);

        // 事务已经不在了就不再回滚
        let error = write_transaction_with(
            conn,
            |conn| {
                conn.execute_batch("ROLLBACK")?;
                Err::<(), _>(rusqlite::Error::QueryReturnedNoRows)
            },
            |_| panic!("an inactive transaction must not be rolled back"),
        )
        .unwrap_err();
        assert!(matches!(error, rusqlite::Error::QueryReturnedNoRows));
        assert!(conn.is_autocommit());
    }

    #[test]
    fn stuck_write_transaction_discards_the_cached_connection() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let generation = || {
            slot.lock_recover()
                .as_ref()
                .map(|index: &SessionIndex| Arc::clone(&index.generation))
        };

        // 写事务失败，回滚也失败：原始错误照常返回，常驻连接被丢弃
        with_index_in(
            &slot,
            &path,
            || true,
            |index| index.replace_source("codex", "/kept", fp(1), &rows(&["kept text"])),
        )
        .unwrap();
        let first = generation().expect("the writer connection is cached");
        let error = with_index_in(
            &slot,
            &path,
            || true,
            |index| {
                write_transaction_with(
                    &index.conn,
                    |conn| {
                        replace_source_rows(conn, "codex", "/lost", fp(1), &rows(&["lost text"]))?;
                        conn.execute("INSERT INTO no_such_table (x) VALUES (1)", [])?;
                        Ok(())
                    },
                    |_| {
                        Err(rusqlite::Error::SqliteFailure(
                            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
                            Some("injected rollback failure".into()),
                        ))
                    },
                )
            },
        )
        .unwrap_err();
        assert!(error.contains("no_such_table"), "{error}");
        assert!(!error.contains("injected"), "{error}");
        assert!(
            slot.lock_recover().is_none(),
            "the stuck connection is dropped"
        );

        // 下一次写入透明地换上新连接并成功；未提交的改动随旧连接关闭而撤销
        with_index_in(
            &slot,
            &path,
            || true,
            |index| index.replace_source("codex", "/next", fp(1), &rows(&["next text"])),
        )
        .unwrap();
        let second = generation().expect("a fresh connection is cached");
        assert!(!Arc::ptr_eq(&first, &second));
        let found = |query: &str| {
            with_index_in(
                &slot,
                &path,
                || true,
                |index| Ok(index.search(query, None, 10)?.len()),
            )
            .unwrap()
        };
        assert_eq!(found("next"), 1);
        assert_eq!(found("kept"), 1);
        assert_eq!(found("lost"), 0);

        // 连接直接停在事务里（不经过事务原语）同样被丢弃
        let error = with_index_in(
            &slot,
            &path,
            || true,
            |index| {
                index.conn.execute_batch("BEGIN IMMEDIATE")?;
                Err::<(), _>(rusqlite::Error::QueryReturnedNoRows)
            },
        )
        .unwrap_err();
        assert!(error.contains("Query returned no rows"), "{error}");
        assert!(slot.lock_recover().is_none());
        with_index_in(
            &slot,
            &path,
            || true,
            |index| index.remove_source("codex", "/next"),
        )
        .unwrap();
        assert!(!Arc::ptr_eq(&second, &generation().unwrap()));
        assert_eq!(found("next"), 0);

        // 正常结束的写入不会丢弃连接
        let third = generation().unwrap();
        with_index_in(
            &slot,
            &path,
            || true,
            |index| index.remove_source("codex", "/kept"),
        )
        .unwrap();
        assert!(Arc::ptr_eq(&third, &generation().unwrap()));
    }

    #[test]
    fn second_sync_is_deferred_while_the_lease_is_held() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let lock = index_lock::lock_path(&dir.path().join(INDEX_FILE));
        let wait = Duration::from_millis(200);
        // start_sync 在起线程前已把 running 置为 true
        let running = AtomicBool::new(true);
        let rerun = AtomicBool::new(false);
        let mut rounds = 0;

        // 另一个进程持有租约：等满上限后不跑这一轮、不报成功，留下「还需要同步」的标记
        let held = WriterLease::acquire(&lock, Duration::ZERO)
            .unwrap()
            .unwrap();
        let started = Instant::now();
        sync_loop(&running, &rerun, || run_leased(&lock, wait, || rounds += 1));
        assert!(started.elapsed() >= wait);
        assert_eq!(rounds, 0, "no round may run without the lease");
        assert!(
            rerun.load(Ordering::SeqCst),
            "the pending sync is remembered"
        );
        assert!(!running.load(Ordering::SeqCst));

        // 租约释放后，下一次触发跑完一轮（整轮都持有租约）并清掉标记
        drop(held);
        running.store(true, Ordering::SeqCst);
        sync_loop(&running, &rerun, || {
            run_leased(&lock, wait, || {
                rounds += 1;
                assert!(
                    WriterLease::acquire(&lock, Duration::ZERO)
                        .unwrap()
                        .is_none(),
                    "the lease is held for the whole round"
                );
            })
        });
        assert_eq!(rounds, 1);
        assert!(!rerun.load(Ordering::SeqCst));
        assert!(!running.load(Ordering::SeqCst));
        assert!(WriterLease::acquire(&lock, Duration::ZERO)
            .unwrap()
            .is_some());
    }

    // ── 写入归属下的同步：让出、截止时间、后台定时触发（spec「设计 4」）────────

    /// 一次扫描：codex 下的若干会话，每个会话一个来源 `/<id>.jsonl`；不算完整扫描，
    /// 所以不会删除别的来源
    fn scan_of(ids: &[&str]) -> crate::session_manager::SessionScan {
        crate::session_manager::SessionScan {
            sessions: ids
                .iter()
                .map(|id| crate::session_manager::SessionMeta {
                    provider_id: "codex".into(),
                    session_id: (*id).into(),
                    title: None,
                    summary: None,
                    project_dir: None,
                    created_at: None,
                    last_active_at: None,
                    source_path: Some(format!("/{id}.jsonl")),
                    resume_command: None,
                })
                .collect(),
            complete_providers: HashSet::new(),
        }
    }

    /// 测试用的解析并发：4 个工作线程，预算与同步相同。一批的时长为 0，批量模式里也是每个来源
    /// 写完就提交，比指纹的替身因此可以自己去取索引槽；测按批提交的用例另给时长
    const TEST_LIMITS: ParseLimits = ParseLimits {
        workers: 4,
        budget: PARSE_BUDGET_BYTES,
        batch_span: Duration::ZERO,
        batch_bytes: BATCH_BYTES,
    };

    /// 交给工作线程解析的 [`Checked::Changed`]，大小取指纹里的长度
    fn changed<'p>(
        fingerprint: StoredFingerprint,
        parse: impl FnOnce() -> Result<SourceRows, String> + Send + 'p,
    ) -> Checked<'p> {
        Checked::Changed(ParseJob {
            fingerprint,
            size: u64::try_from(fingerprint.len).unwrap_or(0),
            on_worker: true,
            parse: Box::new(parse),
        })
    }

    fn stored_in(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        provider_id: &str,
        source_path: &str,
    ) -> Option<StoredFingerprint> {
        with_open_index(
            slot,
            path,
            APP_ACCESS,
            || Ok(()),
            |index| index.stored_fingerprint(provider_id, source_path),
        )
        .unwrap()
    }

    /// 不经过工作线程一步走完一个来源：比指纹的结果按同步用的 [`run_parse`] 解析、
    /// [`write_parsed`] 写入
    #[cfg(unix)]
    fn sync_one(
        checked: Checked<'_>,
        write: impl FnOnce(StoredFingerprint, &SourceRows) -> Result<(), String>,
    ) -> SourceSync {
        match checked {
            Checked::Unchanged => SourceSync::Unchanged,
            Checked::Skipped => SourceSync::Skipped,
            Checked::Changed(job) => {
                let fingerprint = job.fingerprint;
                write_parsed(run_parse(job.parse), |rows| write(fingerprint, &rows))
            }
        }
    }

    /// 持有写入租约跑一轮 [`sync_round_in`]。还没收录过的来源交给工作线程解析（正文含来源路径），
    /// 每写入一个来源后、提交之前调用 `after(第几次写入, 连接)`。返回本轮结果与真正收录过的来源。
    fn leased_round(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        ids: &[&str],
        interrupts: &Interrupts,
        mut after: impl FnMut(usize, &Connection),
    ) -> (SyncReport, Vec<String>) {
        let mut indexed = Vec::new();
        let mut count = 0;
        let report = leased_round_with(
            slot,
            path,
            &|| true,
            ids,
            &mut |provider_id, source_path| {
                if stored_in(slot, path, provider_id, source_path).is_some() {
                    return Checked::Unchanged;
                }
                let text = format!("needle in {source_path}");
                changed(fp(1), move || {
                    Ok(SourceRows::Main {
                        text: rows(&[text.as_str()]),
                        tool: Vec::new(),
                    })
                })
            },
            &mut |conn, provider_id, source_path, fingerprint, source_rows| {
                count += 1;
                write_source_rows(conn, provider_id, source_path, fingerprint, source_rows)?;
                indexed.push(source_path.to_string());
                after(count, conn);
                Ok(())
            },
            &mut || interrupts.check(),
        );
        (report, indexed)
    }

    /// 持有写入租约跑一轮 [`sync_round_in`]，比指纹、写库与来源之间的检查由调用方给出。
    /// 返回本轮结果，并确认这一轮之后租约已释放。
    fn leased_round_with<'p>(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        is_enabled: &dyn Fn() -> bool,
        ids: &[&str],
        check: &mut dyn FnMut(&str, &str) -> Checked<'p>,
        write: &mut WriteOne<'_>,
        interrupt: &mut dyn FnMut() -> Option<Interrupt>,
    ) -> SyncReport {
        leased_round_scan(
            slot,
            path,
            is_enabled,
            scan_of(ids),
            check,
            write,
            interrupt,
        )
    }

    fn leased_round_scan<'p>(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        is_enabled: &dyn Fn() -> bool,
        scan: crate::session_manager::SessionScan,
        check: &mut dyn FnMut(&str, &str) -> Checked<'p>,
        write: &mut WriteOne<'_>,
        interrupt: &mut dyn FnMut() -> Option<Interrupt>,
    ) -> SyncReport {
        leased_round_children(
            slot,
            path,
            is_enabled,
            scan,
            Default::default(),
            &mut |provider_id, source_path, _, _| check(provider_id, source_path),
            write,
            interrupt,
        )
    }

    /// [`leased_round_scan`]，另给出本轮的子来源；`check` 对子来源另收到
    /// `(父会话的 source_path, agent)`，还有库里存的指纹
    #[allow(clippy::too_many_arguments)]
    fn leased_round_children<'p>(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        is_enabled: &dyn Fn() -> bool,
        scan: crate::session_manager::SessionScan,
        children: crate::session_manager::children::ChildDiscovery,
        check: &mut CheckOne<'_, 'p>,
        write: &mut WriteOne<'_>,
        interrupt: &mut dyn FnMut() -> Option<Interrupt>,
    ) -> SyncReport {
        leased_round_limited(
            slot,
            path,
            is_enabled,
            scan,
            children,
            TEST_LIMITS,
            check,
            write,
            interrupt,
        )
    }

    /// [`leased_round_children`]，解析并发与一批的时长由调用方给出
    #[allow(clippy::too_many_arguments)]
    fn leased_round_limited<'p>(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        is_enabled: &dyn Fn() -> bool,
        scan: crate::session_manager::SessionScan,
        children: crate::session_manager::children::ChildDiscovery,
        limits: ParseLimits,
        check: &mut CheckOne<'_, 'p>,
        write: &mut WriteOne<'_>,
        interrupt: &mut dyn FnMut() -> Option<Interrupt>,
    ) -> SyncReport {
        let mut report = None;
        let lock = index_lock::lock_path(path);
        let outcome = run_leased(&lock, Duration::ZERO, || {
            report = Some(sync_round_in(
                slot,
                path,
                is_enabled,
                scan,
                children,
                limits,
                check,
                write,
                interrupt,
                &|_| {},
            ));
        });
        assert_eq!(outcome, SyncOutcome::Completed);
        // 无论怎么结束，这一轮之后租约都已释放
        assert!(
            WriterLease::acquire(&lock, Duration::ZERO)
                .unwrap()
                .is_some(),
            "the lease is released after the round"
        );
        report.unwrap().unwrap()
    }

    fn synced_at(path: &Path) -> Option<i64> {
        state(
            &SessionIndex::open_reader(path).unwrap().conn,
            schema::CONTENT_SYNCED_AT,
        )
    }

    fn indexed_sources_of(path: &Path) -> Vec<String> {
        let conn = SessionIndex::open_reader(path).unwrap().conn;
        let mut stmt = conn
            .prepare("SELECT source_path FROM indexed_sources ORDER BY source_path")
            .unwrap();
        let rows = stmt.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    #[test]
    fn sync_yields_between_sources_when_a_heartbeat_appears() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let ids = ["s1", "s2", "s3", "s4"];
        let heartbeat = || super::super::ownership::now_ms();

        // 非 GUI 的同步：处理第 2 个来源时 GUI 启动并写了心跳，处理完它就停下。
        // 时钟每次检查前进一个读取间隔，使每次检查都读心跳
        let mut interrupts = Interrupts::new(&path, true, None);
        let now = Cell::new(Instant::now());
        interrupts.clock = Box::new(move || {
            now.set(now.get() + HEARTBEAT_READ_INTERVAL);
            now.get()
        });
        let (report, indexed) = leased_round(&slot, &path, &ids, &interrupts, |n, conn| {
            if n == 2 {
                set_state(conn, "app_heartbeat_at", heartbeat());
            }
        });
        assert_eq!(report.end, SyncEnd::Yielded);
        assert_eq!((report.processed, report.changed, report.total), (2, 2, 4));
        assert_eq!(indexed, ["/s1.jsonl", "/s2.jsonl"]);
        // 已写入的来源保留，同步完成时间不更新
        assert_eq!(indexed_sources_of(&path), ["/s1.jsonl", "/s2.jsonl"]);
        assert_eq!(synced_at(&path), None);

        // 心跳一直新鲜：非 GUI 的同步一个来源也不处理
        let (report, indexed) = leased_round(&slot, &path, &ids, &interrupts, |_, _| {});
        assert_eq!(report.end, SyncEnd::Yielded);
        assert_eq!(report.processed, 0);
        assert!(indexed.is_empty());

        // GUI 自己的同步不看心跳：接着把剩下的做完，并记下完成时间
        let before = heartbeat();
        let gui = Interrupts::new(&path, false, None);
        let (report, indexed) = leased_round(&slot, &path, &ids, &gui, |_, _| {});
        assert_eq!(report.end, SyncEnd::Completed);
        assert_eq!((report.processed, report.changed), (4, 2));
        assert_eq!(indexed, ["/s3.jsonl", "/s4.jsonl"]);
        assert!(synced_at(&path).is_some_and(|at| at >= before));
    }

    #[test]
    fn heartbeat_reads_are_rate_limited() {
        let start = Instant::now();
        let now = std::rc::Rc::new(Cell::new(start));
        let reads = std::rc::Rc::new(Cell::new(0));
        let fresh = std::rc::Rc::new(Cell::new(false));
        let interrupts = |yield_to_app, deadline| {
            let mut interrupts = Interrupts::new(Path::new("unused"), yield_to_app, deadline);
            let (now, reads, fresh) = (now.clone(), reads.clone(), fresh.clone());
            interrupts.clock = Box::new(move || now.get());
            interrupts.heartbeat_is_fresh = Box::new(move |_| {
                reads.set(reads.get() + 1);
                fresh.get()
            });
            interrupts
        };
        let at = |millis| now.set(start + Duration::from_millis(millis));

        // 第一次检查一定读；500 ms 内不再读，其间出现的心跳也看不到
        let cli = interrupts(true, None);
        assert_eq!(cli.check(), None);
        assert_eq!(reads.get(), 1);
        fresh.set(true);
        for millis in [0, 1, 250, 499] {
            at(millis);
            assert_eq!(cli.check(), None);
        }
        assert_eq!(reads.get(), 1);
        // 满 500 ms 再读一次，间隔从这次读取起重新计
        at(500);
        assert_eq!(cli.check(), Some(Interrupt::Yield));
        assert_eq!(reads.get(), 2);
        at(999);
        assert_eq!(cli.check(), None);
        assert_eq!(reads.get(), 2);
        at(1000);
        assert_eq!(cli.check(), Some(Interrupt::Yield));
        assert_eq!(reads.get(), 3);

        // 截止时间每次检查都生效，不受读心跳的间隔限制
        fresh.set(false);
        at(0);
        let timed = interrupts(true, Some(start + Duration::from_millis(100)));
        assert_eq!(timed.check(), None);
        at(100);
        assert_eq!(timed.check(), Some(Interrupt::Deadline));
        assert_eq!(timed.check(), Some(Interrupt::Deadline));
        assert_eq!(reads.get(), 4);

        // 本进程是 GUI：从不读心跳
        fresh.set(true);
        let gui = interrupts(false, None);
        for millis in [0, 500, 5000] {
            at(millis);
            assert_eq!(gui.check(), None);
        }
        assert_eq!(reads.get(), 4);
    }

    #[test]
    fn sync_with_deadline_stops_between_sources_and_keeps_progress() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let ids = ["s1", "s2", "s3", "s4"];

        // 第一个来源处理得比截止时间还久：它本身不被打断，处理完就停下
        let deadline = Instant::now() + Duration::from_millis(500);
        let interrupts = Interrupts::new(&path, true, Some(deadline));
        let (report, indexed) = leased_round(&slot, &path, &ids, &interrupts, |n, _| {
            if n == 1 {
                std::thread::sleep(Duration::from_millis(700));
            }
        });
        assert!(Instant::now() >= deadline);
        assert_eq!(report.end, SyncEnd::TimedOut);
        assert_eq!((report.processed, report.changed, report.total), (1, 1, 4));
        assert_eq!(indexed, ["/s1.jsonl"]);
        assert_eq!(indexed_sources_of(&path), ["/s1.jsonl"]);
        assert_eq!(synced_at(&path), None, "an unfinished round is not a sync");
        assert_eq!(
            search_in(&slot, &path, || true, "needle", None, 10)
                .unwrap()
                .hits
                .len(),
            1,
            "what was written before the deadline is searchable"
        );

        // 下一轮接着做：已收录的来源按指纹跳过，只收录剩下的，完成后记下完成时间
        let interrupts = Interrupts::new(&path, true, None);
        let (report, indexed) = leased_round(&slot, &path, &ids, &interrupts, |_, _| {});
        assert_eq!(report.end, SyncEnd::Completed);
        assert_eq!((report.processed, report.changed), (4, 3));
        assert_eq!(indexed, ["/s2.jsonl", "/s3.jsonl", "/s4.jsonl"]);
        assert!(synced_at(&path).is_some());
    }

    fn skipped_sources_of(path: &Path) -> Option<i64> {
        state(
            &SessionIndex::open_reader(path).unwrap().conn,
            schema::CONTENT_SKIPPED_SOURCES,
        )
    }

    /// 按指纹 `fp(1)` 比指纹：已收录报 [`Checked::Unchanged`]，否则交给工作线程，正文由
    /// `load(source_path)` 给出
    fn check_loaded(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        provider_id: &str,
        source_path: &str,
        load: fn(&str) -> Result<Vec<SessionMessage>, String>,
    ) -> Checked<'static> {
        if stored_in(slot, path, provider_id, source_path) == Some(fp(1)) {
            return Checked::Unchanged;
        }
        let source_path = source_path.to_string();
        changed(fp(1), move || {
            load(&source_path).map(|messages| SourceRows::main(&messages))
        })
    }

    fn body_of(source_path: &str) -> Result<Vec<SessionMessage>, String> {
        Ok(vec![SessionMessage::from_blocks(
            "user",
            None,
            vec![SessionBlock::text(format!("needle in {source_path}"))],
        )])
    }

    #[test]
    fn sync_counts_skipped_sources_and_persists_the_count() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let ids = ["s1", "outside", "unreadable", "s4"];

        // 第一轮：/outside.jsonl 不在 Codex 的会话目录下，来源校验不通过；
        // /unreadable.jsonl 读取失败。两者都跳过，其余照常收录，这一轮仍算完整结束
        let mut revisions = super::super::search_revision::SqliteRevisions::default();
        let before = super::super::ownership::now_ms();
        let report = leased_round_with(
            &slot,
            &path,
            &|| true,
            &ids,
            &mut |provider_id, source_path| match source_path {
                "/outside.jsonl" => {
                    check_source(provider_id, source_path, None, None, &mut revisions)
                }
                "/unreadable.jsonl" => check_loaded(&slot, &path, provider_id, source_path, |_| {
                    Err("temporary read failure".into())
                }),
                _ => check_loaded(&slot, &path, provider_id, source_path, body_of),
            },
            &mut write_source_rows,
            &mut || None,
        );
        assert_eq!(report.end, SyncEnd::Completed);
        assert_eq!(
            (
                report.processed,
                report.changed,
                report.skipped,
                report.total
            ),
            (4, 2, 2, 4)
        );
        let first_synced = synced_at(&path).unwrap();
        assert!(first_synced >= before);
        assert_eq!(skipped_sources_of(&path), Some(2));
        // 被跳过的来源指纹不更新，下一轮照常重试
        assert_eq!(indexed_sources_of(&path), ["/s1.jsonl", "/s4.jsonl"]);

        // 第二轮：全部成功。已收录的按指纹不动，上一轮跳过的这次收录，存的跳过数变回 0
        let report = leased_round_with(
            &slot,
            &path,
            &|| true,
            &ids,
            &mut |provider_id, source_path| {
                check_loaded(&slot, &path, provider_id, source_path, body_of)
            },
            &mut write_source_rows,
            &mut || None,
        );
        assert_eq!(report.end, SyncEnd::Completed);
        assert_eq!(
            (
                report.processed,
                report.changed,
                report.skipped,
                report.total
            ),
            (4, 2, 0, 4)
        );
        assert!(synced_at(&path).unwrap() >= first_synced);
        assert_eq!(skipped_sources_of(&path), Some(0));
        assert_eq!(
            indexed_sources_of(&path),
            [
                "/outside.jsonl",
                "/s1.jsonl",
                "/s4.jsonl",
                "/unreadable.jsonl"
            ]
        );

        // 写入失败同样算跳过
        assert_eq!(
            index_changed_source(
                None,
                fp(2),
                || body_of("/w.jsonl"),
                |_| Err("disk full".into())
            ),
            SourceSync::Skipped
        );
    }

    /// 扫描里除 `incomplete` 之外的来源都完整
    fn scan_incomplete(ids: &[&str], incomplete: &[&str]) -> crate::session_manager::SessionScan {
        let mut scan = scan_of(ids);
        scan.complete_providers = crate::session_manager::scanned_providers()
            .filter(|provider| !incomplete.contains(provider))
            .map(String::from)
            .collect();
        scan
    }

    fn incomplete_keys_of(path: &Path) -> Vec<String> {
        let conn = SessionIndex::open_reader(path).unwrap().conn;
        let mut stmt = conn
            .prepare(
                "SELECT key FROM index_state
                 WHERE substr(key, 1, 28) = 'content_incomplete_provider:' ORDER BY key",
            )
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn sync_records_incomplete_providers_and_clears_them_next_round() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let ids = ["s1", "s2"];
        let unchanged = &mut |_: &str, _: &str| Checked::Unchanged;
        let write = &mut write_source_rows;
        {
            let index = SessionIndex::open(&path).unwrap();
            set_state(&index.conn, "content_incomplete_providerX", 5);
            set_state(&index.conn, "some_future_key", 7);
        }
        let search = |access: Access| {
            search_filtered_in(
                &slot,
                &path,
                || true,
                access,
                "needle",
                &SearchFilter::default(),
                10,
                &SearchTask::default(),
            )
            .unwrap()
        };
        let strangers = |path: &Path| {
            let conn = SessionIndex::open_reader(path).unwrap().conn;
            (
                state(&conn, "content_incomplete_providerX"),
                state(&conn, "some_future_key"),
            )
        };

        // 第一轮：claude 与 pi 不完整
        let report = leased_round_scan(
            &slot,
            &path,
            &|| true,
            scan_incomplete(&ids, &["pi", "claude"]),
            unchanged,
            write,
            &mut || None,
        );
        assert_eq!(report.end, SyncEnd::Completed);
        assert_eq!(
            incomplete_keys_of(&path),
            [
                "content_incomplete_provider:claude",
                "content_incomplete_provider:pi"
            ]
        );
        for access in [Access::ReadOnly, APP_ACCESS] {
            assert_eq!(search(access).incomplete_providers, ["claude", "pi"]);
        }

        // 让出、超时、开关被关：不改这组 key
        for stop in [Interrupt::Yield, Interrupt::Deadline] {
            let mut checks = 0;
            leased_round_scan(
                &slot,
                &path,
                &|| true,
                scan_incomplete(&ids, &[]),
                &mut |_, _| Checked::Unchanged,
                write,
                &mut || {
                    checks += 1;
                    (checks > 1).then_some(stop)
                },
            );
            assert_eq!(incomplete_keys_of(&path).len(), 2, "{stop:?}");
        }
        let report = leased_round_scan(
            &slot,
            &path,
            &|| false,
            scan_incomplete(&ids, &[]),
            unchanged,
            write,
            &mut || None,
        );
        assert_eq!(report.end, SyncEnd::Disabled);
        assert_eq!(incomplete_keys_of(&path).len(), 2);

        // 下一轮只有 pi 不完整：整组替换
        leased_round_scan(
            &slot,
            &path,
            &|| true,
            scan_incomplete(&ids, &["pi"]),
            unchanged,
            write,
            &mut || None,
        );
        assert_eq!(
            incomplete_keys_of(&path),
            ["content_incomplete_provider:pi"]
        );

        // 全部完整：key 消失，结果为空数组
        leased_round_scan(
            &slot,
            &path,
            &|| true,
            scan_incomplete(&ids, &[]),
            unchanged,
            write,
            &mut || None,
        );
        assert!(incomplete_keys_of(&path).is_empty());
        assert!(search(APP_ACCESS).incomplete_providers.is_empty());
        assert_eq!(strangers(&path), (Some(5), Some(7)));

        // 清空正文与格式重建后不存在，陌生 key 还在
        for rebuild in [false, true] {
            leased_round_scan(
                &slot,
                &path,
                &|| true,
                scan_incomplete(&ids, &["claude"]),
                unchanged,
                write,
                &mut || None,
            );
            assert_eq!(incomplete_keys_of(&path).len(), 1);
            if rebuild {
                drop(slot.lock().unwrap().take());
                Connection::open(&path)
                    .unwrap()
                    .pragma_update(None, "user_version", INDEX_VERSION - 1)
                    .unwrap();
                drop(SessionIndex::open(&path).unwrap());
            } else {
                clear_in(
                    &Mutex::new(None),
                    &IndexStatus::default().into(),
                    &path,
                    APP_ACCESS,
                )
                .unwrap();
            }
            assert!(incomplete_keys_of(&path).is_empty(), "rebuild={rebuild}");
            assert_eq!(strangers(&path), (Some(5), Some(7)), "rebuild={rebuild}");
        }
    }

    #[test]
    fn interrupted_sync_does_not_update_the_skipped_count() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let ids = ["s1", "s2", "s3"];

        // 先完整同步一轮，没有跳过：存下 0 与完成时间
        let report = leased_round_with(
            &slot,
            &path,
            &|| true,
            &ids,
            &mut |provider_id, source_path| {
                check_loaded(&slot, &path, provider_id, source_path, body_of)
            },
            &mut write_source_rows,
            &mut || None,
        );
        assert_eq!((report.end, report.skipped), (SyncEnd::Completed, 0));
        let synced = synced_at(&path).unwrap();
        assert_eq!(skipped_sources_of(&path), Some(0));

        // 每个来源都被跳过、处理完 2 个后停下：让出与超时都不写跳过数和完成时间
        for (stop, end) in [
            (Interrupt::Yield, SyncEnd::Yielded),
            (Interrupt::Deadline, SyncEnd::TimedOut),
        ] {
            let mut checks = 0;
            let report = leased_round_with(
                &slot,
                &path,
                &|| true,
                &ids,
                &mut |_, _| Checked::Skipped,
                &mut write_source_rows,
                &mut || {
                    checks += 1;
                    (checks > 2).then_some(stop)
                },
            );
            assert_eq!(report.end, end);
            assert_eq!((report.processed, report.skipped), (2, 2), "{end:?}");
            assert_eq!(skipped_sources_of(&path), Some(0), "{end:?}");
            assert_eq!(synced_at(&path), Some(synced), "{end:?}");
        }

        // 开关在同步途中被关掉：同样不写
        let on = AtomicBool::new(true);
        let report = leased_round_with(
            &slot,
            &path,
            &|| on.load(Ordering::SeqCst),
            &ids,
            &mut |_, _| {
                on.store(false, Ordering::SeqCst);
                Checked::Skipped
            },
            &mut write_source_rows,
            &mut || None,
        );
        assert_eq!(report.end, SyncEnd::Disabled);
        assert_eq!((report.processed, report.skipped), (1, 1));
        assert_eq!(skipped_sources_of(&path), Some(0));
        assert_eq!(synced_at(&path), Some(synced));
    }

    /// 一轮同步后库里的内容：`indexed_sources`（不含 id）、三组原文表的行（按来源路径与消息序号，
    /// 不含 id）、九张表的行数、存下的跳过数
    #[allow(clippy::type_complexity)]
    fn index_contents(
        path: &Path,
    ) -> (
        Vec<(
            String,
            String,
            Option<i64>,
            i64,
            Option<String>,
            Option<String>,
        )>,
        Vec<Vec<(String, i64, String, String)>>,
        [[i64; 3]; 3],
        Option<i64>,
    ) {
        let conn = SessionIndex::open_reader(path).unwrap().conn;
        let mut stmt = conn
            .prepare(
                "SELECT provider_id, source_path, modified_ns, len, parent_path, agent
                 FROM indexed_sources ORDER BY provider_id, source_path",
            )
            .unwrap();
        let sources = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let bodies = TABLE_GROUPS
            .iter()
            .map(|group| {
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT s.source_path, b.id - (s.id << {ROW_SHIFT}), b.role, b.text
                         FROM {} b JOIN indexed_sources s
                           ON b.id >= (s.id << {ROW_SHIFT}) AND b.id < ((s.id + 1) << {ROW_SHIFT})
                         ORDER BY 1, 2",
                        group.body
                    ))
                    .unwrap();
                stmt.query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
            })
            .collect();
        (
            sources,
            bodies,
            group_counts(&conn),
            state(&conn, schema::CONTENT_SKIPPED_SOURCES),
        )
    }

    #[test]
    fn parallel_sync_matches_serial_sync() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let names: Vec<String> = (0..24).map(|i| format!("m{i}")).collect();
        let ids: Vec<&str> = names.iter().map(String::as_str).collect();
        // 每三个主来源里有一个带两个子来源
        let children = crate::session_manager::children::ChildDiscovery {
            sources: (0..24)
                .step_by(3)
                .flat_map(|i| {
                    (0..2).map(move |k| crate::session_manager::children::ChildSource {
                        provider_id: "codex".into(),
                        source_path: format!("/m{i}/agent-{k}.jsonl"),
                        parent_path: format!("/m{i}.jsonl"),
                        agent: format!("agent-{k}"),
                    })
                })
                .collect(),
            incomplete_parents: HashSet::new(),
        };
        // 来源路径算出的固定「随机数」：决定大小、要不要跳过、解析失败与解析耗时
        let hash = |source_path: &str| source_path.bytes().map(u64::from).sum::<u64>();
        let budget = 64;

        let run = |workers: usize| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(INDEX_FILE);
            let slot = Mutex::new(None);
            let mut reports = Vec::new();
            for round in 1..=2_i64 {
                let report = leased_round_limited(
                    &slot,
                    &path,
                    &|| true,
                    scan_of(&ids),
                    children.clone(),
                    ParseLimits {
                        workers,
                        budget,
                        ..TEST_LIMITS
                    },
                    &mut |provider_id, source_path, parent, _| {
                        let h = hash(source_path);
                        if h % 11 == 0 {
                            return Checked::Skipped;
                        }
                        // 第二轮只有一部分来源变了；有一个来源超过预算
                        let version = if round == 2 && h % 4 == 0 { 2 } else { 1 };
                        let len = if source_path == "/m5.jsonl" {
                            budget as i64 * 2
                        } else {
                            10 + (h % 50) as i64
                        };
                        let fingerprint = StoredFingerprint {
                            modified_ns: Some(version),
                            len,
                        };
                        if stored_in(&slot, &path, provider_id, source_path) == Some(fingerprint) {
                            return Checked::Unchanged;
                        }
                        let source_path = source_path.to_string();
                        let parent = parent.map(|(p, a)| (p.to_string(), a.to_string()));
                        changed(fingerprint, move || {
                            std::thread::sleep(Duration::from_millis(h % 3));
                            if round == 1 && h % 7 == 0 {
                                return Err("temporary read failure".into());
                            }
                            let text = rows(&[
                                format!("needle in {source_path}").as_str(),
                                format!("round {round} version {version}").as_str(),
                            ]);
                            Ok(match parent {
                                Some((parent_path, agent)) => SourceRows::Child {
                                    parent_path,
                                    agent,
                                    text,
                                },
                                None => SourceRows::Main {
                                    text,
                                    tool: rows(&[format!("tool {source_path}").as_str()]),
                                },
                            })
                        })
                    },
                    &mut write_source_rows,
                    &mut || None,
                );
                reports.push(report);
            }
            (reports, index_contents(&path))
        };

        let serial = run(1);
        let parallel = run(4);
        assert_eq!(parallel, serial);
        // 这组数据确实覆盖了收录、跳过、解析失败、没变化与部分重建
        let [first, second] = serial.0.as_slice() else {
            panic!("two rounds");
        };
        assert_eq!((first.end, first.total), (SyncEnd::Completed, 40));
        assert!(first.changed > 20 && first.skipped > 2, "{first:?}");
        assert!(
            second.changed > 0 && second.changed < first.changed,
            "{second:?}"
        );
        assert!(serial.1 .1.iter().all(|rows| !rows.is_empty()));
    }

    #[test]
    fn parsing_respects_the_byte_budget() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let budget = 100;
        let sizes = [
            ("a", 40),
            ("b", 40),
            ("c", 30),
            ("d", 90),
            ("big", 150),
            ("e", 20),
            ("f", 20),
            ("g", 60),
            ("h", 10),
        ];
        let ids: Vec<&str> = sizes.iter().map(|(id, _)| *id).collect();
        // 正在解析的来源，以及每个来源开始解析时（含它自己）正在解析的来源
        type Snapshot = Vec<(String, i64)>;
        let running: Mutex<(Snapshot, Vec<Snapshot>)> = Mutex::default();
        let overlap = (Mutex::new(false), std::sync::Condvar::new());

        let report = leased_round_limited(
            &slot,
            &path,
            &|| true,
            scan_of(&ids),
            Default::default(),
            ParseLimits {
                budget,
                ..TEST_LIMITS
            },
            &mut |_, source_path, _, _| {
                let size = sizes
                    .iter()
                    .find(|(id, _)| format!("/{id}.jsonl") == source_path)
                    .unwrap()
                    .1;
                let name = source_path.to_string();
                let (running, overlap) = (&running, &overlap);
                changed(fp(size), move || {
                    {
                        let mut running = running.lock().unwrap();
                        running.0.push((name.clone(), size));
                        let now = running.0.clone();
                        running.1.push(now);
                        if running.0.len() > 1 {
                            *overlap.0.lock().unwrap() = true;
                            overlap.1.notify_all();
                        }
                    }
                    if name == "/a.jsonl" {
                        // 预算放得下时解析是并行的：等到另一个来源也开始解析
                        let seen = overlap.0.lock().unwrap();
                        let (seen, wait) = overlap
                            .1
                            .wait_timeout_while(seen, Duration::from_secs(10), |seen| !*seen)
                            .unwrap();
                        drop(seen);
                        assert!(!wait.timed_out(), "another source starts while a parses");
                    } else {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    running
                        .lock()
                        .unwrap()
                        .0
                        .retain(|(other, _)| *other != name);
                    Ok(SourceRows::Main {
                        text: rows(&["needle"]),
                        tool: Vec::new(),
                    })
                })
            },
            &mut write_source_rows,
            &mut || None,
        );

        assert_eq!(report.end, SyncEnd::Completed);
        assert_eq!(
            (report.processed, report.changed, report.skipped),
            (9, 9, 0)
        );
        assert!(
            *overlap.0.lock().unwrap(),
            "sources within the budget parse in parallel"
        );
        let starts = running.into_inner().unwrap().1;
        assert_eq!(starts.len(), 9);
        for now in &starts {
            let bytes: i64 = now.iter().map(|(_, size)| size).sum();
            if now.iter().any(|(_, size)| *size > budget as i64) {
                assert_eq!(now.len(), 1, "an oversized source parses alone: {now:?}");
            } else {
                assert!(bytes <= budget as i64, "{now:?}");
            }
        }
        assert!(starts.contains(&vec![("/big.jsonl".to_string(), 150)]));
    }

    #[test]
    fn interrupt_stops_dispatch_and_discards_unwritten_results() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let ids = ["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8"];
        let path_of = |id: &str| format!("/{id}.jsonl");
        for (stop, end) in [
            (Interrupt::Yield, SyncEnd::Yielded),
            (Interrupt::Deadline, SyncEnd::TimedOut),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(INDEX_FILE);
            let slot = Mutex::new(None);
            let checked = Mutex::new(Vec::new());
            let started = Mutex::new(Vec::new());
            let finished = (Mutex::new(0), std::sync::Condvar::new());
            let stopping = AtomicBool::new(false);
            let started_at_stop = Mutex::new(None);
            let waited_out = AtomicBool::new(false);
            let mut written = Vec::new();

            // 2 个工作线程，派发出去未写库的最多 4 个。s1 等 s2–s4 都解析完才结束，于是
            // s2–s4 已解析、排在 s1 后面等写库；写完 s1 就要停
            let report = leased_round_limited(
                &slot,
                &path,
                &|| true,
                scan_of(&ids),
                Default::default(),
                ParseLimits {
                    workers: 2,
                    ..TEST_LIMITS
                },
                &mut |_, source_path, _, _| {
                    checked.lock().unwrap().push(source_path.to_string());
                    let name = source_path.to_string();
                    let (started, finished, waited_out) = (&started, &finished, &waited_out);
                    changed(fp(1), move || {
                        started.lock().unwrap().push(name.clone());
                        if name == "/s1.jsonl" {
                            let done = finished.0.lock().unwrap();
                            let (done, wait) = finished
                                .1
                                .wait_timeout_while(done, Duration::from_secs(10), |done| *done < 3)
                                .unwrap();
                            drop(done);
                            waited_out.store(wait.timed_out(), Ordering::SeqCst);
                        } else {
                            *finished.0.lock().unwrap() += 1;
                            finished.1.notify_all();
                        }
                        body_of(&name).map(|messages| SourceRows::main(&messages))
                    })
                },
                &mut |conn, provider_id, source_path, fingerprint, rows| {
                    written.push(source_path.to_string());
                    stopping.store(true, Ordering::SeqCst);
                    write_source_rows(conn, provider_id, source_path, fingerprint, rows)
                },
                &mut || {
                    if !stopping.load(Ordering::SeqCst) {
                        return None;
                    }
                    started_at_stop
                        .lock()
                        .unwrap()
                        .get_or_insert_with(|| started.lock().unwrap().len());
                    Some(stop)
                },
            );

            assert!(
                !waited_out.load(Ordering::SeqCst),
                "s2–s4 parse while s1 is still parsing: {end:?}"
            );
            assert_eq!(report.end, end);
            assert_eq!(
                (
                    report.processed,
                    report.changed,
                    report.skipped,
                    report.total
                ),
                (1, 1, 0, 8),
                "{end:?}"
            );
            assert_eq!(written, [path_of("s1")], "{end:?}");
            // 停下之后没有新的来源被比指纹或开始解析
            let mut started = started.into_inner().unwrap();
            assert_eq!(
                started_at_stop.into_inner().unwrap(),
                Some(started.len()),
                "{end:?}"
            );
            started.sort();
            let first_four: Vec<String> = ids[..4].iter().map(|id| path_of(id)).collect();
            assert_eq!(started, first_four, "{end:?}");
            assert_eq!(checked.into_inner().unwrap(), first_four, "{end:?}");
            // 已写入的保留；已解析未写库的（s2–s4）与没解析的指纹都不变；不算一轮完成
            assert_eq!(indexed_sources_of(&path), [path_of("s1")], "{end:?}");
            for id in &ids[1..] {
                assert_eq!(stored_in(&slot, &path, "codex", &path_of(id)), None);
            }
            assert_eq!(synced_at(&path), None, "{end:?}");

            // 下一轮按指纹接着做：s1 不动，其余都收录，记下完成时间
            let gui = Interrupts::new(&path, false, None);
            let (report, indexed) = leased_round(&slot, &path, &ids, &gui, |_, _| {});
            assert_eq!(report.end, SyncEnd::Completed);
            assert_eq!((report.processed, report.changed), (8, 7));
            assert_eq!(indexed.len(), 7);
            assert!(synced_at(&path).is_some());
        }
    }

    // ── 批量模式：标记、合并参数、按批提交（性能 spec「设计 1」「设计 2」）──────────

    /// 一批长到这一轮里不会自己到点
    const ONE_BATCH: ParseLimits = ParseLimits {
        batch_span: Duration::from_secs(3600),
        ..TEST_LIMITS
    };

    /// 持租约跑一轮，指纹都是 `fp(1)`：收录过的不动，其余交给工作线程，正文是 [`body_of`]
    fn bulk_round(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        limits: ParseLimits,
        ids: &[&str],
        write: &mut WriteOne<'_>,
        interrupt: &mut dyn FnMut() -> Option<Interrupt>,
    ) -> SyncReport {
        leased_round_limited(
            slot,
            path,
            &|| true,
            scan_of(ids),
            Default::default(),
            limits,
            &mut check_body,
            write,
            interrupt,
        )
    }

    fn check_body(
        _provider_id: &str,
        source_path: &str,
        _parent: Option<(&str, &str)>,
        stored: Option<StoredFingerprint>,
    ) -> Checked<'static> {
        if stored == Some(fp(1)) {
            return Checked::Unchanged;
        }
        let source_path = source_path.to_string();
        changed(fp(1), move || {
            body_of(&source_path).map(|messages| SourceRows::main(&messages))
        })
    }

    fn counts_of(report: SyncReport) -> (SyncEnd, usize, usize, usize) {
        (report.end, report.processed, report.changed, report.skipped)
    }

    fn bulk_pending(conn: &Connection) -> Option<i64> {
        state(conn, schema::CONTENT_BULK_PENDING)
    }

    /// 六张 FTS 表存着的 `(automerge, crisismerge)`，没存过按默认值
    fn merge_settings(conn: &Connection) -> Vec<(i64, i64)> {
        TABLE_GROUPS
            .iter()
            .flat_map(|group| [group.text, group.short])
            .map(|table| {
                let read = |key: &str, default: i64| {
                    conn.query_row(
                        &format!("SELECT v FROM {table}_config WHERE k = ?1"),
                        [key],
                        |row| row.get(0),
                    )
                    .optional()
                    .unwrap()
                    .unwrap_or(default)
                };
                (read("automerge", 4), read("crisismerge", 16))
            })
            .collect()
    }

    const NORMAL_MERGE_EVERYWHERE: [(i64, i64); 6] = [(4, 16); 6];
    const BULK_MERGE_EVERYWHERE: [(i64, i64); 6] = [(0, 1000); 6];

    /// `message_text` 有几个 FTS 段；`optimize` 之后是 1
    fn text_segments(path: &Path) -> i64 {
        count(
            &SessionIndex::open_reader(path).unwrap().conn,
            "SELECT count(DISTINCT segid) FROM message_text_idx",
        )
    }

    /// 常驻写连接在，且没有停在打开的事务里
    fn assert_no_open_transaction(slot: &Mutex<Option<SessionIndex>>) {
        let guard = slot.lock().unwrap();
        let index = guard.as_ref().expect("the writer connection is cached");
        assert!(index.conn.is_autocommit());
    }

    #[test]
    fn bulk_mode_starts_on_an_empty_index_and_ends_after_a_completed_round() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let reader_view = || {
            let conn = SessionIndex::open_reader(&path).unwrap().conn;
            (bulk_pending(&conn), merge_settings(&conn))
        };

        // 空库：写入期间标记在、合并关着（从别的连接也看得到，已经提交）
        let mut writes = 0;
        let report = bulk_round(
            &slot,
            &path,
            TEST_LIMITS,
            &["s1", "s2", "s3", "s4", "s5", "s6"],
            &mut |conn, provider_id, source_path, fingerprint, rows| {
                writes += 1;
                assert_eq!(reader_view(), (Some(1), BULK_MERGE_EVERYWHERE.to_vec()));
                write_source_rows(conn, provider_id, source_path, fingerprint, rows)?;
                if writes == 6 {
                    assert_eq!(text_segments(&path), 5, "nothing is merged meanwhile");
                }
                Ok(())
            },
            &mut || None,
        );
        assert_eq!(counts_of(report), (SyncEnd::Completed, 6, 6, 0));
        // 完整结束：标记删掉，参数改回，整理过（每张表一个段，没有空闲页）
        assert_eq!(reader_view(), (None, NORMAL_MERGE_EVERYWHERE.to_vec()));
        assert_eq!(text_segments(&path), 1);
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(count(&conn, "PRAGMA freelist_count"), 0);
        drop(conn);
        assert!(synced_at(&path).is_some());

        // 下一轮是平时的：不写标记，不改参数，不整理
        let report = bulk_round(
            &slot,
            &path,
            TEST_LIMITS,
            &["s1", "s7", "s8"],
            &mut |conn, provider_id, source_path, fingerprint, rows| {
                assert_eq!(reader_view(), (None, NORMAL_MERGE_EVERYWHERE.to_vec()));
                write_source_rows(conn, provider_id, source_path, fingerprint, rows)
            },
            &mut || None,
        );
        assert_eq!(counts_of(report), (SyncEnd::Completed, 3, 2, 0));
        assert_eq!(reader_view(), (None, NORMAL_MERGE_EVERYWHERE.to_vec()));
        assert_eq!(text_segments(&path), 3, "an ordinary round does not tidy");
    }

    #[test]
    fn bulk_round_commits_in_batches() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let ids = ["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8"];
        let children = crate::session_manager::children::ChildDiscovery {
            sources: vec![crate::session_manager::children::ChildSource {
                provider_id: "codex".into(),
                source_path: "/s2/agent-1.jsonl".into(),
                parent_path: "/s2.jsonl".into(),
                agent: "agent-1".into(),
            }],
            incomplete_parents: HashSet::new(),
        };
        // 跑一轮，返回本轮结果、每次写入时已经发生过的提交次数、库里的内容；
        // `seeded` 时库里先有一个来源，这一轮就是平时的
        let run = |batch_span: Duration, seeded: bool| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(INDEX_FILE);
            let slot = Mutex::new(None);
            let commits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            with_index_in(
                &slot,
                &path,
                || true,
                |index| {
                    if seeded {
                        index.replace_source("codex", "/seed.jsonl", fp(1), &rows(&["seed"]))?;
                    }
                    let commits = Arc::clone(&commits);
                    index.conn.commit_hook(Some(move || {
                        commits.fetch_add(1, Ordering::SeqCst);
                        false
                    }));
                    Ok(())
                },
            )
            .unwrap();
            let mut seen = Vec::new();
            let report = leased_round_limited(
                &slot,
                &path,
                &|| true,
                scan_of(&ids),
                children.clone(),
                ParseLimits {
                    batch_span,
                    ..TEST_LIMITS
                },
                &mut |_, source_path, parent, _| {
                    if source_path == "/s3.jsonl" {
                        return Checked::Skipped;
                    }
                    let text = rows(&[format!("needle in {source_path}").as_str()]);
                    let parent = parent.map(|(p, a)| (p.to_string(), a.to_string()));
                    changed(fp(7), move || {
                        Ok(match parent {
                            Some((parent_path, agent)) => SourceRows::Child {
                                parent_path,
                                agent,
                                text,
                            },
                            None => SourceRows::Main {
                                text,
                                tool: rows(&["ran a tool"]),
                            },
                        })
                    })
                },
                &mut |conn, provider_id, source_path, fingerprint, rows| {
                    seen.push(commits.load(Ordering::SeqCst));
                    write_source_rows(conn, provider_id, source_path, fingerprint, rows)
                },
                &mut || None,
            );
            assert_no_open_transaction(&slot);
            let first = seen[0];
            let seen: Vec<usize> = seen.into_iter().map(|commits| commits - first).collect();
            (report, seen, index_contents(&path))
        };

        let hour = ONE_BATCH.batch_span;
        let one_by_one: Vec<usize> = (0..8).collect();
        let (batched, batched_commits, batched_contents) = run(hour, false);
        assert_eq!(counts_of(batched), (SyncEnd::Completed, 9, 8, 1));
        assert_eq!(batched_commits, [0; 8], "all sources share one transaction");
        // 时长为 0：每个来源写完就到点，逐个提交，结果相同
        let (single, single_commits, single_contents) = run(Duration::ZERO, false);
        assert_eq!(single_commits, one_by_one);
        assert_eq!(batched, single);
        assert_eq!(batched_contents, single_contents);
        // 平时的一轮不看一批的时长，仍是一个来源一个事务
        let (ordinary, ordinary_commits, _) = run(hour, true);
        assert_eq!(counts_of(ordinary), counts_of(batched));
        assert_eq!(ordinary_commits, one_by_one);
    }

    #[test]
    fn a_batch_is_committed_on_time_while_a_slow_source_parses() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        // s2 要等别的连接看到 s1 才解析完：s1 所在的批必须在等 s2 时就提交
        let report = leased_round_limited(
            &slot,
            &path,
            &|| true,
            scan_of(&["s1", "s2"]),
            Default::default(),
            ParseLimits {
                batch_span: Duration::from_millis(50),
                ..TEST_LIMITS
            },
            &mut |_, source_path, _, _| {
                let (path, source_path) = (path.clone(), source_path.to_string());
                changed(fp(1), move || {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while source_path == "/s2.jsonl" && indexed_sources_of(&path).is_empty() {
                        if Instant::now() > deadline {
                            return Err("the batch stays open while a source parses".into());
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    body_of(&source_path).map(|messages| SourceRows::main(&messages))
                })
            },
            &mut write_source_rows,
            &mut || None,
        );
        assert_eq!(counts_of(report), (SyncEnd::Completed, 2, 2, 0));
    }

    #[test]
    fn interrupted_bulk_round_keeps_committed_sources_and_the_marker() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let ids = ["s1", "s2", "s3", "s4", "s5", "s6"];
        for end in [SyncEnd::Yielded, SyncEnd::TimedOut, SyncEnd::Disabled] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(INDEX_FILE);
            let slot = Mutex::new(None);
            let written = Cell::new(0);
            // 写完第 3 个来源后停下
            let report = leased_round_limited(
                &slot,
                &path,
                &|| end != SyncEnd::Disabled || written.get() < 3,
                scan_of(&ids),
                Default::default(),
                ONE_BATCH,
                &mut check_body,
                &mut |conn, provider_id, source_path, fingerprint, rows| {
                    assert!(
                        indexed_sources_of(&path).is_empty(),
                        "the batch is still open"
                    );
                    written.set(written.get() + 1);
                    write_source_rows(conn, provider_id, source_path, fingerprint, rows)
                },
                &mut || match end {
                    SyncEnd::Yielded if written.get() == 3 => Some(Interrupt::Yield),
                    SyncEnd::TimedOut if written.get() == 3 => Some(Interrupt::Deadline),
                    _ => None,
                },
            );
            assert_eq!(counts_of(report), (end, 3, 3, 0));
            assert_no_open_transaction(&slot);
            // 当前批已提交：行与指纹都在；没写的来源没有指纹；不算一轮完成，标记还在
            let (sources, bodies, _, skipped) = index_contents(&path);
            assert_eq!((sources.len(), bodies[0].len()), (3, 3), "{end:?}");
            assert_eq!(skipped, None);
            for (i, id) in ids.iter().enumerate() {
                assert_eq!(
                    stored_in(&slot, &path, "codex", &format!("/{id}.jsonl")),
                    (i < 3).then_some(fp(1)),
                    "{end:?} {id}"
                );
            }
            assert_eq!(synced_at(&path), None, "{end:?}");
            {
                let conn = SessionIndex::open_reader(&path).unwrap().conn;
                assert_eq!(bulk_pending(&conn), Some(1), "{end:?}");
                assert_eq!(merge_settings(&conn), NORMAL_MERGE_EVERYWHERE, "{end:?}");
            }

            // 接着跑一轮：库已不为空，但标记在，仍是批量模式；完整结束后整理、删标记
            let mut writes = 0;
            let report = bulk_round(
                &slot,
                &path,
                ONE_BATCH,
                &ids,
                &mut |conn, provider_id, source_path, fingerprint, rows| {
                    writes += 1;
                    assert_eq!(merge_settings(conn), BULK_MERGE_EVERYWHERE);
                    assert_eq!(indexed_sources_of(&path).len(), 3);
                    write_source_rows(conn, provider_id, source_path, fingerprint, rows)
                },
                &mut || None,
            );
            assert_eq!(writes, 3);
            assert_eq!(counts_of(report), (SyncEnd::Completed, 6, 3, 0));
            assert!(synced_at(&path).is_some());
            assert_eq!(text_segments(&path), 1);
            let conn = SessionIndex::open_reader(&path).unwrap().conn;
            assert_eq!(bulk_pending(&conn), None);
            assert_eq!(merge_settings(&conn), NORMAL_MERGE_EVERYWHERE);
        }
    }

    #[test]
    fn a_failing_source_in_a_batch_is_skipped_alone() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let ids = ["s1", "s2", "s3", "s4"];
        // s2 的行都写进去了才失败：整批回滚后逐个重写，仍失败的只有它。每次写入记下来源与别的
        // 连接看得到的来源数
        let mut writes = Vec::new();
        let report = bulk_round(
            &slot,
            &path,
            ONE_BATCH,
            &ids,
            &mut |conn, provider_id, source_path, fingerprint, rows| {
                writes.push((source_path.to_string(), indexed_sources_of(&path).len()));
                write_source_rows(conn, provider_id, source_path, fingerprint, rows)?;
                if source_path == "/s2.jsonl" {
                    conn.execute("INSERT INTO no_such_table (x) VALUES (1)", [])?;
                }
                Ok(())
            },
            &mut || None,
        );
        assert_eq!(counts_of(report), (SyncEnd::Completed, 4, 3, 1));
        let writes: Vec<_> = writes.iter().map(|(s, n)| (s.as_str(), *n)).collect();
        assert_eq!(
            writes,
            [
                ("/s1.jsonl", 0),
                ("/s2.jsonl", 0),
                // 重写：一个来源一个事务，写 s2 时 s1 已经提交
                ("/s1.jsonl", 0),
                ("/s2.jsonl", 1),
                // 新的一批
                ("/s3.jsonl", 1),
                ("/s4.jsonl", 1),
            ]
        );
        assert_no_open_transaction(&slot);
        assert_eq!(skipped_sources_of(&path), Some(1));
        assert_eq!(
            indexed_sources_of(&path),
            ["/s1.jsonl", "/s3.jsonl", "/s4.jsonl"]
        );
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(group_counts(&conn)[0], [3, 3, 3]);
        for (query, found) in [("s1.jsonl", 1), ("s2.jsonl", 0), ("s3.jsonl", 1), ("s4", 1)] {
            let result = search_in(&slot, &path, || true, query, None, 10).unwrap();
            assert_eq!(result.hits.len(), found, "{query}");
        }

        // 跳过的来源下一轮照常重试
        let report = bulk_round(
            &slot,
            &path,
            ONE_BATCH,
            &ids,
            &mut write_source_rows,
            &mut || None,
        );
        assert_eq!(counts_of(report), (SyncEnd::Completed, 4, 1, 0));
    }

    /// 重写按平时的规则：只是一时失败的来源这次写成，开关在这期间关掉就不再写
    #[test]
    fn rewriting_a_batch_recovers_transient_failures_and_honours_the_switch() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        for switched_off in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(INDEX_FILE);
            let slot = Mutex::new(None);
            let (enabled, failed) = (Cell::new(true), Cell::new(false));
            let report = leased_round_limited(
                &slot,
                &path,
                &|| enabled.get(),
                scan_of(&["s1", "s2", "s3"]),
                Default::default(),
                ONE_BATCH,
                &mut check_body,
                &mut |conn, provider_id, source_path, fingerprint, rows| {
                    write_source_rows(conn, provider_id, source_path, fingerprint, rows)?;
                    if source_path == "/s2.jsonl" && !failed.replace(true) {
                        enabled.set(!switched_off);
                        conn.execute("INSERT INTO no_such_table (x) VALUES (1)", [])?;
                    }
                    Ok(())
                },
                &mut || None,
            );
            assert_no_open_transaction(&slot);
            let (counts, kept): (_, &[&str]) = if switched_off {
                ((SyncEnd::Disabled, 2, 0, 2), &[])
            } else {
                (
                    (SyncEnd::Completed, 3, 3, 0),
                    &["/s1.jsonl", "/s2.jsonl", "/s3.jsonl"],
                )
            };
            assert_eq!(counts_of(report), counts, "switched_off={switched_off}");
            assert_eq!(indexed_sources_of(&path), kept);
        }
    }

    #[test]
    fn a_batch_is_committed_early_when_it_holds_too_many_bytes() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        // 每个来源的正文行与工具行各 6 字节；每次写入时记下别的连接看得到的来源数
        for (batch_bytes, committed) in [(24, [0, 0, 2, 2, 4]), (25, [0, 0, 0, 3, 3])] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(INDEX_FILE);
            let slot = Mutex::new(None);
            let mut seen = Vec::new();
            let report = leased_round_limited(
                &slot,
                &path,
                &|| true,
                scan_of(&["s1", "s2", "s3", "s4", "s5"]),
                Default::default(),
                ParseLimits {
                    batch_bytes,
                    ..ONE_BATCH
                },
                &mut |_, _, _, _| {
                    changed(fp(1), || {
                        Ok(SourceRows::Main {
                            text: rows(&["正文"]),
                            tool: rows(&["工具"]),
                        })
                    })
                },
                &mut |conn, provider_id, source_path, fingerprint, rows| {
                    seen.push(indexed_sources_of(&path).len());
                    write_source_rows(conn, provider_id, source_path, fingerprint, rows)
                },
                &mut || None,
            );
            assert_eq!(seen, committed, "batch_bytes={batch_bytes}");
            assert_eq!(counts_of(report), (SyncEnd::Completed, 5, 5, 0));
            assert_no_open_transaction(&slot);
        }
    }

    #[test]
    fn bulk_writes_use_no_savepoint() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let savepoints = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        with_index_in(
            &slot,
            &path,
            || true,
            |index| {
                let savepoints = Arc::clone(&savepoints);
                index.conn.authorizer(Some(move |context: AuthContext<'_>| {
                    if matches!(context.action, AuthAction::Savepoint { .. }) {
                        savepoints.fetch_add(1, Ordering::SeqCst);
                    }
                    Authorization::Allow
                }));
                Ok(())
            },
        )
        .unwrap();
        // 写成的、失败后回滚重写的都算在内
        let report = bulk_round(
            &slot,
            &path,
            ONE_BATCH,
            &["s1", "s2", "s3"],
            &mut |conn, provider_id, source_path, fingerprint, rows| {
                assert_eq!(bulk_pending(conn), Some(1));
                write_source_rows(conn, provider_id, source_path, fingerprint, rows)?;
                if source_path == "/s2.jsonl" {
                    conn.execute("INSERT INTO no_such_table (x) VALUES (1)", [])?;
                }
                Ok(())
            },
            &mut || None,
        );
        assert_eq!(counts_of(report), (SyncEnd::Completed, 3, 2, 1));
        assert_eq!(savepoints.load(Ordering::SeqCst), 0);
        // 同一条连接，计数器确实看得到保存点
        with_index_in(
            &slot,
            &path,
            || true,
            |index| index.conn.execute_batch("SAVEPOINT seen; RELEASE seen"),
        )
        .unwrap();
        assert!(savepoints.load(Ordering::SeqCst) > 0);
    }

    /// SQLite 自己结束了事务（磁盘满、IO 错误等）：不逐个重写，整批计入跳过，这一轮接着做
    #[test]
    fn a_batch_ended_by_sqlite_is_not_rewritten() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let mut writes = Vec::new();
        let report = bulk_round(
            &slot,
            &path,
            ONE_BATCH,
            &["s1", "s2", "s3", "s4"],
            &mut |conn, provider_id, source_path, fingerprint, rows| {
                writes.push(source_path.to_string());
                write_source_rows(conn, provider_id, source_path, fingerprint, rows)?;
                if source_path == "/s3.jsonl" {
                    conn.execute_batch("ROLLBACK")?;
                    return Err(rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
                        None,
                    ));
                }
                Ok(())
            },
            &mut || None,
        );
        assert_eq!(counts_of(report), (SyncEnd::Completed, 4, 1, 3));
        assert_eq!(writes, ["/s1.jsonl", "/s2.jsonl", "/s3.jsonl", "/s4.jsonl"]);
        assert_eq!(indexed_sources_of(&path), ["/s4.jsonl"]);
        assert_eq!(skipped_sources_of(&path), Some(3));
        assert_no_open_transaction(&slot);
    }

    /// 整批没能提交（提交失败，或写到一半库报损坏）：批里已写入的来源都计入跳过，这一轮接着做
    #[test]
    fn a_lost_batch_counts_every_source_as_skipped() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let ids = ["s1", "s2", "s3", "s4"];
        for corrupt in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(INDEX_FILE);
            let slot = Mutex::new(None);
            let refuse = Arc::new(AtomicBool::new(false));
            let report = bulk_round(
                &slot,
                &path,
                ONE_BATCH,
                &ids,
                &mut |conn, provider_id, source_path, fingerprint, rows| {
                    write_source_rows(conn, provider_id, source_path, fingerprint, rows)?;
                    if corrupt && source_path == "/s3.jsonl" {
                        return Err(rusqlite::Error::SqliteFailure(
                            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                            None,
                        ));
                    }
                    if !corrupt && source_path == "/s1.jsonl" {
                        // 让这一批的 COMMIT 失败一次
                        refuse.store(true, Ordering::SeqCst);
                        let refuse = Arc::clone(&refuse);
                        conn.commit_hook(Some(move || refuse.swap(false, Ordering::SeqCst)));
                    }
                    Ok(())
                },
                &mut || None,
            );
            assert_no_open_transaction(&slot);
            let kept: &[&str] = if corrupt { &["/s4.jsonl"] } else { &[] };
            assert_eq!(
                counts_of(report),
                (SyncEnd::Completed, 4, kept.len(), 4 - kept.len()),
                "corrupt={corrupt}"
            );
            assert_eq!(indexed_sources_of(&path), kept, "corrupt={corrupt}");
            assert_eq!(
                skipped_sources_of(&path),
                Some(4 - kept.len() as i64),
                "corrupt={corrupt}"
            );
            // 指纹没有更新，下一轮补上
            let report = bulk_round(
                &slot,
                &path,
                ONE_BATCH,
                &ids,
                &mut write_source_rows,
                &mut || None,
            );
            assert_eq!(
                counts_of(report),
                (SyncEnd::Completed, 4, 4 - kept.len(), 0),
                "corrupt={corrupt}"
            );
        }
    }

    #[test]
    fn merge_settings_are_realigned_at_the_start_of_a_round() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        // 库里有正文、没有标记，参数却停在批量值上
        {
            let mut index = SessionIndex::open(&path).unwrap();
            index
                .replace_source("codex", "/s1.jsonl", fp(1), &rows(&["needle"]))
                .unwrap();
            index.align_merge_settings(BULK_MERGE).unwrap();
            assert_eq!(merge_settings(&index.conn), BULK_MERGE_EVERYWHERE);
        }
        let report = bulk_round(
            &slot,
            &path,
            ONE_BATCH,
            &["s1", "s2"],
            &mut |conn, provider_id, source_path, fingerprint, rows| {
                assert_eq!(merge_settings(conn), NORMAL_MERGE_EVERYWHERE);
                write_source_rows(conn, provider_id, source_path, fingerprint, rows)
            },
            &mut || None,
        );
        assert_eq!(counts_of(report), (SyncEnd::Completed, 2, 1, 0));
        let conn = SessionIndex::open_reader(&path).unwrap().conn;
        assert_eq!(merge_settings(&conn), NORMAL_MERGE_EVERYWHERE);
        drop(conn);

        // 已经是目标值（无论存过还是从没存过）就不写库：写锁被别人占着也立即成功
        let untouched = dir.path().join("untouched.db");
        for path in [&path, &untouched] {
            let index = SessionIndex::open(path).unwrap();
            let blocker = Connection::open(path).unwrap();
            blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
            let changes = || count(&index.conn, "SELECT total_changes()");
            let before = changes();
            index.align_merge_settings(DEFAULT_MERGE).unwrap();
            assert_eq!(changes(), before);
            blocker.execute_batch("ROLLBACK").unwrap();
        }
    }

    #[test]
    fn clearing_or_rebuilding_content_drops_the_bulk_marker() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for way in ["clear", "older format", "corrupt"] {
            let path = dir.path().join(format!("{way}.db"));
            populated_index(&path);
            let conn = Connection::open(&path).unwrap();
            set_state(&conn, schema::CONTENT_BULK_PENDING, 1);
            match way {
                "clear" => {
                    drop(conn);
                    clear_in(
                        &Mutex::new(None),
                        &IndexStatus::default().into(),
                        &path,
                        APP_ACCESS,
                    )
                    .unwrap();
                }
                "older format" => {
                    conn.pragma_update(None, "user_version", INDEX_VERSION - 1)
                        .unwrap();
                    drop(conn);
                    drop(SessionIndex::open(&path).unwrap());
                }
                _ => {
                    drop(conn);
                    rebuild_in_place(&path).unwrap();
                }
            }
            let conn = SessionIndex::open_reader(&path).unwrap().conn;
            assert_eq!(bulk_pending(&conn), None, "{way}");
            assert_eq!(state(&conn, schema::CONTENT_SYNCED_AT), None, "{way}");
            assert_eq!(content_counts(&conn)[0], 0, "{way}");
        }
    }

    #[test]
    fn other_writes_never_join_an_open_batch() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        with_index_in(
            &slot,
            &path,
            || true,
            |index| {
                index.replace_source("codex", "/gone.jsonl", fp(1), &rows(&["gone"]))?;
                set_state(&index.conn, schema::CONTENT_BULK_PENDING, 1);
                Ok(())
            },
        )
        .unwrap();
        let ids = ["s1", "s2", "s3"];
        let (started, finished) = (
            std::sync::atomic::AtomicUsize::new(0),
            std::sync::atomic::AtomicUsize::new(0),
        );
        let (slot, path, started, finished) = (&slot, path.as_path(), &started, &finished);

        // 写第一个来源时（批已打开）从别的线程写元数据快照、删除会话；写最后一个时它们都还等着
        let mut writes = 0;
        std::thread::scope(|scope| {
            let mut others = Vec::new();
            let report = bulk_round(
                slot,
                path,
                ONE_BATCH,
                &ids,
                &mut |conn, provider_id, source_path, fingerprint, rows| {
                    writes += 1;
                    write_source_rows(conn, provider_id, source_path, fingerprint, rows)?;
                    if writes == 1 {
                        others.push(scope.spawn(move || {
                            started.fetch_add(1, Ordering::SeqCst);
                            let done =
                                meta::record_snapshot_in(slot, path, &scan_of(&ids), APP_ACCESS, 7);
                            finished.fetch_add(1, Ordering::SeqCst);
                            assert!(done.unwrap());
                            indexed_sources_of(path)
                        }));
                        others.push(scope.spawn(move || {
                            started.fetch_add(1, Ordering::SeqCst);
                            forget_source_in(slot, path, &|| true, "codex", "/gone.jsonl");
                            finished.fetch_add(1, Ordering::SeqCst);
                            indexed_sources_of(path)
                        }));
                        while started.load(Ordering::SeqCst) < 2 {
                            std::thread::yield_now();
                        }
                    }
                    if writes == 3 {
                        std::thread::sleep(Duration::from_millis(200));
                        assert_eq!(
                            finished.load(Ordering::SeqCst),
                            0,
                            "both wait for the batch"
                        );
                    }
                    Ok(())
                },
                &mut || None,
            );
            assert_eq!(counts_of(report), (SyncEnd::Completed, 3, 3, 0));
            // 它们执行完时，这一批已经整个提交了
            for other in others {
                let sources = other.join().unwrap();
                assert!(
                    ids.iter()
                        .all(|id| sources.contains(&format!("/{id}.jsonl"))),
                    "{sources:?}"
                );
            }
        });
        // 两边都成功
        assert_eq!(
            indexed_sources_of(path),
            ["/s1.jsonl", "/s2.jsonl", "/s3.jsonl"]
        );
        let conn = SessionIndex::open_reader(path).unwrap().conn;
        assert_eq!(count(&conn, "SELECT count(*) FROM session_meta"), 3);
        assert_no_open_transaction(slot);
    }

    #[test]
    fn parse_panic_counts_the_source_as_skipped() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let ids = ["s1", "s2", "s3", "s4", "s5"];

        // s3 在工作线程上解析时 panic，s5 在协调线程上解析（SQLite 类来源）时 panic：
        // 两者都计入跳过，其余照常收录，这一轮仍算完整结束，租约照常释放
        let report = leased_round_with(
            &slot,
            &path,
            &|| true,
            &ids,
            &mut |provider_id, source_path| match source_path {
                "/s3.jsonl" => changed(fp(1), || -> Result<SourceRows, String> {
                    panic!("parser bug on a worker")
                }),
                "/s5.jsonl" => Checked::Changed(ParseJob {
                    fingerprint: fp(1),
                    size: 1,
                    on_worker: false,
                    parse: Box::new(|| -> Result<SourceRows, String> {
                        panic!("parser bug on the coordinator")
                    }),
                }),
                _ => check_loaded(&slot, &path, provider_id, source_path, body_of),
            },
            &mut write_source_rows,
            &mut || None,
        );
        assert_eq!(report.end, SyncEnd::Completed);
        assert_eq!(
            (
                report.processed,
                report.changed,
                report.skipped,
                report.total
            ),
            (5, 3, 2, 5)
        );
        assert_eq!(
            indexed_sources_of(&path),
            ["/s1.jsonl", "/s2.jsonl", "/s4.jsonl"]
        );
        assert_eq!(skipped_sources_of(&path), Some(2));
        assert!(synced_at(&path).is_some());
    }

    #[test]
    fn clear_and_format_rebuild_remove_the_skipped_count() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let with_skipped = |name: &str| {
            let path = dir.path().join(name);
            populated_index(&path);
            let conn = Connection::open(&path).unwrap();
            set_state(&conn, schema::CONTENT_SKIPPED_SOURCES, 3);
            set_state(&conn, "future_key", 7);
            path
        };

        // 清空正文：两个描述正文同步的 key 一起删掉，其余 key 不动
        let cleared = with_skipped("cleared.db");
        clear_in(
            &Mutex::new(None),
            &IndexStatus::default().into(),
            &cleared,
            APP_ACCESS,
        )
        .unwrap();
        let conn = SessionIndex::open_reader(&cleared).unwrap().conn;
        assert_eq!(state(&conn, schema::CONTENT_SYNCED_AT), None);
        assert_eq!(state(&conn, schema::CONTENT_SKIPPED_SOURCES), None);
        assert_eq!(state(&conn, "app_heartbeat_at"), Some(111));
        assert_eq!(state(&conn, "future_key"), Some(7));
        drop(conn);

        // 格式重建：同样只删这两个 key
        let rebuilt = with_skipped("rebuilt.db");
        Connection::open(&rebuilt)
            .unwrap()
            .pragma_update(None, "user_version", INDEX_VERSION - 1)
            .unwrap();
        let index = SessionIndex::open(&rebuilt).unwrap();
        assert_eq!(format_version(&index.conn).unwrap(), INDEX_VERSION);
        assert_eq!(state(&index.conn, schema::CONTENT_SYNCED_AT), None);
        assert_eq!(state(&index.conn, schema::CONTENT_SKIPPED_SOURCES), None);
        assert_eq!(state(&index.conn, "app_heartbeat_at"), Some(111));
        assert_eq!(state(&index.conn, "future_key"), Some(7));
    }

    #[test]
    fn filtered_search_reports_the_stored_skipped_count() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        SessionIndex::open(&path)
            .unwrap()
            .replace_source("codex", "/a.jsonl", fp(1), &rows(&["needle"]))
            .unwrap();
        let search = |access: Access, query: &str| {
            search_filtered_in(
                &Mutex::new(None),
                &path,
                || true,
                access,
                query,
                &SearchFilter::default(),
                10,
                &SearchTask::default(),
            )
            .unwrap()
        };

        // 没有记录时按 0
        for access in [Access::ReadOnly, APP_ACCESS] {
            let found = search(access, "needle");
            assert_eq!(found.hits.len(), 1);
            assert_eq!((found.synced_at, found.skipped_sources), (None, 0));
        }

        {
            let conn = Connection::open(&path).unwrap();
            set_state(&conn, schema::CONTENT_SYNCED_AT, 222);
            set_state(&conn, schema::CONTENT_SKIPPED_SOURCES, 4);
        }
        for access in [Access::ReadOnly, APP_ACCESS] {
            // 有命中、无命中、短词查询都带出库里存的跳过数
            for query in ["needle", "absent", "ne"] {
                let found = search(access, query);
                assert_eq!(
                    (found.synced_at, found.skipped_sources),
                    (Some(222), 4),
                    "query {query}"
                );
            }
        }
    }

    // ── 子来源（子代理转录）的同步（spec「设计 3」，D78、D79、D98）──────────────

    /// 一行 Claude 记录；`sidechain` 时带 `isSidechain: true`（子代理转录里的记录都这样）
    fn claude_record(kind: &str, uuid: &str, text: &str, sidechain: bool) -> String {
        let record = serde_json::json!({
            "type": kind,
            "isSidechain": sidechain,
            "sessionId": "s",
            "uuid": uuid,
            "message": {
                "role": kind,
                "id": format!("msg-{uuid}"),
                "content": [{ "type": "text", "text": text }],
            },
        });
        format!("{record}\n")
    }

    /// `<dir>/<name>.jsonl` 一个 Claude 会话文件；`agents` 里的每一项在
    /// `<dir>/<name>/subagents/<agent>.jsonl` 写一份子代理转录。返回会话文件路径
    fn claude_session(dir: &Path, name: &str, agents: &[&str]) -> String {
        let session = dir.join(format!("{name}.jsonl"));
        fs::write(
            &session,
            claude_record("user", "u0", &format!("main body of {name}"), false),
        )
        .unwrap();
        for agent in agents {
            let transcript = dir
                .join(name)
                .join("subagents")
                .join(format!("{agent}.jsonl"));
            fs::create_dir_all(transcript.parent().unwrap()).unwrap();
            fs::write(
                &transcript,
                claude_record("user", "u1", &format!("subagent needle {agent}"), true)
                    + &claude_record("assistant", "a1", "subagent done", true),
            )
            .unwrap();
        }
        session.to_string_lossy().into_owned()
    }

    /// 这些 Claude 会话文件组成的一次完整扫描（claude 算完整，其余来源不算）
    fn claude_scan(sources: &[&str]) -> crate::session_manager::SessionScan {
        crate::session_manager::SessionScan {
            sessions: sources
                .iter()
                .map(|source| crate::session_manager::SessionMeta {
                    provider_id: "claude".into(),
                    session_id: (*source).into(),
                    title: None,
                    summary: None,
                    project_dir: None,
                    created_at: None,
                    last_active_at: None,
                    source_path: Some((*source).into()),
                    resume_command: None,
                })
                .collect(),
            complete_providers: HashSet::from(["claude".to_string()]),
        }
    }

    /// 按真实文件比指纹：指纹取文件长度，正文用 Claude 的 loader 读，子来源按
    /// [`SourceRows::child`] 产出行（与 [`check_source`] 相同，只是不做来源校验）
    fn check_claude_file(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        source_path: &str,
        parent: Option<(&str, &str)>,
    ) -> Checked<'static> {
        let Ok(meta) = fs::metadata(source_path) else {
            return Checked::Skipped;
        };
        let fingerprint = fp(meta.len() as i64);
        if stored_in(slot, path, "claude", source_path) == Some(fingerprint) {
            return Checked::Unchanged;
        }
        let file = PathBuf::from(source_path);
        let parent =
            parent.map(|(parent_path, agent)| (parent_path.to_string(), agent.to_string()));
        changed(fingerprint, move || {
            let messages = super::super::providers::claude::load_messages(&file)?;
            Ok(match parent {
                Some((parent_path, agent)) => SourceRows::child(parent_path, agent, &messages),
                None => SourceRows::main(&messages),
            })
        })
    }

    /// 写入一个 Claude 来源（事务体），并把来源路径记进 `writes`
    fn write_recorded(
        conn: &Connection,
        writes: &mut Vec<String>,
        source_path: &str,
        fingerprint: StoredFingerprint,
        rows: &SourceRows,
    ) -> rusqlite::Result<()> {
        writes.push(source_path.to_string());
        write_source_rows(conn, "claude", source_path, fingerprint, rows)
    }

    /// 不经过工作线程按 [`check_claude_file`] 同步一个来源，真正写入时把来源路径记进 `writes`
    #[cfg(unix)]
    fn index_claude_file(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        source_path: &str,
        parent: Option<(&str, &str)>,
        writes: &mut Vec<String>,
    ) -> SourceSync {
        sync_one(
            check_claude_file(slot, path, source_path, parent),
            |fingerprint, rows| {
                with_index_in(
                    slot,
                    path,
                    || true,
                    |index| {
                        index.idempotent_write(|conn| {
                            write_recorded(conn, writes, source_path, fingerprint, rows)
                        })
                    },
                )
            },
        )
    }

    /// 一轮同步：子来源由 [`children::discover`](crate::session_manager::children::discover)
    /// 在真实目录上找出（`incomplete` 里的父会话另记为没读全），单个来源按
    /// [`check_claude_file`] 比指纹、交给工作线程解析。返回本轮结果与真正写入过的来源（按写入顺序）
    fn claude_round(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        sources: &[&str],
        incomplete: &[&str],
    ) -> (SyncReport, Vec<String>) {
        let scan = claude_scan(sources);
        let mut children = crate::session_manager::children::discover(&scan.sessions);
        children.incomplete_parents.extend(
            incomplete
                .iter()
                .map(|parent| ("claude".to_string(), parent.to_string())),
        );
        let mut writes = Vec::new();
        let report = leased_round_children(
            slot,
            path,
            &|| true,
            scan,
            children,
            &mut |_, source_path, parent, _| check_claude_file(slot, path, source_path, parent),
            &mut |conn, _, source_path, fingerprint, rows| {
                write_recorded(conn, &mut writes, source_path, fingerprint, rows)
            },
            &mut || None,
        );
        (report, writes)
    }

    /// `indexed_sources` 里的 `(source_path, parent_path, agent)`，按 `source_path` 排序
    fn source_tree_of(path: &Path) -> Vec<(String, Option<String>, Option<String>)> {
        let conn = SessionIndex::open_reader(path).unwrap().conn;
        let mut stmt = conn
            .prepare(
                "SELECT source_path, parent_path, agent FROM indexed_sources
                 ORDER BY source_path",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    /// 某个来源在 text、tool、agent 三组正文表里各有几条原文
    fn scope_rows_of(path: &Path, source_path: &str) -> [i64; 3] {
        let conn = SessionIndex::open_reader(path).unwrap().conn;
        let id: i64 = conn
            .query_row(
                "SELECT id FROM indexed_sources WHERE source_path = ?1",
                [source_path],
                |row| row.get(0),
            )
            .unwrap();
        TABLE_GROUPS.map(|group| {
            conn.query_row(
                &format!(
                    "SELECT count(*) FROM {} WHERE id >= ?1 AND id < ?2",
                    group.body
                ),
                params![id << ROW_SHIFT, (id + 1) << ROW_SHIFT],
                |row| row.get(0),
            )
            .unwrap()
        })
    }

    #[test]
    fn sync_indexes_child_sources_and_removes_them_with_the_parent() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let sessions = dir.path().join("proj");
        fs::create_dir(&sessions).unwrap();
        let p = claude_session(&sessions, "p", &["agent-a", "workflows/wf/agent-b"]);
        let q = claude_session(&sessions, "q", &[]);
        let sub = |agent: &str| {
            Path::new(&p)
                .with_extension("")
                .join("subagents")
                .join(format!("{agent}.jsonl"))
                // `agent` 里的 `/` 也换成本机的分隔符
                .components()
                .collect::<PathBuf>()
                .to_string_lossy()
                .into_owned()
        };
        let (a, b) = (sub("agent-a"), sub("workflows/wf/agent-b"));
        let child = |source: &str, agent: &str| {
            (source.to_string(), Some(p.clone()), Some(agent.to_string()))
        };
        let full_tree = {
            let mut tree = vec![
                (p.clone(), None, None),
                (q.clone(), None, None),
                child(&a, "agent-a"),
                child(&b, "workflows/wf/agent-b"),
            ];
            tree.sort();
            tree
        };

        // 第一轮：每个主来源后面紧跟它的子来源；总数含子来源；子来源只有 agent_* 的行
        let (report, writes) = claude_round(&slot, &path, &[&p, &q], &[]);
        assert_eq!(report.end, SyncEnd::Completed);
        assert_eq!(
            (
                report.total,
                report.processed,
                report.changed,
                report.skipped
            ),
            (4, 4, 4, 0)
        );
        assert_eq!(writes, [p.clone(), a.clone(), b.clone(), q.clone()]);
        assert_eq!(source_tree_of(&path), full_tree);
        assert_eq!(scope_rows_of(&path, &p), [1, 0, 0]);
        assert_eq!(scope_rows_of(&path, &a), [0, 0, 2]);
        assert_eq!(scope_rows_of(&path, &b), [0, 0, 2]);
        let found = search_filtered_in(
            &slot,
            &path,
            || true,
            APP_ACCESS,
            "subagent needle",
            &SearchFilter {
                scopes: vec![SearchScope::Agent],
                ..SearchFilter::default()
            },
            10,
            &SearchTask::default(),
        )
        .unwrap();
        assert_eq!(
            found
                .hits
                .iter()
                .map(|hit| (hit.source_path.as_str(), hit.match_count))
                .collect::<Vec<_>>(),
            [(p.as_str(), 2)],
            "child hits are grouped under the parent session"
        );

        // 子代理文件没变：下一轮不重写；只改了父会话时只重写父会话
        let (report, writes) = claude_round(&slot, &path, &[&p, &q], &[]);
        assert_eq!((report.total, report.changed), (4, 0));
        assert!(writes.is_empty());
        let mut file = fs::OpenOptions::new().append(true).open(&p).unwrap();
        std::io::Write::write_all(
            &mut file,
            claude_record("assistant", "a0", "main answer", false).as_bytes(),
        )
        .unwrap();
        drop(file);
        let (report, writes) = claude_round(&slot, &path, &[&p, &q], &[]);
        assert_eq!((report.total, report.changed), (4, 1));
        assert_eq!(writes, std::slice::from_ref(&p));

        // 转录被删：父会话的子来源读全了，就跟着删；没读全时保留已收录的
        fs::remove_file(&b).unwrap();
        let (report, _) = claude_round(&slot, &path, &[&p, &q], &[&p]);
        assert_eq!(report.total, 3);
        assert_eq!(source_tree_of(&path), full_tree);
        let (report, _) = claude_round(&slot, &path, &[&p, &q], &[]);
        assert_eq!(report.total, 3);
        assert!(!source_tree_of(&path).contains(&child(&b, "workflows/wf/agent-b")));
        assert!(source_tree_of(&path).contains(&child(&a, "agent-a")));

        // 父会话从扫描结果里消失（会话文件被删）且这一轮 claude 扫描完整：父子一起删除
        let saved = fs::read(&p).unwrap();
        fs::remove_file(&p).unwrap();
        let (report, writes) = claude_round(&slot, &path, &[&q], &[]);
        assert_eq!((report.total, report.changed), (1, 0));
        assert!(writes.is_empty());
        assert_eq!(source_tree_of(&path), [(q.clone(), None, None)]);

        // 父会话回来：子来源重新收录；GUI 删除会话（forget_source）时连同子来源一起删
        fs::write(&p, saved).unwrap();
        let (report, writes) = claude_round(&slot, &path, &[&p, &q], &[]);
        assert_eq!((report.total, report.changed), (3, 2));
        assert_eq!(writes, [p.clone(), a.clone()]);
        forget_source_in(&slot, &path, &|| true, "claude", &p);
        assert_eq!(source_tree_of(&path), [(q.clone(), None, None)]);
        assert_eq!(
            group_counts(&SessionIndex::open_reader(&path).unwrap().conn)[2],
            [0, 0, 0]
        );
    }

    #[test]
    fn unreadable_child_source_counts_as_skipped() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let p = claude_session(dir.path(), "p", &["agent-a", "agent-b"]);
        let transcript = |agent: &str| {
            Path::new(&p)
                .with_extension("")
                .join("subagents")
                .join(format!("{agent}.jsonl"))
                .to_string_lossy()
                .into_owned()
        };
        let (a, b) = (transcript("agent-a"), transcript("agent-b"));
        let scan = claude_scan(&[&p]);
        let children = crate::session_manager::children::discover(&scan.sessions);
        assert_eq!(children.sources.len(), 2);

        // agent-a 读取失败（文件在发现之后被删），agent-b 来源校验不通过（真实的 check_source：
        // 临时目录不在 Claude 的会话目录下）：都计入跳过，主来源照常收录，这一轮仍算完整结束
        fs::remove_file(&a).unwrap();
        let mut revisions = super::super::search_revision::SqliteRevisions::default();
        let mut writes = Vec::new();
        let report = leased_round_children(
            &slot,
            &path,
            &|| true,
            scan,
            children,
            &mut |provider_id, source_path, parent, stored| {
                if source_path == b {
                    check_source(provider_id, source_path, parent, stored, &mut revisions)
                } else {
                    check_claude_file(&slot, &path, source_path, parent)
                }
            },
            &mut |conn, _, source_path, fingerprint, rows| {
                write_recorded(conn, &mut writes, source_path, fingerprint, rows)
            },
            &mut || None,
        );
        assert_eq!(report.end, SyncEnd::Completed);
        assert_eq!(
            (
                report.total,
                report.processed,
                report.changed,
                report.skipped
            ),
            (3, 3, 1, 2)
        );
        assert_eq!(writes, std::slice::from_ref(&p));
        assert_eq!(skipped_sources_of(&path), Some(2));
        assert_eq!(indexed_sources_of(&path), std::slice::from_ref(&p));

        // 读取失败（文件在、打不开）同样跳过，旧行与旧指纹保留
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut writes = Vec::new();
            assert_eq!(
                index_claude_file(&slot, &path, &b, Some((&p, "agent-b")), &mut writes),
                SourceSync::Rebuilt
            );
            fs::OpenOptions::new()
                .append(true)
                .open(&b)
                .and_then(|mut file| std::io::Write::write_all(&mut file, b"\n"))
                .unwrap();
            fs::set_permissions(&b, fs::Permissions::from_mode(0o0)).unwrap();
            let unreadable = fs::File::open(&b).is_err();
            let result = index_claude_file(&slot, &path, &b, Some((&p, "agent-b")), &mut writes);
            fs::set_permissions(&b, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(
                unreadable,
                "regression requires an unprivileged test process"
            );
            assert_eq!(result, SourceSync::Skipped);
            assert_eq!(scope_rows_of(&path, &b), [0, 0, 2]);
        }
    }

    #[test]
    fn background_sync_runs_only_when_enabled_and_idle() {
        let running = AtomicBool::new(false);
        let rerun = AtomicBool::new(false);
        let mut started = 0;
        let mut tick = |enabled: bool, due: bool| {
            background_sync_in(&running, &rerun, || enabled, due, || started += 1)
        };

        // 开关关闭：定时到了也不启动
        assert!(!tick(false, true));
        assert!(!running.load(Ordering::SeqCst));
        // 没到时间、也没有被推迟的同步：不启动
        assert!(!tick(true, false));
        // 开关开启、到时间、没有同步在跑：启动一轮
        assert!(tick(true, true));
        assert!(running.load(Ordering::SeqCst));
        // 已有同步在跑：跳过，不排重跑
        assert!(!tick(true, true));
        assert!(!rerun.load(Ordering::SeqCst));
        assert_eq!(started, 1);

        // 上一轮因取不到租约被推迟（留下了标记）：没到 10 分钟也在下一次心跳时重试
        running.store(false, Ordering::SeqCst);
        rerun.store(true, Ordering::SeqCst);
        let mut started = 0;
        assert!(!background_sync_in(
            &running,
            &rerun,
            || false,
            false,
            || started += 1
        ));
        assert!(background_sync_in(
            &running,
            &rerun,
            || true,
            false,
            || started += 1
        ));
        assert_eq!(started, 1);
        assert!(running.load(Ordering::SeqCst));
    }

    #[test]
    #[ignore = "manual synthetic search benchmark"]
    fn benchmark_short_search() {
        use std::time::Instant;
        let mut index = SessionIndex::open_in_memory().unwrap();
        let rows: Vec<_> = (0..5000)
            .map(|i| {
                row(
                    i,
                    format!(
                        "{} {}",
                        "普通对话 metadata and code ".repeat(100),
                        if i % 1000 == 0 { "代理" } else { "结束" }
                    ),
                )
            })
            .collect();
        index
            .replace_source("codex", "/bench", fp(1), &rows)
            .unwrap();
        let start = Instant::now();
        for _ in 0..20 {
            assert_eq!(index.search("代理", None, 10).unwrap()[0].match_count, 5);
        }
        let indexed = start.elapsed() / 20;
        let start = Instant::now();
        for _ in 0..20 {
            let count: i64 = index
                .conn
                .query_row(
                    "SELECT count(*) FROM message_body WHERE instr(text, '代理') > 0",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 5);
        }
        eprintln!(
            "5000 messages: indexed search+snippets {indexed:?}; original instr scan {:?}",
            start.elapsed() / 20
        );
        index.compact().unwrap();
        let pages = || {
            index
                .conn
                .query_row("PRAGMA page_count", [], |row| row.get::<_, u64>(0))
                .unwrap()
        };
        let with_short = pages();
        index
            .conn
            .execute_batch("DROP TABLE message_short; VACUUM;")
            .unwrap();
        eprintln!(
            "compacted pages (4096 bytes): with short index {with_short}, trigram only {}",
            pages()
        );
    }

    /// 合成正文：中英混排、长短不一，固定种子保证 v4 与 v5 用的是同一批数据。
    /// 词频按偏斜分布抽取，消息平均约 300 字符（实测数据为 30.4MB / 110,099 条）。
    fn synthetic_sessions(sessions: usize, messages: usize) -> Vec<Vec<MessageRow>> {
        const CHINESE: &str =
            "的 是 在 不 了 有 和 我们 这个 需要 一下 可以 没有 什么 问题 现在 已经 然后 \
            因为 所以 如果 但是 还是 修改 文件 代码 函数 测试 构建 部署 配置 模型 会话 索引 搜索 \
            正文 数据 数据库 表结构 版本 迁移 重建 缓存 请求 响应 超时 重试 错误 日志 提交 分支 \
            合并 发布 用户 界面 设置 开关 权限 路径 目录 命令 参数 结果 返回 检查 验证 优化 方案 \
            性能 体积 压缩 查询 排序 截断 摘录 高亮 进程 线程 事务 锁 租约 心跳 同步 增量 全量";
        const ENGLISH: &str = "the to a of and is in it for that this on with be you can \
            fn let mut pub impl struct use self return if else match Ok Err Some None \
            Result Option String Vec deploy session index search config provider error build \
            release commit branch merge test cargo rust tauri sqlite query token model claude \
            codex proxy request response timeout retry cache schema version migration async await";
        let chinese: Vec<&str> = CHINESE.split_whitespace().collect();
        let english: Vec<&str> = ENGLISH.split_whitespace().collect();
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % bound as u64) as usize
        };
        (0..sessions)
            .map(|_| {
                (0..messages)
                    .map(|index| {
                        // 大多数消息很短，少数很长
                        let target = match next(10) {
                            0..=5 => 10 + next(140),
                            6..=8 => 150 + next(450),
                            _ => 600 + next(1900),
                        };
                        let mut text = String::new();
                        while text.chars().count() < target {
                            // 两个均匀数相乘再缩放：靠前的词更常见
                            let (words, separator) = if next(3) == 0 {
                                (&chinese, "")
                            } else {
                                (&english, " ")
                            };
                            let n = words.len();
                            text.push_str(words[next(n) * next(n) / n]);
                            text.push_str(separator);
                            match next(40) {
                                0 => write!(text, "{} ", next(10_000)).unwrap(),
                                1 => text.push('\n'),
                                2 => text.push('，'),
                                _ => {}
                            }
                        }
                        MessageRow {
                            index,
                            role: if index % 2 == 0 { "user" } else { "assistant" },
                            text,
                        }
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    #[ignore = "manual index size benchmark"]
    fn benchmark_index_size() {
        let sessions = synthetic_sessions(250, 100);
        let chars: usize = sessions.iter().flatten().map(|row| row.text.len()).sum();

        // v4 结构：正文与 normalized 都存进 message_text，normalized 不在首列
        let v4 = Connection::open_in_memory().unwrap();
        v4.execute_batch(
            "CREATE TABLE indexed_sources (
                 id INTEGER PRIMARY KEY,
                 provider_id TEXT NOT NULL,
                 source_path TEXT NOT NULL,
                 modified_ns INTEGER,
                 len INTEGER NOT NULL,
                 UNIQUE (provider_id, source_path)
             );
             CREATE VIRTUAL TABLE message_text
                 USING fts5(text UNINDEXED, normalized, tokenize = 'trigram case_sensitive 1');
             CREATE VIRTUAL TABLE message_short USING fts5(
                 grams, content='', contentless_delete=1, detail=none, tokenize='ascii');",
        )
        .unwrap();
        for (source, rows) in sessions.iter().enumerate() {
            v4.execute(
                "INSERT INTO indexed_sources (provider_id, source_path, modified_ns, len)
                 VALUES ('codex', ?1, 1, 1)",
                [format!("/bench/{source}")],
            )
            .unwrap();
            let id = v4.last_insert_rowid();
            for row in rows {
                let rowid = (id << ROW_SHIFT) + row.index as i64;
                let normalized = row.text.to_lowercase();
                v4.execute(
                    "INSERT INTO message_text (rowid, text, normalized) VALUES (?1, ?2, ?3)",
                    params![rowid, row.text, normalized],
                )
                .unwrap();
                v4.execute(
                    "INSERT INTO message_short (rowid, grams) VALUES (?1, ?2)",
                    params![rowid, short_grams(&normalized, ShortTerms::All)],
                )
                .unwrap();
            }
        }
        v4.execute_batch(
            "INSERT INTO message_text (message_text) VALUES ('optimize');
             INSERT INTO message_short (message_short) VALUES ('optimize');
             VACUUM;",
        )
        .unwrap();

        let mut v5 = SessionIndex::open_in_memory().unwrap();
        for (source, rows) in sessions.iter().enumerate() {
            v5.replace_source("codex", &format!("/bench/{source}"), fp(1), rows)
                .unwrap();
        }
        v5.compact().unwrap();

        let pages = |conn: &Connection| {
            conn.query_row("PRAGMA page_count", [], |row| row.get::<_, u64>(0))
                .unwrap()
        };
        let (v4_pages, v5_pages) = (pages(&v4), pages(&v5.conn));
        eprintln!(
            "{} sessions, {} messages, {chars} bytes of text; compacted pages (4096 bytes): \
             v4 {v4_pages}, v5 {v5_pages} ({:.1}% of v4)",
            sessions.len(),
            sessions.iter().map(Vec::len).sum::<usize>(),
            v5_pages as f64 * 100.0 / v4_pages as f64
        );
        assert!(v5_pages * 4 <= v4_pages * 3, "v5 must be at most 75% of v4");
    }

    #[test]
    fn hold_index_reopens_when_target_path_changes() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let path_a = dir_a.path().join("session-index.db");
        let path_b = dir_b.path().join("session-index.db");
        let slot = Mutex::new(None);

        with_open_index(
            &slot,
            &path_a,
            APP_ACCESS,
            || Ok(()),
            |index| index.replace_source("codex", "/a.jsonl", fp(1), &rows(&["alpha needle"])),
        )
        .unwrap();
        // 切换目标路径后，槽内旧连接应自动关闭并重开到新路径，不写入旧库
        with_open_index(
            &slot,
            &path_b,
            APP_ACCESS,
            || Ok(()),
            |index| index.replace_source("codex", "/b.jsonl", fp(1), &rows(&["beta needle"])),
        )
        .unwrap();

        let reader_a = SessionIndex::open_reader(&path_a).unwrap();
        let reader_b = SessionIndex::open_reader(&path_b).unwrap();
        assert!(reader_a.search("beta", None, 10).unwrap().is_empty());
        assert_eq!(reader_a.search("alpha", None, 10).unwrap().len(), 1);
        assert!(reader_b.search("alpha", None, 10).unwrap().is_empty());
        assert_eq!(reader_b.search("beta", None, 10).unwrap().len(), 1);
    }
}
