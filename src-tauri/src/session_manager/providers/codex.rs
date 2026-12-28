use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::Value;

use crate::codex_config::{get_codex_config_dir, read_codex_config_text};
use crate::codex_rollout_file;
use crate::codex_state_db::{codex_state_db_is_lockable, codex_state_db_paths};
use crate::session_manager::model::{
    project_content, ContentRef, EventKind, ImageRef, MessageMeta, SessionBlock, ToolKind,
    ToolStatus,
};
use crate::session_manager::{SessionMessage, SessionMeta};

use super::blocks::{
    first_string_field, large_text_block, normalize_tool, preview, preview_chars,
    refine_shell_kind, summary_event_block, title_agent, title_ask, title_mcp, title_other,
    title_path, title_read, title_shell, title_todo, title_web, ToolSource, THINKING_PREVIEW_CHARS,
};
use super::codex_items::{
    apply_patch_rejected, command_from_value, diff_kind, diff_summary, diff_title, exec_title,
    image_from_url, local_image, opt_str, parse_apply_patch, parse_exec_script,
    parse_legacy_shell_output, same_command, status_from_str, strip_output_header,
    web_action_title, CallSpec, CommandInfo, Contents, FileChangeInfo, ItemRecord, RawItem,
    ResultSpec, Str,
};

use super::utils::{
    extract_text, parse_timestamp_to_ms, path_basename, read_head_tail_lines, truncate_summary,
    walk_dir_files, FileParseCache, JsonlSpan, LineSpans, ScanStatus, TITLE_MAX_CHARS,
};

const PROVIDER_ID: &str = "codex";
const CODEX_SESSION_INDEX_FILENAME: &str = "session_index.jsonl";
const VSCODE_CONTEXT_PREFIX: &str = "# Context from my IDE setup:";
const CODEX_REQUEST_MARKER: &str = "my request for codex";

static UUID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
        .unwrap()
});

#[derive(Deserialize)]
struct SessionIndexEntry {
    id: String,
    thread_name: String,
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let roots = session_roots();
    scan_sessions_in_roots_with_titles_and_status(&roots, &load_thread_titles(), status)
}

pub fn session_roots() -> Vec<PathBuf> {
    let config_dir = get_codex_config_dir();
    vec![
        config_dir.join("sessions"),
        config_dir.join("archived_sessions"),
    ]
}

#[cfg(test)]
fn scan_sessions_in_roots(roots: &[PathBuf]) -> Vec<SessionMeta> {
    let thread_titles = load_thread_titles();
    scan_sessions_in_roots_with_titles(roots, &thread_titles)
}

#[cfg(test)]
fn scan_sessions_in_roots_with_titles(
    roots: &[PathBuf],
    thread_titles: &HashMap<String, String>,
) -> Vec<SessionMeta> {
    scan_sessions_in_roots_with_titles_and_status(roots, thread_titles, &mut ScanStatus::default())
}

fn scan_sessions_in_roots_with_titles_and_status(
    roots: &[PathBuf],
    thread_titles: &HashMap<String, String>,
    status: &mut ScanStatus,
) -> Vec<SessionMeta> {
    let mut files = Vec::new();
    for root in roots {
        collect_jsonl_files_with_status(root, &mut files, status);
    }
    let files = codex_rollout_file::dedupe_siblings(files);

    // 缓存里只放文件本身解析出的结果；线程标题来自外部索引 / 数据库，
    // 每轮重新读取后再覆盖上去，和逐个调用 parse_session_with_titles 等价。
    let mut sessions = PARSE_CACHE.scan_with_status(files, scan_session_file, status);
    for meta in &mut sessions {
        if let Some(title) = thread_titles.get(&meta.session_id) {
            meta.title = Some(truncate_summary(title, TITLE_MAX_CHARS));
        }
    }
    sessions
}

/// 会话页每次打开都会全量扫描；没变过的文件直接复用上次的解析结果。
static PARSE_CACHE: LazyLock<FileParseCache> = LazyLock::new(FileParseCache::new);

fn load_thread_titles() -> HashMap<String, String> {
    let config_dir = get_codex_config_dir();
    let config_text = read_codex_config_text().unwrap_or_default();
    let db_paths: Vec<PathBuf> = codex_state_db_paths(&config_dir, &config_text)
        .into_iter()
        .filter(|path| codex_state_db_is_lockable(path))
        .collect();
    load_thread_titles_from_paths(&config_dir.join(CODEX_SESSION_INDEX_FILENAME), &db_paths)
}

fn load_thread_titles_from_paths(
    session_index_path: &Path,
    db_paths: &[PathBuf],
) -> HashMap<String, String> {
    let mut titles = load_thread_titles_from_session_index(session_index_path);
    for db_path in db_paths {
        titles.extend(load_thread_titles_from_db(db_path));
    }
    titles
}

fn load_thread_titles_from_session_index(index_path: &Path) -> HashMap<String, String> {
    if !index_path.exists() {
        return HashMap::new();
    }

    let file = match File::open(index_path) {
        Ok(file) => file,
        Err(err) => {
            log::warn!(
                "Failed to open Codex session index {}: {err}",
                index_path.display()
            );
            return HashMap::new();
        }
    };

    let reader = BufReader::new(file);
    let mut titles = HashMap::new();
    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => continue,
        };
        let Ok(entry) = serde_json::from_str::<SessionIndexEntry>(line.trim()) else {
            continue;
        };
        let id = entry.id.trim();
        let title = entry.thread_name.trim();
        if !id.is_empty() && !title.is_empty() {
            titles.insert(id.to_string(), title.to_string());
        }
    }

    titles
}

fn load_thread_titles_from_db(db_path: &Path) -> HashMap<String, String> {
    if !db_path.exists() {
        return HashMap::new();
    }

    let conn = match Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(conn) => conn,
        Err(err) => {
            log::warn!(
                "Failed to open Codex state database {}: {err}",
                db_path.display()
            );
            return HashMap::new();
        }
    };
    // Codex keeps this DB open and write-locked while running; without a busy
    // timeout a read during a write fails immediately and titles silently drop.
    if let Err(err) = conn.busy_timeout(Duration::from_secs(2)) {
        log::warn!(
            "Failed to set Codex state database busy timeout for {}: {err}",
            db_path.display()
        );
        return HashMap::new();
    }

    // Mirror Codex's own `distinct_thread_metadata_title`: keep a title only
    // when it differs from the first user message. Push the comparison into SQL
    // (NULL-safe) so we never SELECT the unbounded `first_user_message` blob —
    // it can grow large enough to OOM (openai/codex#29007).
    let mut stmt = match conn.prepare(
        "SELECT id, title FROM threads \
         WHERE title <> '' \
         AND (first_user_message IS NULL OR TRIM(title) <> TRIM(first_user_message))",
    ) {
        Ok(stmt) => stmt,
        Err(err) => {
            log::warn!(
                "Failed to prepare Codex thread title query for {}: {err}",
                db_path.display()
            );
            return HashMap::new();
        }
    };

    let rows = match stmt.query_map([], |row| {
        let id: String = row.get(0)?;
        let title: String = row.get(1)?;
        Ok((id, title))
    }) {
        Ok(rows) => rows,
        Err(err) => {
            log::warn!(
                "Failed to query Codex thread titles from {}: {err}",
                db_path.display()
            );
            return HashMap::new();
        }
    };

    rows.flatten()
        .filter_map(|(id, title)| {
            let id = id.trim();
            let title = title.trim();
            if id.is_empty() || title.is_empty() {
                None
            } else {
                Some((id.to_string(), title.to_string()))
            }
        })
        .collect()
}

// ─── 会话内容解析（设计 §4.2）────────────────────────────────────────────
//
// 一遍顺序读取 rollout，按「调用 → item_completed → 输出」维护状态机：
// 工具调用先落成 ToolCall 块并记下位置，之后到达的结构化项（CommandExecution、
// FileChange、McpToolCall…）挂在该调用上，输出到达时回填标题 / kind / diff，
// 再生成 ToolResult。大内容只给预览 + ContentRef（行字节区间 + JSON Pointer）。

/// 嗅探行首类型时最多看的字节数
const SNIFF_BYTES: usize = 512;
/// 注入型用户文本的前缀（AGENTS.md、环境上下文等，不是用户的提问）
const INJECTED_USER_PREFIXES: [&str; 4] = [
    "# AGENTS.md instructions",
    "<environment_context>",
    "<user_instructions>",
    "<turn_aborted>",
];

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    let reader = codex_rollout_file::open_reader(path)
        .map_err(|e| format!("Failed to open session file: {e}"))?;
    let mut lines = LineSpans::new(reader);
    let mut parser = RolloutParser::default();
    while let Some(line) = lines
        .next_line()
        .map_err(|e| format!("Failed to read session file: {e}"))?
    {
        let mut bytes = line.bytes;
        while let [rest @ .., b'\n' | b'\r'] = bytes {
            bytes = rest;
        }
        if !bytes.is_empty() {
            parser.process_line(bytes, line.span);
        }
    }
    Ok(parser.finish())
}

// ─── 行结构（只声明用得到的字段，其余跳过不分配）──────────────────────────

#[derive(Deserialize)]
struct Line<'a, P> {
    #[serde(default, borrow)]
    timestamp: Option<Str<'a>>,
    payload: P,
}

#[derive(Deserialize)]
struct Head<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<Str<'a>>,
    #[serde(default, borrow)]
    payload: Option<PayloadHead<'a>>,
}

#[derive(Deserialize)]
struct PayloadHead<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<Str<'a>>,
}

#[derive(Deserialize)]
struct MessagePayload<'a> {
    #[serde(default, borrow)]
    id: Option<Str<'a>>,
    #[serde(default, borrow)]
    role: Option<Str<'a>>,
    #[serde(default, borrow)]
    content: Option<Contents<'a>>,
    #[serde(default, borrow)]
    phase: Option<Str<'a>>,
}

#[derive(Deserialize)]
struct ReasoningPayload<'a> {
    #[serde(default, borrow)]
    id: Option<Str<'a>>,
    #[serde(default, borrow)]
    summary: Option<Contents<'a>>,
    #[serde(default, borrow)]
    content: Option<Contents<'a>>,
}

#[derive(Deserialize)]
struct FunctionCallPayload<'a> {
    #[serde(default, borrow)]
    id: Option<Str<'a>>,
    #[serde(default, borrow)]
    name: Option<Str<'a>>,
    #[serde(default, borrow)]
    namespace: Option<Str<'a>>,
    #[serde(default, borrow)]
    arguments: Option<Str<'a>>,
    #[serde(default, borrow)]
    call_id: Option<Str<'a>>,
}

#[derive(Deserialize)]
struct CustomCallPayload<'a> {
    #[serde(default, borrow)]
    id: Option<Str<'a>>,
    #[serde(default, borrow)]
    name: Option<Str<'a>>,
    #[serde(default, borrow)]
    input: Option<Str<'a>>,
    #[serde(default, borrow)]
    call_id: Option<Str<'a>>,
}

#[derive(Deserialize)]
struct OutputPayload<'a> {
    #[serde(default, borrow)]
    id: Option<Str<'a>>,
    #[serde(default, borrow)]
    call_id: Option<Str<'a>>,
    #[serde(default, borrow)]
    output: Option<Contents<'a>>,
}

#[derive(Deserialize)]
struct ActionPayload<'a> {
    #[serde(default, borrow)]
    id: Option<Str<'a>>,
    #[serde(default, borrow)]
    call_id: Option<Str<'a>>,
    #[serde(default, borrow)]
    status: Option<Str<'a>>,
    #[serde(default)]
    action: Option<Value>,
}

#[derive(Deserialize)]
struct AgentMessagePayload<'a> {
    #[serde(default, borrow)]
    id: Option<Str<'a>>,
    #[serde(default, borrow)]
    author: Option<Str<'a>>,
    #[serde(default, borrow)]
    content: Option<Contents<'a>>,
}

#[derive(Deserialize)]
struct TurnContextPayload<'a> {
    #[serde(default, borrow)]
    turn_id: Option<Str<'a>>,
    #[serde(default, borrow)]
    model: Option<Str<'a>>,
}

#[derive(Deserialize, Default, Clone, Copy)]
struct TokenUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cached_input_tokens: u64,
    #[serde(default)]
    cache_write_input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    reasoning_output_tokens: u64,
}

impl TokenUsage {
    fn add(&mut self, other: &TokenUsage) {
        self.input_tokens += other.input_tokens;
        self.cached_input_tokens += other.cached_input_tokens;
        self.cache_write_input_tokens += other.cache_write_input_tokens;
        self.output_tokens += other.output_tokens;
        self.reasoning_output_tokens += other.reasoning_output_tokens;
    }
}

#[derive(Deserialize)]
struct UsageRecordPayload<'a> {
    #[serde(default, borrow)]
    turn_id: Option<Str<'a>>,
    #[serde(default)]
    turn_token_usage: Option<TokenUsage>,
}

/// `thread_goal_updated`：Codex 把 `/goal` 的完整目标记在这里；注入上下文里超过
/// 700 字节的目标会被写成 `[objective omitted; exceeds the evidence limit]`
#[derive(Deserialize)]
struct GoalUpdatedPayload<'a> {
    #[serde(borrow)]
    goal: GoalPayload<'a>,
}

#[derive(Deserialize)]
struct GoalPayload<'a> {
    #[serde(default, borrow)]
    objective: Option<Str<'a>>,
    #[serde(default, borrow)]
    status: Option<Str<'a>>,
}

#[derive(Deserialize)]
struct CompactedPayload<'a> {
    #[serde(default, borrow)]
    message: Option<Str<'a>>,
}

#[derive(Deserialize)]
struct ThreadSettings<'a> {
    #[serde(default, borrow)]
    model: Option<Str<'a>>,
}

#[derive(Deserialize)]
struct TokenInfo {
    #[serde(default)]
    last_token_usage: Option<TokenUsage>,
}

/// item_completed 以外的 event_msg（task_started / task_complete / turn_aborted /
/// thread_settings_applied / token_count）
#[derive(Deserialize)]
struct EventPayload<'a> {
    #[serde(default, borrow)]
    turn_id: Option<Str<'a>>,
    #[serde(default)]
    reason: Option<Value>,
    #[serde(default, borrow)]
    thread_settings: Option<ThreadSettings<'a>>,
    #[serde(default)]
    info: Option<TokenInfo>,
}

#[derive(Deserialize)]
struct ItemCompletedPayload<'a> {
    #[serde(borrow)]
    item: RawItem<'a>,
}

fn owned(value: &Option<Str<'_>>) -> Option<String> {
    opt_str(value).map(str::to_string)
}

fn parse_ts(raw: Option<&Str<'_>>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(raw?.as_str())
        .ok()
        .map(|dt| dt.timestamp_millis())
}

/// 解析整行，只取 `timestamp` 与指定形状的 `payload`
fn parse_line<'a, P: Deserialize<'a>>(line: &'a [u8]) -> Option<(Option<i64>, P)> {
    let parsed: Line<'a, P> = serde_json::from_slice(line).ok()?;
    Some((parse_ts(parsed.timestamp.as_ref()), parsed.payload))
}

/// 从行首嗅探 `(顶层 type, payload.type)`，避免为分派把大行完整解析两遍。
/// Codex 写出的行形如 `{"timestamp":…,"ordinal":N,"type":"response_item","payload":{"type":"…",…`；
/// 键序不符时返回 `None`，由调用方退回完整解析。
fn sniff_types(line: &[u8]) -> Option<(&str, Option<&str>)> {
    let head = &line[..line.len().min(SNIFF_BYTES)];
    let head = match std::str::from_utf8(head) {
        Ok(head) => head,
        Err(e) => std::str::from_utf8(&head[..e.valid_up_to()]).ok()?,
    };
    let payload_at = head.find("\"payload\":")?;
    let top = quoted_value_after(&head[..payload_at], "\"type\":\"")?;
    let sub = head[payload_at + "\"payload\":".len()..]
        .trim_start()
        .strip_prefix('{')
        .map(str::trim_start)
        .and_then(|p| p.strip_prefix("\"type\":\""))
        .and_then(|p| p.split_once('"'))
        .map(|(ty, _)| ty);
    Some((top, sub))
}

fn quoted_value_after<'s>(haystack: &'s str, key: &str) -> Option<&'s str> {
    let start = haystack.find(key)? + key.len();
    haystack[start..].split_once('"').map(|(value, _)| value)
}

// ─── 状态机 ──────────────────────────────────────────────────────────────

/// 工具调用的来源形态，决定哪些结构化项能挂上来
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallFlavor {
    /// custom_tool_call(exec)：一段 JS，可能调用多条命令 / MCP / apply_patch
    Exec,
    /// function_call(exec_command/shell)、local_shell_call
    Shell,
    ApplyPatch,
    Mcp,
    Other,
}

struct PendingCall {
    msg_idx: usize,
    block_idx: usize,
    flavor: CallFlavor,
    /// 调用参数里能看到的命令，用来认领 CommandExecution
    cmds: Vec<String>,
    items: Vec<ItemRecord>,
}

/// 工具输出（去掉输出头后的正文 + 头里的结构化信息）
struct OutputInfo {
    text: String,
    full: Option<ContentRef>,
    exit_code: Option<i32>,
    duration_ms: Option<u64>,
    failed: bool,
    images: Vec<ImageRef>,
}

impl OutputInfo {
    fn from_contents(contents: Option<&Contents<'_>>, span: JsonlSpan) -> Self {
        let mut info = OutputInfo {
            text: String::new(),
            full: None,
            exit_code: None,
            duration_ms: None,
            failed: false,
            images: Vec::new(),
        };
        match contents {
            None => {}
            Some(Contents::Text(text)) => {
                let text = text.as_str();
                if let Some((body, exit_code, duration_ms)) = parse_legacy_shell_output(text) {
                    info.text = body;
                    info.exit_code = exit_code;
                    info.duration_ms = duration_ms;
                } else {
                    let header = strip_output_header(text);
                    info.text = header.body.to_string();
                    info.exit_code = header.exit_code;
                    info.duration_ms = header.duration_ms;
                    info.failed = header.failed;
                }
                info.full = Some(span.content_ref("/payload/output"));
            }
            Some(Contents::Items(items)) => {
                let mut pieces: Vec<(usize, &str)> = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    match item.kind() {
                        "input_image" | "image" => {
                            if let Some(url) = opt_str(&item.image_url) {
                                let pointer = format!("/payload/output/{i}/image_url");
                                info.images.extend(image_from_url(url, span, pointer));
                            }
                        }
                        _ => {
                            let Some(text) = opt_str(&item.text) else {
                                continue;
                            };
                            let header = strip_output_header(text);
                            info.exit_code = info.exit_code.or(header.exit_code);
                            info.duration_ms = info.duration_ms.or(header.duration_ms);
                            info.failed |= header.failed;
                            if !header.body.is_empty() {
                                pieces.push((i, header.body));
                            }
                        }
                    }
                }
                info.full = Some(span.content_ref(match pieces.as_slice() {
                    [(i, _)] => format!("/payload/output/{i}/text"),
                    _ => "/payload/output".to_string(),
                }));
                info.text = pieces.iter().map(|(_, t)| *t).collect();
            }
        }
        info
    }
}

#[derive(Default)]
struct RolloutParser {
    messages: Vec<SessionMessage>,
    turn_id: Option<String>,
    /// 最近一次看到的模型（turn_context / thread_settings_applied）
    last_model: Option<String>,
    /// 模型变了，等下一轮开始时输出 ModelChange 事件
    pending_model_event: Option<(String, Option<i64>)>,
    turn_models: HashMap<String, String>,
    turn_usage: HashMap<String, TokenUsage>,
    usage_from_records: bool,
    /// AgentMessage.phase（commentary / final_answer），按消息 id
    phases: HashMap<String, String>,
    calls: HashMap<String, PendingCall>,
    /// 已经输出结果的调用 id。Codex 0.119–0.128 的写入顺序是「调用 → 输出 →
    /// item_completed」，迟到的 item_completed 按 id 命中这里时只回填退出码 / 耗时，
    /// 不再单独成一个步骤（否则同一条命令会显示两次）
    finished: HashSet<String>,
    /// 还没等到输出的调用（按出现顺序）
    open: Vec<String>,
    /// 并行 exec 时归属不明的 CommandExecution，等输出到达时按内容认领
    pool: Vec<CommandInfo>,
    /// 紧跟的 web_search_call 没有 id 时借用 WebSearch 项的 id
    last_web_search_id: Option<String>,
    /// 刚输出的 compaction 事件（compacted / compaction / ContextCompaction 去重）
    last_compaction: Option<usize>,
    /// 上一次输出的目标（目标, 状态）：每轮结算用量都会再记一次，没变就不重复显示
    last_goal: Option<(String, String)>,
}

impl RolloutParser {
    fn process_line(&mut self, line: &[u8], span: JsonlSpan) {
        let (top, sub): (Cow<str>, Option<Cow<str>>) = match sniff_types(line) {
            Some((top, Some(sub))) => (Cow::Borrowed(top), Some(Cow::Borrowed(sub))),
            Some((top, None)) if !matches!(top, "response_item" | "event_msg") => {
                (Cow::Borrowed(top), None)
            }
            _ => {
                let Ok(head) = serde_json::from_slice::<Head>(line) else {
                    return;
                };
                let Some(top) = head.ty else {
                    return;
                };
                (top.0, head.payload.and_then(|p| p.ty).map(|t| t.0))
            }
        };
        let sub = sub.as_deref().unwrap_or_default();
        match top.as_ref() {
            "response_item" => self.response_item(sub, line, span),
            "event_msg" => self.event_msg(sub, line, span),
            "turn_context" => {
                if let Some((_, p)) = parse_line::<TurnContextPayload>(line) {
                    if let Some(turn) = owned(&p.turn_id) {
                        self.start_turn(turn);
                    }
                    if let Some(model) = owned(&p.model) {
                        if let Some(turn) = &self.turn_id {
                            self.turn_models.insert(turn.clone(), model.clone());
                        }
                        self.last_model = Some(model);
                    }
                }
            }
            "token_usage_record" => {
                if let Some((_, p)) = parse_line::<UsageRecordPayload>(line) {
                    self.usage_from_records = true;
                    let turn = owned(&p.turn_id).or_else(|| self.turn_id.clone());
                    if let (Some(turn), Some(usage)) = (turn, p.turn_token_usage) {
                        self.turn_usage.insert(turn, usage);
                    }
                }
            }
            "compacted" => {
                if let Some((ts, p)) = parse_line::<CompactedPayload>(line) {
                    let summary = opt_str(&p.message)
                        .filter(|m| !m.trim().is_empty())
                        .map(|m| {
                            summary_event_block(EventKind::Compaction, m, || {
                                Some(span.content_ref("/payload/message"))
                            })
                        });
                    self.compaction_event(ts, summary);
                }
            }
            // session_meta / world_state / inter_agent_communication_metadata …：不产生消息
            _ => {}
        }
    }

    fn response_item(&mut self, sub: &str, line: &[u8], span: JsonlSpan) {
        match sub {
            "message" => {
                if let Some((ts, p)) = parse_line::<MessagePayload>(line) {
                    self.on_message(p, ts, span);
                }
            }
            "reasoning" => {
                if let Some((ts, p)) = parse_line::<ReasoningPayload>(line) {
                    self.on_reasoning(p, ts, span);
                }
            }
            "function_call" => {
                if let Some((ts, p)) = parse_line::<FunctionCallPayload>(line) {
                    self.on_function_call(p, ts, span);
                }
            }
            "custom_tool_call" => {
                if let Some((ts, p)) = parse_line::<CustomCallPayload>(line) {
                    self.on_custom_call(p, ts, span);
                }
            }
            "function_call_output" | "custom_tool_call_output" => {
                if let Some((ts, p)) = parse_line::<OutputPayload>(line) {
                    self.on_output(p, ts, span);
                }
            }
            "local_shell_call" => {
                if let Some((ts, p)) = parse_line::<ActionPayload>(line) {
                    self.on_local_shell(p, ts, span);
                }
            }
            "web_search_call" => {
                if let Some((ts, p)) = parse_line::<ActionPayload>(line) {
                    self.on_web_search(p, ts);
                }
            }
            "compaction" => {
                if let Some((ts, _)) = parse_line::<serde::de::IgnoredAny>(line) {
                    self.compaction_event(ts, None);
                }
            }
            "agent_message" => {
                if let Some((ts, p)) = parse_line::<AgentMessagePayload>(line) {
                    self.on_agent_message(p, ts);
                }
            }
            _ => {}
        }
    }

    fn event_msg(&mut self, sub: &str, line: &[u8], span: JsonlSpan) {
        if sub == "item_completed" {
            if let Some((ts, p)) = parse_line::<ItemCompletedPayload>(line) {
                self.on_item(p.item, ts, span);
            }
            return;
        }
        if sub == "thread_goal_updated" {
            if let Some((ts, p)) = parse_line::<GoalUpdatedPayload>(line) {
                self.on_goal(p.goal, ts);
            }
            return;
        }
        if !matches!(
            sub,
            "task_started"
                | "task_complete"
                | "turn_aborted"
                | "thread_settings_applied"
                | "token_count"
        ) {
            return;
        }
        let Some((ts, p)) = parse_line::<EventPayload>(line) else {
            return;
        };
        match sub {
            "task_started" => {
                if let Some(turn) = owned(&p.turn_id) {
                    self.start_turn(turn);
                }
            }
            "task_complete" => self.flush_pool(ts),
            "turn_aborted" => {
                let reason = match p.reason {
                    Some(Value::String(reason)) => reason,
                    Some(other) if !other.is_null() => other.to_string(),
                    _ => "interrupted".to_string(),
                };
                self.abort_turn(ts, reason);
            }
            "thread_settings_applied" => {
                if let Some(model) = p.thread_settings.as_ref().and_then(|s| owned(&s.model)) {
                    self.note_model(model, ts);
                }
            }
            "token_count" => {
                if self.usage_from_records {
                    return;
                }
                let usage = p.info.and_then(|i| i.last_token_usage);
                if let (Some(turn), Some(usage)) = (self.turn_id.clone(), usage) {
                    self.turn_usage.entry(turn).or_default().add(&usage);
                }
            }
            _ => {}
        }
    }

    /// 目标或状态变了才输出一个 Goal 事件，完整目标作为事件的正文
    fn on_goal(&mut self, goal: GoalPayload<'_>, ts: Option<i64>) {
        let Some(objective) = owned(&goal.objective).filter(|o| !o.trim().is_empty()) else {
            return;
        };
        let status = owned(&goal.status).unwrap_or_default();
        let key = (objective, status);
        if self.last_goal.as_ref() == Some(&key) {
            return;
        }
        let (objective, status) = key.clone();
        self.last_goal = Some(key);
        let status = (!status.is_empty()).then_some(status);
        self.push(
            "system",
            ts,
            None,
            vec![
                SessionBlock::event(EventKind::Goal, status, None),
                SessionBlock::text(objective),
            ],
            false,
        );
    }

    // ─── 轮次 ────────────────────────────────────────────────────────

    fn start_turn(&mut self, turn: String) {
        if self.turn_id.as_deref() != Some(turn.as_str()) {
            self.flush_pool(None);
            if let Some(model) = &self.last_model {
                self.turn_models
                    .entry(turn.clone())
                    .or_insert_with(|| model.clone());
            }
            self.turn_id = Some(turn);
        }
        self.flush_model_event();
    }

    /// 模型与上一个不同才记一次 ModelChange（第一次只作为基准）
    fn note_model(&mut self, model: String, ts: Option<i64>) {
        if self.last_model.as_ref().is_some_and(|last| *last != model) {
            self.pending_model_event = Some((model.clone(), ts));
        }
        self.last_model = Some(model);
    }

    fn flush_model_event(&mut self) {
        if let Some((model, ts)) = self.pending_model_event.take() {
            self.push(
                "system",
                ts,
                None,
                vec![SessionBlock::event(
                    EventKind::ModelChange,
                    Some(model),
                    None,
                )],
                false,
            );
        }
    }

    fn abort_turn(&mut self, ts: Option<i64>, reason: String) {
        for call_id in std::mem::take(&mut self.open) {
            if let Some(call) = self.calls.remove(&call_id) {
                self.finish_call(call_id, call, None, ts, None, true);
            }
        }
        self.flush_pool(ts);
        self.push(
            "system",
            ts,
            None,
            vec![SessionBlock::event(EventKind::Aborted, Some(reason), None)],
            false,
        );
    }

    /// `summary` 为带摘要的 Compaction 事件块（`compacted` 记录）；其余来源只标记发生过压缩。
    fn compaction_event(&mut self, ts: Option<i64>, summary: Option<SessionBlock>) {
        if let Some(idx) = self.last_compaction {
            // 同一次压缩的多种记录：补上缺的摘要即可
            if let (Some(first), Some(summary)) = (self.messages[idx].blocks.first_mut(), summary) {
                if matches!(first, SessionBlock::Event { text: None, .. }) {
                    *first = summary;
                }
            }
            return;
        }
        let block =
            summary.unwrap_or_else(|| SessionBlock::event(EventKind::Compaction, None, None));
        let idx = self.push("system", ts, None, vec![block], false);
        self.last_compaction = Some(idx);
    }

    // ─── 消息输出 ────────────────────────────────────────────────────

    fn push(
        &mut self,
        role: &str,
        ts: Option<i64>,
        id: Option<String>,
        blocks: Vec<SessionBlock>,
        injected: bool,
    ) -> usize {
        self.flush_model_event();
        self.last_compaction = None;
        self.messages.push(SessionMessage {
            role: role.to_string(),
            ts,
            id,
            turn_id: self.turn_id.clone(),
            injected,
            blocks,
            ..SessionMessage::default()
        });
        self.messages.len() - 1
    }

    /// 助手侧块：前一条是同一轮「只有思考」的助手消息时并入，否则新起一条。
    /// 返回 `(消息下标, 首个新块下标)`。
    fn push_assistant(
        &mut self,
        ts: Option<i64>,
        id: Option<String>,
        blocks: Vec<SessionBlock>,
    ) -> (usize, usize) {
        self.flush_model_event();
        let turn_id = self.turn_id.clone();
        if let Some(last) = self.messages.last_mut() {
            let thinking_only = !last.blocks.is_empty()
                && last
                    .blocks
                    .iter()
                    .all(|b| matches!(b, SessionBlock::Thinking { .. }));
            if last.role == "assistant" && last.turn_id == turn_id && thinking_only {
                let start = last.blocks.len();
                last.blocks.extend(blocks);
                last.ts = ts.or(last.ts);
                if id.is_some() {
                    last.id = id;
                }
                self.last_compaction = None;
                return (self.messages.len() - 1, start);
            }
        }
        (self.push("assistant", ts, id, blocks, false), 0)
    }

    fn on_message(&mut self, p: MessagePayload<'_>, ts: Option<i64>, span: JsonlSpan) {
        let id = owned(&p.id);
        let Some(contents) = p.content.as_ref() else {
            return;
        };
        match opt_str(&p.role).unwrap_or_default() {
            "user" => self.on_user_message(contents, id, ts, span),
            "assistant" => {
                let text = contents.joined_text("\n");
                if text.trim().is_empty() {
                    return;
                }
                let (idx, _) = self.push_assistant(ts, id, vec![SessionBlock::text(text)]);
                if let Some(phase) = owned(&p.phase) {
                    self.messages[idx]
                        .meta
                        .get_or_insert_with(MessageMeta::default)
                        .stop_reason = Some(phase);
                }
            }
            // developer / system：系统注入，默认隐藏；超长时只放预览 + 引用
            _ => {
                let text = contents.joined_text("\n");
                if !text.trim().is_empty() {
                    let block = large_text_block(text, || {
                        Some(span.content_ref(contents.text_pointer("/payload/content")))
                    });
                    self.push("system", ts, id, vec![block], true);
                }
            }
        }
    }

    fn on_user_message(
        &mut self,
        contents: &Contents<'_>,
        id: Option<String>,
        ts: Option<i64>,
        span: JsonlSpan,
    ) {
        let mut blocks = Vec::new();
        // (注入文本, 在行内的 JSON Pointer)
        let mut injected: Vec<(String, String)> = Vec::new();
        let mut pending_text: Vec<String> = Vec::new();
        let flush_text = |pending: &mut Vec<String>, blocks: &mut Vec<SessionBlock>| {
            if !pending.is_empty() {
                blocks.push(SessionBlock::text(pending.join("\n")));
                pending.clear();
            }
        };
        let mut handle_text = |text: &str, pointer: String, pending: &mut Vec<String>| {
            let trimmed = text.trim();
            if trimmed.is_empty() || is_image_wrapper(trimmed) {
                return;
            }
            if INJECTED_USER_PREFIXES
                .iter()
                .any(|p| trimmed.starts_with(p))
                || is_wrapped_in_tag(trimmed)
            {
                injected.push((text.to_string(), pointer));
            } else if trimmed.starts_with(VSCODE_CONTEXT_PREFIX) {
                match extract_codex_prompt_from_ide_context(trimmed) {
                    Some(prompt) => pending.push(prompt),
                    None => injected.push((text.to_string(), pointer)),
                }
            } else {
                pending.push(text.to_string());
            }
        };
        match contents {
            Contents::Text(text) => handle_text(
                text.as_str(),
                "/payload/content".to_string(),
                &mut pending_text,
            ),
            Contents::Items(items) => {
                for (i, item) in items.iter().enumerate() {
                    if matches!(item.kind(), "input_image" | "image") {
                        let pointer = format!("/payload/content/{i}/image_url");
                        if let Some(image) = opt_str(&item.image_url)
                            .and_then(|url| image_from_url(url, span, pointer))
                        {
                            flush_text(&mut pending_text, &mut blocks);
                            blocks.push(SessionBlock::Image { image });
                        }
                    } else if let Some(text) = opt_str(&item.text) {
                        handle_text(
                            text,
                            format!("/payload/content/{i}/text"),
                            &mut pending_text,
                        );
                    }
                }
            }
        }
        flush_text(&mut pending_text, &mut blocks);

        if !injected.is_empty() {
            // 每段注入文本单独成块，超长的（AGENTS.md 之类）只放预览 + 引用
            let injected_blocks = injected
                .into_iter()
                .map(|(text, pointer)| large_text_block(text, || Some(span.content_ref(pointer))))
                .collect();
            self.push("user", ts, id.clone(), injected_blocks, true);
        }
        if !blocks.is_empty() {
            self.push("user", ts, id, blocks, false);
        }
    }

    fn on_reasoning(&mut self, p: ReasoningPayload<'_>, ts: Option<i64>, span: JsonlSpan) {
        let summary = p
            .summary
            .as_ref()
            .map(|s| s.joined_text("\n\n"))
            .unwrap_or_default();
        let content = p
            .content
            .as_ref()
            .map(|c| c.joined_text("\n\n"))
            .unwrap_or_default();
        let redacted = summary.trim().is_empty() && content.trim().is_empty();
        if redacted && self.last_block_is_redacted_thinking() {
            return;
        }
        let text = preview_chars(&content, THINKING_PREVIEW_CHARS);
        let full = match p.content.as_ref() {
            Some(c) if text.truncated => Some(span.content_ref(c.text_pointer("/payload/content"))),
            _ => None,
        };
        let block = SessionBlock::Thinking {
            text: text.text,
            summary: (!summary.trim().is_empty()).then_some(summary),
            redacted,
            duration_ms: None,
            full,
        };
        self.push_assistant(ts, owned(&p.id), vec![block]);
    }

    fn last_block_is_redacted_thinking(&self) -> bool {
        self.messages.last().is_some_and(|m| {
            m.role == "assistant"
                && m.turn_id == self.turn_id
                && matches!(
                    m.blocks.last(),
                    Some(SessionBlock::Thinking { redacted: true, .. })
                )
        })
    }

    fn on_agent_message(&mut self, p: AgentMessagePayload<'_>, ts: Option<i64>) {
        let text = p
            .content
            .as_ref()
            .map(|c| c.joined_text("\n"))
            .unwrap_or_default();
        let text = text.trim();
        let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
        let author = opt_str(&p.author).unwrap_or_default();
        let event = if author.is_empty() {
            first.trim().to_string()
        } else {
            format!("{author}: {}", first.trim())
        };
        let mut blocks = vec![SessionBlock::event(EventKind::SubAgent, Some(event), None)];
        if !rest.trim().is_empty() {
            blocks.push(SessionBlock::text(rest.trim().to_string()));
        }
        self.push("system", ts, owned(&p.id), blocks, false);
    }

    fn on_web_search(&mut self, p: ActionPayload<'_>, ts: Option<i64>) {
        let id = owned(&p.id)
            .or_else(|| self.last_web_search_id.take())
            .unwrap_or_else(|| format!("ws_{}", self.messages.len()));
        self.last_web_search_id = None;
        let action = p.action.unwrap_or(Value::Null);
        let input = if action.is_null() {
            String::new()
        } else {
            action.to_string()
        };
        let status = match opt_str(&p.status).map(status_from_str) {
            Some(ToolStatus::Error) => ToolStatus::Error,
            Some(ToolStatus::Interrupted) => ToolStatus::Interrupted,
            _ => ToolStatus::Success,
        };
        let call = CallSpec::new(
            id.clone(),
            "web_search",
            ToolKind::Web,
            web_action_title(&action),
            &input,
        );
        let result = ResultSpec::empty(id.clone(), status);
        self.push_assistant(ts, Some(id), vec![call.into_block(), result.into_block()]);
    }

    // ─── 工具调用 ────────────────────────────────────────────────────

    fn register_call(
        &mut self,
        ts: Option<i64>,
        id: Option<String>,
        call_id: String,
        block: SessionBlock,
        flavor: CallFlavor,
        cmds: Vec<String>,
    ) {
        let (msg_idx, block_idx) = self.push_assistant(ts, id, vec![block]);
        self.open.retain(|c| *c != call_id);
        self.open.push(call_id.clone());
        self.calls.insert(
            call_id,
            PendingCall {
                msg_idx,
                block_idx,
                flavor,
                cmds,
                items: Vec::new(),
            },
        );
    }

    fn on_function_call(&mut self, p: FunctionCallPayload<'_>, ts: Option<i64>, span: JsonlSpan) {
        let name = opt_str(&p.name).unwrap_or("unknown");
        let namespace = opt_str(&p.namespace);
        let arguments = opt_str(&p.arguments).unwrap_or_default();
        let args: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
        let call_id = owned(&p.call_id)
            .or_else(|| owned(&p.id))
            .unwrap_or_default();

        let normalized = normalize_tool(ToolSource::Codex, name, namespace);
        let str_arg = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        };
        let mut detail = None;
        let mut cmds = Vec::new();
        let mut flavor = CallFlavor::Other;
        let mut kind = normalized.kind;
        let title = match kind {
            ToolKind::Mcp => {
                flavor = CallFlavor::Mcp;
                detail = first_string_field(&args);
                title_mcp(normalized.server.as_deref().unwrap_or("mcp"), name)
            }
            ToolKind::Shell if name == "write_stdin" => match str_arg("chars") {
                Some(chars) => title_shell(chars),
                None => match args.get("session_id") {
                    Some(id) if !id.is_null() => format!("session {id}"),
                    _ => title_other(name),
                },
            },
            ToolKind::Shell => {
                flavor = CallFlavor::Shell;
                let cmd = args
                    .get("cmd")
                    .or_else(|| args.get("command"))
                    .map(command_from_value)
                    .unwrap_or_default();
                detail = str_arg("workdir").map(str::to_string);
                kind = refine_shell_kind(&cmd);
                let title = title_shell(&cmd);
                if !cmd.is_empty() {
                    cmds.push(cmd);
                }
                title
            }
            ToolKind::Ask => {
                let question = args
                    .get("questions")
                    .and_then(Value::as_array)
                    .and_then(|q| q.first())
                    .and_then(|q| {
                        ["title", "question", "header"]
                            .iter()
                            .find_map(|k| q.get(*k).and_then(Value::as_str))
                    })
                    .or_else(|| str_arg("question"));
                question.map(title_ask).unwrap_or_else(|| title_other(name))
            }
            ToolKind::Agent => {
                detail = str_arg("model").map(str::to_string);
                ["task_name", "description", "agent_type", "target", "name"]
                    .iter()
                    .find_map(|k| str_arg(k))
                    .map(title_agent)
                    .unwrap_or_else(|| title_other(name))
            }
            ToolKind::Todo => {
                let count = args
                    .get("plan")
                    .or_else(|| args.get("todos"))
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                title_todo(count)
            }
            ToolKind::Read | ToolKind::Write | ToolKind::Edit => {
                match str_arg("path").or_else(|| str_arg("file_path")) {
                    Some(path) if kind == ToolKind::Read => {
                        let num = |k: &str| args.get(k).and_then(Value::as_u64);
                        let (title, range) = title_read(path, num("offset"), num("limit"));
                        detail = range;
                        title
                    }
                    Some(path) => title_path(path),
                    None => title_other(name),
                }
            }
            ToolKind::Web => ["query", "url", "q"]
                .iter()
                .find_map(|k| str_arg(k))
                .map(|q| title_web(&[q]))
                .unwrap_or_else(|| title_other(name)),
            _ => {
                detail = first_string_field(&args);
                title_other(name)
            }
        };

        let block = CallSpec {
            detail,
            server: normalized.server,
            input_ref: Some(span.content_ref("/payload/arguments")),
            ..CallSpec::new(call_id.clone(), name, kind, title, arguments)
        }
        .into_block();
        self.register_call(ts, owned(&p.id), call_id, block, flavor, cmds);
    }

    fn on_custom_call(&mut self, p: CustomCallPayload<'_>, ts: Option<i64>, span: JsonlSpan) {
        let name = opt_str(&p.name).unwrap_or("unknown");
        let input = opt_str(&p.input).unwrap_or_default();
        let call_id = owned(&p.call_id)
            .or_else(|| owned(&p.id))
            .unwrap_or_default();

        let mut spec = CallSpec {
            input_ref: Some(span.content_ref("/payload/input")),
            ..CallSpec::new(
                call_id.clone(),
                name,
                ToolKind::Other,
                title_other(name),
                input,
            )
        };
        let (flavor, cmds) = match name {
            "exec" => {
                let script = parse_exec_script(input);
                let (kind, title) = exec_title(&script, input);
                spec.kind = kind;
                spec.title = title;
                spec.detail = script.workdir.clone();
                spec.server = script.mcp.as_ref().map(|(server, _)| server.clone());
                (CallFlavor::Exec, script.cmds)
            }
            "apply_patch" => {
                // 先按补丁文本统计；匹配到 FileChange 时再用其 unified_diff 替换
                let diff = diff_summary(
                    parse_apply_patch(input),
                    Some(span.content_ref("/payload/input")),
                );
                spec.kind = diff_kind(&diff);
                spec.title = diff_title(&diff);
                spec.diff = Some(diff);
                (CallFlavor::ApplyPatch, Vec::new())
            }
            _ => {
                let normalized = normalize_tool(ToolSource::Codex, name, None);
                spec.kind = normalized.kind;
                spec.server = normalized.server;
                (CallFlavor::Other, Vec::new())
            }
        };
        let block = spec.into_block();
        self.register_call(ts, owned(&p.id), call_id, block, flavor, cmds);
    }

    fn on_local_shell(&mut self, p: ActionPayload<'_>, ts: Option<i64>, span: JsonlSpan) {
        let action = p.action.unwrap_or(Value::Null);
        let cmd = action
            .get("command")
            .map(command_from_value)
            .unwrap_or_default();
        let input = action.to_string();
        let call_id = owned(&p.call_id)
            .or_else(|| owned(&p.id))
            .unwrap_or_default();
        let block = CallSpec {
            detail: action
                .get("working_directory")
                .and_then(Value::as_str)
                .map(str::to_string),
            input_ref: Some(span.content_ref("/payload/action")),
            ..CallSpec::new(
                call_id.clone(),
                "local_shell",
                refine_shell_kind(&cmd),
                title_shell(&cmd),
                &input,
            )
        }
        .into_block();
        let cmds = if cmd.is_empty() {
            Vec::new()
        } else {
            vec![cmd]
        };
        self.register_call(ts, owned(&p.id), call_id, block, CallFlavor::Shell, cmds);
    }

    // ─── 结构化项 ────────────────────────────────────────────────────

    fn on_item(&mut self, item: RawItem<'_>, ts: Option<i64>, span: JsonlSpan) {
        match item.ty.as_str() {
            "AgentMessage" => {
                if let (Some(id), Some(phase)) = (owned(&item.id), owned(&item.phase)) {
                    self.phases.insert(id, phase);
                }
                return;
            }
            "ContextCompaction" => {
                self.compaction_event(ts, None);
                return;
            }
            "WebSearch" => {
                // 紧跟的 web_search_call 已带 action，这里只借 id
                self.last_web_search_id = owned(&item.id);
                return;
            }
            _ => {}
        }
        let item_id = owned(&item.id).unwrap_or_default();
        let Some(record) = item.into_record(span) else {
            return;
        };

        // 1. id 直接命中调用：exec_command 的 CommandExecution、McpToolCall、sleep 的 Extension
        if let Some(call) = self.calls.get_mut(&item_id) {
            call.items.push(record);
            return;
        }
        // 1b. 调用已经随输出结束（输出先于 item_completed 到达）：只回填，不再成步骤
        if !item_id.is_empty() && self.finished.contains(&item_id) {
            if let ItemRecord::Command(info) = &record {
                self.backfill_finished_result(&item_id, info);
            }
            return;
        }
        // 2. 按类型挂到最近的未完成调用
        let claim = match &record {
            ItemRecord::Command(info) => self.claim_command(info),
            ItemRecord::FileChange(_) => Claim::from(
                self.latest_open(&[CallFlavor::ApplyPatch])
                    .or_else(|| self.latest_open(&[CallFlavor::Exec])),
            ),
            ItemRecord::Mcp(_) | ItemRecord::Web(_) => {
                Claim::from(self.latest_open(&[CallFlavor::Exec]))
            }
            ItemRecord::ImageView { .. } => Claim::from(self.open.last().cloned()),
        };
        match (claim, record) {
            (Claim::Pool, ItemRecord::Command(info)) => self.pool.push(info),
            (Claim::Call(call_id), record) => match self.calls.get_mut(&call_id) {
                Some(call) => call.items.push(record),
                None => self.emit_standalone(record, ts),
            },
            (_, record) => self.emit_standalone(record, ts),
        }
    }

    fn latest_open(&self, flavors: &[CallFlavor]) -> Option<String> {
        self.open
            .iter()
            .rev()
            .find(|id| {
                self.calls
                    .get(*id)
                    .is_some_and(|c| flavors.contains(&c.flavor))
            })
            .cloned()
    }

    /// CommandExecution 归属：命令文本匹配的调用 → 唯一一个看不出命令的调用 →
    /// 多个看不出命令的调用（先放池子）→ 都不是（后台进程结束等，单独成块）
    fn claim_command(&self, info: &CommandInfo) -> Claim {
        let candidates: Vec<(&String, &PendingCall)> = self
            .open
            .iter()
            .rev()
            .filter_map(|id| self.calls.get(id).map(|c| (id, c)))
            .filter(|(_, c)| matches!(c.flavor, CallFlavor::Exec | CallFlavor::Shell))
            .collect();
        if let Some((id, _)) = candidates
            .iter()
            .find(|(_, c)| c.cmds.iter().any(|cmd| same_command(cmd, &info.command)))
        {
            return Claim::Call((*id).clone());
        }
        let unknown: Vec<&String> = candidates
            .iter()
            .filter(|(_, c)| c.cmds.is_empty())
            .map(|(id, _)| *id)
            .collect();
        match unknown.as_slice() {
            [] => Claim::None,
            [id] => Claim::Call((*id).clone()),
            _ => Claim::Pool,
        }
    }

    /// 迟到的 CommandExecution：把退出码、耗时补进已输出的结果（只补缺的字段）
    fn backfill_finished_result(&mut self, call_id: &str, info: &CommandInfo) {
        for message in self.messages.iter_mut().rev() {
            for block in message.blocks.iter_mut() {
                if let SessionBlock::ToolResult {
                    call_id: id,
                    status,
                    exit_code,
                    duration_ms,
                    ..
                } = block
                {
                    if id == call_id {
                        if exit_code.is_none() {
                            *exit_code = info.exit_code;
                        }
                        if duration_ms.is_none() {
                            *duration_ms = info.duration_ms;
                        }
                        // 输出先到时只能判为成功，失败 / 中断以迟到的结构化项为准
                        if *status == ToolStatus::Success {
                            if matches!(info.status, ToolStatus::Error | ToolStatus::Interrupted) {
                                *status = info.status;
                            } else if exit_code.is_some_and(|c| c != 0) {
                                *status = ToolStatus::Error;
                            }
                        }
                        return;
                    }
                }
            }
        }
    }

    /// 找不到调用的结构化项：自己成一条助手消息（调用 + 结果）
    fn emit_standalone(&mut self, record: ItemRecord, ts: Option<i64>) {
        let (id, blocks) = match record {
            ItemRecord::Command(info) => {
                let blocks = vec![
                    info.call_spec().into_block(),
                    info.result_spec(info.id.clone()).into_block(),
                ];
                (info.id, blocks)
            }
            ItemRecord::FileChange(info) => {
                let call = CallSpec {
                    diff: Some(info.diff.clone()),
                    ..CallSpec::new(
                        info.id.clone(),
                        "FileChange",
                        diff_kind(&info.diff),
                        diff_title(&info.diff),
                        "",
                    )
                };
                let result = ResultSpec::empty(info.id.clone(), info.status);
                (info.id, vec![call.into_block(), result.into_block()])
            }
            ItemRecord::Mcp(info) => {
                let call = CallSpec {
                    detail: info.detail.clone(),
                    server: Some(info.server.clone()),
                    ..CallSpec::new(
                        info.id.clone(),
                        info.tool.clone(),
                        ToolKind::Mcp,
                        title_mcp(&info.server, &info.tool),
                        &info.input,
                    )
                };
                let result = ResultSpec {
                    output: info.output.clone(),
                    full: info.output_ref.clone(),
                    duration_ms: info.duration_ms,
                    images: info.images.clone(),
                    ..ResultSpec::empty(info.id.clone(), info.status)
                };
                let blocks = vec![call.into_block(), result.into_block()];
                (info.id, blocks)
            }
            ItemRecord::ImageView { id, path } => (
                id,
                vec![SessionBlock::Image {
                    image: local_image(&path),
                }],
            ),
            ItemRecord::Web(info) => {
                let call = CallSpec::new(
                    info.id.clone(),
                    "web_search",
                    ToolKind::Web,
                    info.title.clone(),
                    &info.input,
                );
                let result = ResultSpec::empty(info.id.clone(), ToolStatus::Success);
                let blocks = vec![call.into_block(), result.into_block()];
                (info.id, blocks)
            }
        };
        let id = (!id.is_empty()).then_some(id);
        self.push_assistant(ts, id, blocks);
    }

    fn flush_pool(&mut self, ts: Option<i64>) {
        for info in std::mem::take(&mut self.pool) {
            self.emit_standalone(ItemRecord::Command(info), ts);
        }
    }

    // ─── 输出与回填 ──────────────────────────────────────────────────

    fn on_output(&mut self, p: OutputPayload<'_>, ts: Option<i64>, span: JsonlSpan) {
        let call_id = owned(&p.call_id).unwrap_or_default();
        let out = OutputInfo::from_contents(p.output.as_ref(), span);
        let id = owned(&p.id);
        match self.calls.remove(&call_id) {
            Some(call) => {
                self.open.retain(|c| *c != call_id);
                self.finish_call(call_id, call, Some(out), ts, id, false);
            }
            None => {
                let status = output_status(&out, None);
                let result = ResultSpec {
                    output: preview(&out.text),
                    full: out.full,
                    exit_code: out.exit_code,
                    duration_ms: out.duration_ms,
                    images: out.images,
                    ..ResultSpec::empty(call_id, status)
                };
                self.push("tool", ts, id, vec![result.into_block()], false);
            }
        }
    }

    /// 用挂上的结构化项回填调用块，并输出结果。
    /// `out = None` 时：`aborted` 为真输出中断结果，否则（文件末尾仍未完成）只回填调用块。
    fn finish_call(
        &mut self,
        call_id: String,
        call: PendingCall,
        out: Option<OutputInfo>,
        ts: Option<i64>,
        msg_id: Option<String>,
        aborted: bool,
    ) {
        self.finished.insert(call_id.clone());
        let PendingCall {
            msg_idx,
            block_idx,
            flavor,
            items,
            ..
        } = call;
        let is_shell = matches!(flavor, CallFlavor::Exec | CallFlavor::Shell);
        // 补丁没通过校验 / 被用户拒绝：什么都没改，按失败显示，也不报增删行数
        let patch_rejected = flavor == CallFlavor::ApplyPatch
            && out.as_ref().is_some_and(|o| apply_patch_rejected(&o.text));

        let mut commands = Vec::new();
        let mut file_change: Option<FileChangeInfo> = None;
        let mut mcp = None;
        let mut web = None;
        let mut views = Vec::new();
        for item in items {
            match item {
                ItemRecord::Command(info) => commands.push(info),
                ItemRecord::FileChange(info) => match &mut file_change {
                    Some(existing) => {
                        let mut files = std::mem::take(&mut existing.diff.files);
                        files.extend(info.diff.files);
                        existing.diff = diff_summary(files, None);
                    }
                    None => file_change = Some(info),
                },
                ItemRecord::Mcp(info) => mcp = Some(info),
                ItemRecord::Web(info) => web = Some(info),
                ItemRecord::ImageView { path, .. } => views.push(path),
            }
        }
        // 兜底：输出内容里包含池中某条命令输出的开头 → 认领
        if let (Some(out), true, true) = (&out, is_shell, commands.is_empty()) {
            if let Some(pos) = self
                .pool
                .iter()
                .position(|c| !c.output_head.is_empty() && out.text.contains(&c.output_head))
            {
                commands.push(self.pool.remove(pos));
            }
        }

        // 1. 回填调用块
        if let Some(SessionBlock::ToolCall {
            kind,
            title,
            detail,
            server,
            diff,
            ..
        }) = self.messages[msg_idx].blocks.get_mut(block_idx)
        {
            if is_shell {
                if let [command] = commands.as_slice() {
                    *kind = command.kind;
                    *title = title_shell(&command.command);
                    *detail = command.cwd.clone().or(detail.take());
                } else if commands.is_empty() {
                    if let Some(fc) = &file_change {
                        *kind = diff_kind(&fc.diff);
                        *title = diff_title(&fc.diff);
                        *diff = Some(fc.diff.clone());
                    } else if let Some(m) = &mcp {
                        *kind = ToolKind::Mcp;
                        *title = title_mcp(&m.server, &m.tool);
                        *server = Some(m.server.clone());
                        *detail = m.detail.clone();
                    } else if let Some(w) = web.as_ref().filter(|w| !w.title.is_empty()) {
                        *kind = ToolKind::Web;
                        *title = w.title.clone();
                    }
                }
            } else if let (CallFlavor::ApplyPatch, Some(fc)) = (flavor, &file_change) {
                let mut merged = fc.diff.clone();
                if merged.full.is_none() {
                    merged.full = diff.as_ref().and_then(|d| d.full.clone());
                }
                *kind = diff_kind(&merged);
                *diff = Some(merged);
            }
            if patch_rejected {
                if let Some(diff) = diff {
                    diff.added = 0;
                    diff.removed = 0;
                    for file in &mut diff.files {
                        file.added = 0;
                        file.removed = 0;
                    }
                }
            }
        }
        // 多条命令：拆成 `call_id#1`、`call_id#2`… 多个子调用
        let result_ids: Vec<String> = if is_shell && commands.len() > 1 {
            let template = self.messages[msg_idx].blocks[block_idx].clone();
            let subs: Vec<SessionBlock> = commands
                .iter()
                .enumerate()
                .map(|(k, command)| {
                    let mut block = template.clone();
                    if let SessionBlock::ToolCall {
                        id,
                        kind,
                        title,
                        detail,
                        ..
                    } = &mut block
                    {
                        *id = format!("{call_id}#{}", k + 1);
                        *kind = command.kind;
                        *title = title_shell(&command.command);
                        *detail = command.cwd.clone().or(detail.take());
                    }
                    block
                })
                .collect();
            self.messages[msg_idx]
                .blocks
                .splice(block_idx..=block_idx, subs);
            (1..=commands.len())
                .map(|k| format!("{call_id}#{k}"))
                .collect()
        } else {
            vec![call_id.clone()]
        };

        if out.is_none() && !aborted {
            return;
        }

        // 2. 结果：前面的子命令用 CommandExecution 自带的输出，最后一个用工具输出
        let mut results: Vec<SessionBlock> = Vec::new();
        if result_ids.len() > 1 {
            for (command, id) in commands.iter().zip(&result_ids) {
                if Some(id) == result_ids.last() {
                    break;
                }
                results.push(command.result_spec(id.clone()).into_block());
            }
        }
        let last_id = result_ids.last().cloned().unwrap_or(call_id);
        let last_command = if is_shell { commands.last() } else { None };
        let extra_status = file_change
            .as_ref()
            .map(|f| f.status)
            .or(mcp.as_ref().map(|m| m.status));
        let spec = match out {
            Some(out) => {
                let mut status = output_status(&out, last_command);
                if let Some(extra @ (ToolStatus::Error | ToolStatus::Interrupted)) = extra_status {
                    status = extra;
                }
                if patch_rejected {
                    status = ToolStatus::Error;
                }
                let images = if !out.images.is_empty() {
                    out.images
                } else {
                    let mut images = mcp.as_ref().map(|m| m.images.clone()).unwrap_or_default();
                    images.extend(views.iter().map(|p| local_image(p)));
                    images
                };
                ResultSpec {
                    output: preview(&out.text),
                    full: out.full,
                    exit_code: last_command.and_then(|c| c.exit_code).or(out.exit_code),
                    duration_ms: last_command
                        .and_then(|c| c.duration_ms)
                        .or(out.duration_ms)
                        .or(mcp.as_ref().and_then(|m| m.duration_ms)),
                    images,
                    ..ResultSpec::empty(last_id, status)
                }
            }
            None => match last_command {
                Some(command) => {
                    let mut spec = command.result_spec(last_id);
                    if matches!(spec.status, ToolStatus::Unknown | ToolStatus::Pending) {
                        spec.status = ToolStatus::Interrupted;
                    }
                    spec
                }
                None => ResultSpec::empty(last_id, ToolStatus::Interrupted),
            },
        };
        results.push(spec.into_block());
        self.push("tool", ts, msg_id, results, false);
    }

    // ─── 收尾 ────────────────────────────────────────────────────────

    fn finish(mut self) -> Vec<SessionMessage> {
        // 文件末尾仍未完成的调用：只回填标题等，不伪造结果（前端显示进行中）
        for call_id in std::mem::take(&mut self.open) {
            if let Some(call) = self.calls.remove(&call_id) {
                self.finish_call(call_id, call, None, None, None, false);
            }
        }
        self.flush_pool(None);
        self.flush_model_event();

        // 每轮最后一条带正文的助手消息挂上模型与 token 用量
        let mut final_by_turn: HashMap<&str, usize> = HashMap::new();
        for (idx, msg) in self.messages.iter().enumerate() {
            let has_text = msg
                .blocks
                .iter()
                .any(|b| matches!(b, SessionBlock::Text { .. }));
            if let (true, true, Some(turn)) = (msg.role == "assistant", has_text, &msg.turn_id) {
                final_by_turn.insert(turn.as_str(), idx);
            }
        }
        let targets: Vec<(String, usize)> = final_by_turn
            .into_iter()
            .map(|(turn, idx)| (turn.to_string(), idx))
            .collect();
        for (turn, idx) in targets {
            let model = self.turn_models.get(&turn).cloned();
            let usage = self.turn_usage.get(&turn).copied();
            if model.is_none() && usage.is_none() {
                continue;
            }
            let meta = self.messages[idx]
                .meta
                .get_or_insert_with(MessageMeta::default);
            meta.model = model;
            if let Some(usage) = usage {
                let nonzero = |n: u64| (n > 0).then_some(n);
                meta.input_tokens = Some(usage.input_tokens);
                meta.output_tokens = Some(usage.output_tokens);
                meta.cache_read_tokens = nonzero(usage.cached_input_tokens);
                meta.cache_write_tokens = nonzero(usage.cache_write_input_tokens);
                meta.reasoning_tokens = nonzero(usage.reasoning_output_tokens);
            }
        }

        let phases = std::mem::take(&mut self.phases);
        let mut messages = self.messages;
        for msg in &mut messages {
            if msg.role == "assistant" {
                if let Some(phase) = msg.id.as_ref().and_then(|id| phases.get(id)) {
                    let meta = msg.meta.get_or_insert_with(MessageMeta::default);
                    if meta.stop_reason.is_none() {
                        meta.stop_reason = Some(phase.clone());
                    }
                }
            }
            msg.content = project_content(&msg.blocks);
        }
        messages.retain(|m| !m.is_empty());
        messages
    }
}

enum Claim {
    Call(String),
    Pool,
    None,
}

impl From<Option<String>> for Claim {
    fn from(call_id: Option<String>) -> Self {
        call_id.map_or(Claim::None, Claim::Call)
    }
}

/// 结果状态：CommandExecution 的状态优先，其次输出头（Script failed / 非零退出码）
fn output_status(out: &OutputInfo, command: Option<&CommandInfo>) -> ToolStatus {
    let mut status = match command.map(|c| c.status) {
        Some(ToolStatus::Unknown | ToolStatus::Pending) | None => ToolStatus::Success,
        Some(status) => status,
    };
    let exit_code = command.and_then(|c| c.exit_code).or(out.exit_code);
    if status == ToolStatus::Success && (out.failed || exit_code.is_some_and(|c| c != 0)) {
        status = ToolStatus::Error;
    }
    status
}

/// 整段被同一个 XML 风格标签包住（`<recommended_plugins>…</recommended_plugins>` 之类）：
/// 是客户端注入的上下文，不是用户手打的提问
fn is_wrapped_in_tag(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('<') else {
        return false;
    };
    let name: &str = rest
        .split(|c: char| c == '>' || c.is_whitespace())
        .next()
        .unwrap_or_default();
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && text.ends_with(&format!("</{name}>"))
}

/// Codex 给图片包的 `<image name=…>` / `</image>` 标签行
fn is_image_wrapper(text: &str) -> bool {
    text == "</image>"
        || (text.starts_with("<image ") && text.ends_with('>') && !text.contains('\n'))
}

pub fn delete_session(_root: &Path, path: &Path, session_id: &str) -> Result<bool, String> {
    let meta = parse_session(path)
        .ok_or_else(|| format!("Failed to parse Codex session metadata: {}", path.display()))?;

    if meta.session_id != session_id {
        return Err(format!(
            "Codex session ID mismatch: expected {session_id}, found {}",
            meta.session_id
        ));
    }

    std::fs::remove_file(path).map_err(|e| {
        format!(
            "Failed to delete Codex session file {}: {e}",
            path.display()
        )
    })?;
    // 压缩 / 解压的瞬间两种形态可能并存，只删一份会话会从另一份复活
    if let Some(sibling) = codex_rollout_file::sibling(path) {
        match std::fs::remove_file(&sibling) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "Failed to delete Codex session file {}: {e}",
                    sibling.display()
                ))
            }
        }
    }

    Ok(true)
}

fn parse_session(path: &Path) -> Option<SessionMeta> {
    parse_session_with_titles(path, &HashMap::new())
}

/// 列表扫描用：读不了返回 `Err`，不进解析缓存、下轮重试；读到了但不是会话返回 `Ok(None)`。
/// 线程标题由调用方在拿到结果后覆盖，这里不带。
fn scan_session_file(path: &Path) -> std::io::Result<Option<SessionMeta>> {
    let lines = read_session_lines(path)?;
    parse_session_lines(path, lines, &HashMap::new())
}

fn parse_session_with_titles(
    path: &Path,
    thread_titles: &HashMap<String, String>,
) -> Option<SessionMeta> {
    let lines = read_session_lines(path).ok()?;
    parse_session_lines(path, lines, thread_titles).ok()?
}

/// 列表元数据要读的行：开头取 id / 项目 / 首条消息，结尾取最后活跃时间与预览。
struct SessionLines {
    head: Vec<String>,
    tail: Vec<String>,
    /// 结尾没读到时间时的兜底（毫秒）
    fallback_last_active: Option<i64>,
    /// 压缩文件读完开头几行后的读取器：标题要多读时接着用，不用再解压一遍开头
    rest: Option<HeadRest>,
}

/// 读完开头几行后停下的读取器，及已读的字节数（解压后，近似：每行按去掉换行的长度加 1）
struct HeadRest {
    reader: Box<dyn BufRead + Send>,
    consumed: u64,
}

const HEAD_LINES: usize = 10;
const TAIL_LINES: usize = 30;
/// 开头 [`HEAD_LINES`] 行里没有可当标题的用户消息时，最多读到第几行
/// （第一条用户消息常排在会话元数据、开发者说明、AGENTS.md 与环境上下文之后）
const EXTENDED_HEAD_LINES: usize = 200;
/// 多读时从文件开头（压缩文件按解压后）算起最多读的字节数：会话元数据与工具输出可能很长
const EXTENDED_HEAD_BYTES: u64 = 2 * 1024 * 1024;

/// 压缩文件没法跳到结尾，整份解压又太慢（几十 GB 的会话目录每次打开都要等），
/// 所以只解压开头；最后活跃时间用文件 mtime（Codex 压缩时保留了它），不出预览。
fn read_session_lines(path: &Path) -> std::io::Result<SessionLines> {
    if !codex_rollout_file::is_compressed(path) {
        let (head, tail) = read_head_tail_lines(path, HEAD_LINES, TAIL_LINES)?;
        return Ok(SessionLines {
            head,
            tail,
            fallback_last_active: None,
            rest: None,
        });
    }
    let mut reader = codex_rollout_file::open_reader(path)?;
    let head = reader
        .by_ref()
        .lines()
        .take(HEAD_LINES)
        .collect::<std::io::Result<Vec<_>>>()?;
    let consumed = head.iter().map(|line| line.len() as u64 + 1).sum();
    let fallback_last_active = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_millis()).ok());
    Ok(SessionLines {
        head,
        tail: Vec::new(),
        fallback_last_active,
        rest: Some(HeadRest { reader, consumed }),
    })
}

/// 读不了多读的开头时返回 `Err`（同 [`scan_session_file`]，不进解析缓存）。
fn parse_session_lines(
    path: &Path,
    lines: SessionLines,
    thread_titles: &HashMap<String, String>,
) -> std::io::Result<Option<SessionMeta>> {
    let SessionLines {
        head,
        tail,
        fallback_last_active,
        rest,
    } = lines;
    let mut session_id: Option<String> = None;
    let mut project_dir: Option<String> = None;
    let mut created_at: Option<i64> = None;
    let mut first_user_message: Option<String> = None;

    // Extract metadata and first user message from head lines
    let may_extend_head = head.len() == HEAD_LINES;
    for line in &head {
        let value: Value = match serde_json::from_str(line) {
            Ok(parsed) => parsed,
            Err(_) => continue,
        };
        if created_at.is_none() {
            created_at = value.get("timestamp").and_then(parse_timestamp_to_ms);
        }
        if value.get("type").and_then(Value::as_str) == Some("session_meta") {
            if let Some(payload) = value.get("payload") {
                if is_subagent_source(payload.get("source")) {
                    return Ok(None);
                }
                if session_id.is_none() {
                    session_id = payload
                        .get("id")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                }
                if project_dir.is_none() {
                    project_dir = payload
                        .get("cwd")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                }
                if let Some(ts) = payload.get("timestamp").and_then(parse_timestamp_to_ms) {
                    created_at.get_or_insert(ts);
                }
            }
        }
        // Extract first user message as title candidate
        if first_user_message.is_none() {
            first_user_message = user_message_title(&value);
        }
        if session_id.is_some()
            && project_dir.is_some()
            && created_at.is_some()
            && first_user_message.is_some()
        {
            break;
        }
    }

    // 第一条用户消息在开头几行之外：只为标题多读，id / 项目 / 时间仍只取自开头几行
    if first_user_message.is_none() && may_extend_head {
        first_user_message = first_user_message_title_after_head(path, rest)?;
    }

    // Extract last_active_at and summary from tail lines (reverse order)
    let mut last_active_at: Option<i64> = None;
    let mut summary: Option<String> = None;

    for line in tail.iter().rev() {
        let value: Value = match serde_json::from_str(line) {
            Ok(parsed) => parsed,
            Err(_) => continue,
        };
        if last_active_at.is_none() {
            last_active_at = value.get("timestamp").and_then(parse_timestamp_to_ms);
        }
        if summary.is_none() && value.get("type").and_then(Value::as_str) == Some("response_item") {
            if let Some(payload) = value.get("payload") {
                if payload.get("type").and_then(Value::as_str) == Some("message")
                    && matches!(
                        payload.get("role").and_then(Value::as_str),
                        Some("user" | "assistant")
                    )
                {
                    let text = payload.get("content").map(extract_text).unwrap_or_default();
                    if is_summary_text(&text) {
                        summary = Some(text);
                    }
                }
            }
        }
        if last_active_at.is_some() && summary.is_some() {
            break;
        }
    }

    let last_active_at = last_active_at.or(fallback_last_active);
    let session_id = session_id.or_else(|| infer_session_id_from_filename(path));
    let Some(session_id) = session_id else {
        return Ok(None);
    };

    let title = thread_titles
        .get(&session_id)
        .map(|t| truncate_summary(t, TITLE_MAX_CHARS))
        .or_else(|| first_user_message.map(|t| truncate_summary(&t, TITLE_MAX_CHARS)))
        .or_else(|| {
            project_dir
                .as_deref()
                .and_then(path_basename)
                .map(|v| v.to_string())
        });

    let summary = summary.map(|text| truncate_summary(&text, 160));

    Ok(Some(SessionMeta {
        provider_id: PROVIDER_ID.to_string(),
        session_id: session_id.clone(),
        title,
        summary,
        project_dir,
        created_at,
        last_active_at,
        source_path: Some(path.to_string_lossy().to_string()),
        resume_command: Some(format!("codex resume {session_id}")),
    }))
}

/// 开头 [`HEAD_LINES`] 行之后、[`EXTENDED_HEAD_LINES`] 行与 [`EXTENDED_HEAD_BYTES`] 以内
/// 第一条能当标题的用户消息。读到就停，只在开头几行里没有时调用。
/// 有 `rest`（压缩文件）就接着它读，否则重新打开文件跳过开头几行。
fn first_user_message_title_after_head(
    path: &Path,
    rest: Option<HeadRest>,
) -> std::io::Result<Option<String>> {
    let lines = match rest {
        Some(HeadRest { reader, consumed }) => reader
            .take(EXTENDED_HEAD_BYTES.saturating_sub(consumed))
            .split(b'\n'),
        None => {
            let mut lines = codex_rollout_file::open_reader(path)?
                .take(EXTENDED_HEAD_BYTES)
                .split(b'\n');
            for line in lines.by_ref().take(HEAD_LINES) {
                line?;
            }
            lines
        }
    };
    for line in lines.take(EXTENDED_HEAD_LINES - HEAD_LINES) {
        let line = line?;
        // 读到字节上限时最后一行可能不完整，解析失败直接跳过
        let Ok(value) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if let Some(title) = user_message_title(&value) {
            return Ok(Some(title));
        }
    }
    Ok(None)
}

/// 一行 rollout 是用户消息且有可当标题的正文时，返回这段正文
fn user_message_title(value: &Value) -> Option<String> {
    if value.get("type").and_then(Value::as_str) != Some("response_item") {
        return None;
    }
    let payload = value.get("payload")?;
    if payload.get("type").and_then(Value::as_str) != Some("message")
        || payload.get("role").and_then(Value::as_str) != Some("user")
    {
        return None;
    }
    let text = match payload.get("content")? {
        // 逐段去掉整段是注入块或图片包装标签的内容（同 load_messages 的判断），
        // 例如 `<recommended_plugins>…` | 提问 | `<environment_context>…` 只留提问
        Value::Array(items) => items
            .iter()
            .map(extract_text)
            .filter(|text| {
                let trimmed = text.trim();
                // 不带属性的 `<image>` 开标签也是图片包装（`is_image_wrapper` 只认带属性的）
                !trimmed.is_empty()
                    && !is_image_wrapper(trimmed)
                    && trimmed != "<image>"
                    && !is_injected_title_block(trimmed)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        content => extract_text(content),
    };
    title_candidate_from_user_message(&text)
}

/// 能当摘要的正文：跳过注入标签块（`<turn_aborted>`、`<subagent_notification>` 等）与
/// 只有工具调用的消息（`extract_text` 给出的整段都是 `[Tool: X]`）。以 `[` 开头的普通正文照常取。
fn is_summary_text(text: &str) -> bool {
    let trimmed = strip_leading_injected_blocks(text).trim();
    if trimmed.is_empty() || trimmed.starts_with("<turn_aborted>") {
        return false;
    }
    !trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .all(|line| line.starts_with("[Tool: ") && line.ends_with(']'))
}

fn is_subagent_source(source: Option<&Value>) -> bool {
    source
        .and_then(|value| value.as_object())
        .map(|source| source.contains_key("subagent"))
        .unwrap_or(false)
}

/// Codex 客户端注入、不是用户手打的标签块（按真实数据里以 `<` 开头的标题统计确定）。
/// 不在这里的标签保持原样。
const INJECTED_TITLE_TAGS: [&str; 8] = [
    "recommended_plugins",
    "external_codex_apps_open_page",
    "in-app-browser-context",
    "subagent_notification",
    "codex_internal_context",
    "turn_aborted",
    "environment_context",
    // `<image name=…>` / `</image>`：图片附件的包装标签，里面没有正文
    "image",
];
/// 同一族、名字带序号的注入标签（`external_codex_apps_selected_page_part_1_of_1` 等）
const INJECTED_TITLE_TAG_PREFIXES: [&str; 1] = ["external_codex_apps_selected_page_part_"];

/// 开头是已知注入标签时返回标签名（`<name>` 或 `<name 属性…>`）
fn leading_injected_tag(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('<')?;
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(rest.len());
    let name = &rest[..end];
    if !rest[end..].starts_with(|c: char| c == '>' || c.is_whitespace()) {
        return None;
    }
    let known = INJECTED_TITLE_TAGS.contains(&name)
        || INJECTED_TITLE_TAG_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix) && name.len() > prefix.len());
    known.then_some(name)
}

/// 整段就是一个或多个已知注入标签块（中间无真实用户文本）
fn is_injected_title_block(text: &str) -> bool {
    let trimmed = text.trim();
    leading_injected_tag(trimmed).is_some()
        && strip_leading_injected_blocks(trimmed).trim().is_empty()
}

/// 去掉开头连续的已知注入标签块，返回剩下的正文；块没有闭合标签时原样保留
fn strip_leading_injected_blocks(mut text: &str) -> &str {
    loop {
        text = text.trim_start();
        let Some(name) = leading_injected_tag(text) else {
            return text;
        };
        let closing = format!("</{name}>");
        let Some(at) = text.find(&closing) else {
            return text;
        };
        text = &text[at + closing.len()..];
    }
}

fn title_candidate_from_user_message(text: &str) -> Option<String> {
    let trimmed = strip_leading_injected_blocks(text).trim_end();
    if trimmed.is_empty()
        || trimmed.starts_with("# AGENTS.md")
        || trimmed.starts_with("<environment_context>")
    {
        return None;
    }

    if trimmed.starts_with(VSCODE_CONTEXT_PREFIX) {
        return extract_codex_prompt_from_ide_context(trimmed);
    }

    Some(trimmed.to_string())
}

fn extract_codex_prompt_from_ide_context(text: &str) -> Option<String> {
    let normalized = text.replace("\r\n", "\n");
    let lines = normalized.lines().collect::<Vec<_>>();

    // VS Code injects the real prompt as the LAST "## My request for Codex:"
    // section, so keep the final matching heading. Earlier matches can be
    // headings that live inside the active selection / open file content.
    // Trade-off: if the request body itself repeats the heading, the title
    // truncates to its trailing part (rare; covered by tests below).
    let mut prompt: Option<String> = None;
    for (index, line) in lines.iter().enumerate() {
        let Some(inline_prompt) = codex_request_heading_payload(line) else {
            continue;
        };

        if !inline_prompt.is_empty() {
            prompt = Some(inline_prompt.to_string());
            continue;
        }

        let following_prompt = lines[index + 1..].join("\n").trim().to_string();
        prompt = (!following_prompt.is_empty()).then_some(following_prompt);
    }

    prompt
}

fn codex_request_heading_payload(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if !trimmed.starts_with('#') {
        return None;
    }

    let heading = trimmed.trim_start_matches('#').trim_start();
    let lowered = heading.to_ascii_lowercase();
    if !lowered.starts_with(CODEX_REQUEST_MARKER) {
        return None;
    }

    let suffix = heading[CODEX_REQUEST_MARKER.len()..].trim_start();
    if suffix.is_empty() {
        return Some("");
    }

    let Some(separator) = suffix.chars().next() else {
        return Some("");
    };
    if !matches!(separator, ':' | '：' | '-' | '—') {
        return None;
    }

    Some(
        suffix
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '：' | '-' | '—'))
            .trim(),
    )
}

fn infer_session_id_from_filename(path: &Path) -> Option<String> {
    let file_name = path.file_name()?.to_string_lossy();
    UUID_RE.find(&file_name).map(|mat| mat.as_str().to_string())
}

fn collect_jsonl_files_with_status(root: &Path, files: &mut Vec<PathBuf>, status: &mut ScanStatus) {
    walk_dir_files(root, status, |path| {
        if codex_rollout_file::is_rollout_file(&path) {
            files.push(path);
        }
    });
}

// ─── 子代理 rollout（子来源，spec「设计 3」，D80）──────────────────────────────
//
// 子代理是普通的 rollout 文件，列表扫描不收它（`is_subagent_source`）。正文同步与
// `show --agent` 把它当作最上层父线程那个会话的子来源：父子关系只在第一条 `session_meta`
// 的 `source.subagent.thread_spawn.parent_thread_id` 里，可以多层。

/// 一条子代理 rollout：`(父会话的 source_path, rollout 路径, agent)`
pub(crate) type SubagentRollout = (String, PathBuf, String);

/// 第一条 `session_meta` 里用得到的字段；`base_instructions` 等长字段跳过不分配
#[derive(Deserialize)]
struct ThreadMetaLine<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<Str<'a>>,
    #[serde(default, borrow)]
    payload: Option<ThreadMetaPayload<'a>>,
}

#[derive(Deserialize)]
struct ThreadMetaPayload<'a> {
    #[serde(default, borrow)]
    id: Option<Str<'a>>,
    /// 普通会话是字符串（`cli`、`vscode`…），子代理是 `{"subagent": …}`
    #[serde(default)]
    source: Option<Value>,
}

/// 线程从哪里来
#[derive(Debug, Clone, PartialEq, Eq)]
enum ThreadOrigin {
    /// 不是子代理
    Root,
    /// 子代理；内层是 `thread_spawn.parent_thread_id`（别的子代理形态没有父线程）
    Subagent(Option<String>),
}

/// 一份 rollout 的线程信息（取自第一条 `session_meta`）
#[derive(Debug, Clone, PartialEq, Eq)]
struct ThreadHead {
    id: Option<String>,
    origin: ThreadOrigin,
}

struct CachedThreadHead {
    modified: Option<std::time::SystemTime>,
    len: u64,
    head: Option<ThreadHead>,
}

/// 子代理 rollout 头信息缓存：按 `(modified, len)` 复用上次解析出的 [`ThreadHead`]，
/// 避免每轮后台空刷新把所有历史 `.jsonl.zst` 子代理都重新打开并解压 64 KiB。
static THREAD_HEAD_CACHE: LazyLock<std::sync::Mutex<HashMap<PathBuf, CachedThreadHead>>> =
    LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// 带 `(mtime, len)` 缓存的 [`read_thread_head`]；读失败不缓存，下轮重试。
fn read_thread_head_cached(path: &Path) -> std::io::Result<Option<ThreadHead>> {
    let meta = std::fs::metadata(path)?;
    let modified = meta.modified().ok();
    let len = meta.len();
    {
        let cache = THREAD_HEAD_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = cache.get(path) {
            if entry.modified == modified && entry.len == len {
                return Ok(entry.head.clone());
            }
        }
    }
    let head = read_thread_head(path)?;
    let mut cache = THREAD_HEAD_CACHE.lock().unwrap_or_else(|p| p.into_inner());
    cache.insert(
        path.to_path_buf(),
        CachedThreadHead {
            modified,
            len,
            head: head.clone(),
        },
    );
    Ok(head)
}

/// 只读开头时的缓冲：[`codex_rollout_file::open_reader`] 的 1 MiB 缓冲会让每份压缩文件
/// 先解压 1 MiB，发现一轮要读几百份，实测（本机 915 份）耗时约翻倍
const HEAD_READER_CAPACITY: usize = 64 * 1024;

/// 读开头 [`HEAD_LINES`] 行里的第一条 `session_meta`；没有时为 `Ok(None)`，读不了为 `Err`。
/// 别的类型的行按行首嗅探跳过，不整行解析。
fn read_thread_head(path: &Path) -> std::io::Result<Option<ThreadHead>> {
    let file = File::open(path)?;
    let mut reader: Box<dyn BufRead> = if codex_rollout_file::is_compressed(path) {
        Box::new(BufReader::with_capacity(
            HEAD_READER_CAPACITY,
            zstd::stream::read::Decoder::new(file)?,
        ))
    } else {
        Box::new(BufReader::with_capacity(HEAD_READER_CAPACITY, file))
    };
    let mut line = Vec::new();
    for _ in 0..HEAD_LINES {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if sniff_types(&line).is_some_and(|(top, _)| top != "session_meta") {
            continue;
        }
        let Ok(parsed) = serde_json::from_slice::<ThreadMetaLine>(&line) else {
            continue;
        };
        if opt_str(&parsed.ty) != Some("session_meta") {
            continue;
        }
        let Some(payload) = parsed.payload else {
            continue;
        };
        let origin = if is_subagent_source(payload.source.as_ref()) {
            ThreadOrigin::Subagent(spawn_parent_thread(payload.source.as_ref()))
        } else {
            ThreadOrigin::Root
        };
        return Ok(Some(ThreadHead {
            id: owned(&payload.id),
            origin,
        }));
    }
    Ok(None)
}

fn spawn_parent_thread(source: Option<&Value>) -> Option<String> {
    source?
        .get("subagent")?
        .get("thread_spawn")?
        .get("parent_thread_id")?
        .as_str()
        .map(str::to_string)
}

/// 线程 id：`session_meta.payload.id`，没有时取文件名里的 UUID（与列表扫描一致）
fn thread_id(head: Option<&ThreadHead>, path: &Path) -> Option<String> {
    head.and_then(|head| head.id.clone())
        .or_else(|| infer_session_id_from_filename(path))
}

/// `agent`：rollout 文件名去掉扩展名（压缩形态先去掉 `.zst`，两种形态的 `agent` 相同）
fn rollout_agent(path: &Path) -> Option<String> {
    let logical = codex_rollout_file::logical_path(path);
    let name = logical.file_name()?.to_str()?;
    Some(name.strip_suffix(".jsonl").unwrap_or(name).to_string())
}

/// 沿父链从 `start` 往上找最上层线程：`is_root(t)` 为真的线程就是它。`parent_of(t)` 给出
/// 子代理线程 `t` 的父线程，`None` 表示 `t` 不是已知的子代理或没有父线程。链断了或成环时为 `None`。
fn root_thread(
    start: &str,
    mut parent_of: impl FnMut(&str) -> Option<String>,
    is_root: impl Fn(&str) -> bool,
) -> Option<String> {
    let mut visited = HashSet::new();
    let mut current = start.to_string();
    loop {
        if !visited.insert(current.clone()) {
            return None;
        }
        let parent = parent_of(&current)?;
        if is_root(&parent) {
            return Some(parent);
        }
        current = parent;
    }
}

/// 全部根目录下的 rollout（压缩与普通形态并存时只留普通形态），按路径排序
fn rollout_files(roots: &[PathBuf], status: &mut ScanStatus) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in roots {
        collect_jsonl_files_with_status(root, &mut files, status);
    }
    let mut files = codex_rollout_file::dedupe_siblings(files);
    files.sort();
    files
}

/// 给出一轮扫描的全部会话，找出 Codex 会话的全部子代理 rollout，按 `(父会话, rollout 路径)`
/// 排序。会话列表里没有 Codex 会话时不遍历目录。目录或文件读不了时 `status.incomplete` 置位
/// （读不了的文件不知道属于哪个父会话），已经读到的照常返回。
pub(crate) fn subagent_rollouts(
    sessions: &[SessionMeta],
    status: &mut ScanStatus,
) -> Vec<SubagentRollout> {
    subagent_rollouts_in(&session_roots(), sessions, status)
}

/// [`subagent_rollouts`] 的实现，根目录可替换（测试用）。
///
/// 只读不在会话列表里的 rollout 的第一条 `session_meta`；是子代理的沿 `parent_thread_id`
/// 找到不是子代理的最上层线程。父线程在列表里有多条记录（D60 的分段）时挂到活跃时间最近
/// 的那条，取不到活跃时间的排在有的后面、彼此按 `source_path` 取最后一条。链断了（中间的
/// 子代理不在、父线程不在列表里）的不产出。同一个父会话下 `agent` 重复时只留路径最小的。
fn subagent_rollouts_in(
    roots: &[PathBuf],
    sessions: &[SessionMeta],
    status: &mut ScanStatus,
) -> Vec<SubagentRollout> {
    let mut listed_paths = HashSet::new();
    let mut records_of: HashMap<&str, Vec<&SessionMeta>> = HashMap::new();
    for session in sessions
        .iter()
        .filter(|session| session.provider_id == PROVIDER_ID)
    {
        let Some(path) = session.source_path.as_deref() else {
            continue;
        };
        listed_paths.insert(path);
        records_of
            .entry(session.session_id.as_str())
            .or_default()
            .push(session);
    }
    if records_of.is_empty() {
        return Vec::new();
    }

    // 不在列表里的子代理：线程 id → 父线程 id
    let mut parent_of: HashMap<String, Option<String>> = HashMap::new();
    let mut subagents = Vec::new();
    let files = rollout_files(roots, status);
    for path in &files {
        if listed_paths.contains(path.to_string_lossy().as_ref()) {
            continue;
        }
        let Some(head) = status.record(read_thread_head_cached(path)) else {
            continue;
        };
        let Some(ThreadOrigin::Subagent(parent)) = head.as_ref().map(|head| head.origin.clone())
        else {
            continue;
        };
        let Some(id) = thread_id(head.as_ref(), path) else {
            continue;
        };
        parent_of.entry(id.clone()).or_insert(parent);
        subagents.push((path.clone(), id));
    }
    // 完整扫描结束时丢掉已从磁盘消失的旧缓存项，防止内存随历史删除无限增长
    if !status.incomplete {
        let live: HashSet<&Path> = files.iter().map(PathBuf::as_path).collect();
        let mut cache = THREAD_HEAD_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        cache.retain(|path, _| live.contains(path.as_path()));
    }

    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for (path, id) in subagents {
        let root = root_thread(
            &id,
            |thread| parent_of.get(thread).cloned().flatten(),
            |thread| records_of.contains_key(thread),
        );
        let Some(root) = root else {
            log::debug!(
                "Codex subagent rollout has no listed root thread: {}",
                path.display()
            );
            continue;
        };
        let Some(agent) = rollout_agent(&path) else {
            continue;
        };
        let Some(parent_path) = records_of
            .get(root.as_str())
            .and_then(|records| {
                records
                    .iter()
                    .max_by_key(|record| (record.last_active_at, record.source_path.as_deref()))
            })
            .and_then(|record| record.source_path.clone())
        else {
            continue;
        };
        found.push((parent_path, path, agent));
    }
    found.sort();
    found.retain(|(parent, _, agent)| seen.insert((parent.clone(), agent.clone())));
    found
}

/// 父会话 `parent_path` 下 `agent`（[`subagent_rollouts`] 给出的标识）对应的 rollout 路径：
/// 文件名去掉扩展名等于 `agent`、是子代理、沿父链的最上层线程就是这个会话的线程 id。
/// 父会话本身是子代理、读不了，或找不到这样的 rollout 时为 `None`。读取前仍要经来源校验。
pub(crate) fn subagent_rollout_path(parent_path: &Path, agent: &str) -> Option<PathBuf> {
    subagent_rollout_path_in(&session_roots(), parent_path, agent)
}

/// [`subagent_rollout_path`] 的实现，根目录可替换（测试用）。中间一层的子代理按文件名里的
/// 线程 id 找文件，再用它的 `session_meta` 核对。
fn subagent_rollout_path_in(roots: &[PathBuf], parent_path: &Path, agent: &str) -> Option<PathBuf> {
    let parent_head = read_thread_head_cached(parent_path).ok()?;
    if parent_head
        .as_ref()
        .is_some_and(|head| head.origin != ThreadOrigin::Root)
    {
        return None;
    }
    let parent_thread = thread_id(parent_head.as_ref(), parent_path)?;

    let files = rollout_files(roots, &mut ScanStatus::default());
    // 中间一层子代理的父线程：按文件名里的线程 id 找，`session_meta` 核对过的才算
    let spawn_parent_by_filename = |thread: &str| -> Option<String> {
        files
            .iter()
            .filter(|path| infer_session_id_from_filename(path).as_deref() == Some(thread))
            .find_map(|path| {
                let head = read_thread_head_cached(path).ok().flatten()?;
                match &head.origin {
                    ThreadOrigin::Subagent(parent)
                        if thread_id(Some(&head), path).as_deref() == Some(thread) =>
                    {
                        parent.clone()
                    }
                    _ => None,
                }
            })
    };

    files
        .iter()
        .filter(|path| rollout_agent(path).as_deref() == Some(agent))
        .find(|path| {
            let Some(head) = read_thread_head_cached(path).ok().flatten() else {
                return false;
            };
            let ThreadOrigin::Subagent(first_parent) = &head.origin else {
                return false;
            };
            let Some(id) = thread_id(Some(&head), path) else {
                return false;
            };
            root_thread(
                &id,
                |thread| {
                    if thread == id {
                        first_parent.clone()
                    } else {
                        spawn_parent_by_filename(thread)
                    }
                },
                |thread| thread == parent_thread,
            )
            .is_some()
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex_state_db::CODEX_STATE_DB_FILENAME;
    use crate::session_manager::model::{DiffOp, ImageSource};
    use tempfile::tempdir;

    fn write_codex_session(path: &Path, session_id: &str, message: &str) {
        std::fs::write(
            path,
            format!(
                "{{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{session_id}\",\"cwd\":\"/tmp/project\"}}}}\n\
                 {{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":\"{message}\"}}}}\n",
            ),
        )
        .expect("write session");
    }

    #[test]
    fn scan_sessions_in_roots_includes_active_and_archived_files() {
        let temp = tempdir().expect("tempdir");
        let active = temp.path().join("sessions");
        let archived = temp.path().join("archived_sessions");
        std::fs::create_dir_all(&active).expect("active dir");
        std::fs::create_dir_all(&archived).expect("archived dir");

        write_codex_session(&active.join("active.jsonl"), "active-id", "Active session");
        write_codex_session(
            &archived.join("archived.jsonl"),
            "archived-id",
            "Archived session",
        );

        let sessions = scan_sessions_in_roots(&[active, archived]);
        let ids = sessions
            .into_iter()
            .map(|session| session.session_id)
            .collect::<Vec<_>>();

        assert!(ids.contains(&"active-id".to_string()));
        assert!(ids.contains(&"archived-id".to_string()));
    }

    #[test]
    fn delete_session_removes_jsonl_file() {
        let temp = tempdir().expect("tempdir");
        let path = temp
            .path()
            .join("rollout-2026-03-06T21-50-12-019cc369-bd7c-7891-b371-7b20b4fe0b18.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"019cc369-bd7c-7891-b371-7b20b4fe0b18\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"hello\"}}\n"
            ),
        )
        .expect("write session");

        delete_session(temp.path(), &path, "019cc369-bd7c-7891-b371-7b20b4fe0b18")
            .expect("delete session");

        assert!(!path.exists());
    }

    /// 把普通 rollout 压成 Codex 的 `.jsonl.zst`（单帧 zstd）并删掉原文件，返回压缩后的路径。
    fn compress_like_codex(plain: &Path) -> PathBuf {
        let compressed = PathBuf::from(format!("{}.zst", plain.display()));
        let bytes = std::fs::read(plain).expect("read plain");
        let encoded = zstd::stream::encode_all(bytes.as_slice(), 3).expect("encode");
        std::fs::write(&compressed, encoded).expect("write zst");
        std::fs::remove_file(plain).expect("remove plain");
        compressed
    }

    #[test]
    fn compressed_scan_reports_read_failure_and_retries_after_recovery() {
        let temp = tempdir().unwrap();
        let plain = temp.path().join("rollout-recovery.jsonl");
        let compressed = plain.with_extension("jsonl.zst");
        std::fs::write(&compressed, b"not a zstd stream").unwrap();
        assert!(scan_session_file(&compressed).is_err());
        let mut failed = ScanStatus::default();
        let sessions = scan_sessions_in_roots_with_titles_and_status(
            &[temp.path().to_path_buf()],
            &HashMap::new(),
            &mut failed,
        );
        assert!(sessions.is_empty());
        assert!(
            failed.incomplete,
            "read errors must not authorize index pruning"
        );

        write_codex_session(&plain, "recovered", "searchable body");
        compress_like_codex(&plain);
        let mut recovered = ScanStatus::default();
        let sessions = scan_sessions_in_roots_with_titles_and_status(
            &[temp.path().to_path_buf()],
            &HashMap::new(),
            &mut recovered,
        );
        assert!(!recovered.incomplete);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "recovered");
    }

    fn set_mtime(path: &Path, time: std::time::SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .expect("open")
            .set_times(std::fs::FileTimes::new().set_modified(time))
            .expect("set mtime");
    }

    #[test]
    fn scan_lists_compressed_sessions_with_mtime_as_last_active() {
        let temp = tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        std::fs::create_dir_all(&root).expect("dir");
        let plain = root.join("rollout-2026-03-06T21-50-12-zst-id.jsonl");
        write_codex_session(&plain, "zst-id", "Compressed session");
        let compressed = compress_like_codex(&plain);
        let mtime = std::time::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        set_mtime(&compressed, mtime);

        let sessions = scan_sessions_in_roots(&[root]);
        assert_eq!(sessions.len(), 1);
        let meta = &sessions[0];
        assert_eq!(meta.session_id, "zst-id");
        assert_eq!(meta.title.as_deref(), Some("Compressed session"));
        assert_eq!(meta.project_dir.as_deref(), Some("/tmp/project"));
        assert_eq!(meta.last_active_at, Some(1_800_000_000_000));
        assert_eq!(meta.summary, None);
        assert_eq!(
            meta.source_path.as_deref(),
            Some(compressed.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn scan_shows_one_session_when_plain_and_compressed_coexist() {
        let temp = tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        std::fs::create_dir_all(&root).expect("dir");
        let plain = root.join("rollout-both-id.jsonl");
        write_codex_session(&plain, "both-id", "Both forms");
        let bytes = std::fs::read(&plain).expect("read");
        let compressed = compress_like_codex(&plain);
        std::fs::write(&plain, bytes).expect("restore plain");

        let sessions = scan_sessions_in_roots(&[root]);
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            sessions[0].source_path.as_deref(),
            Some(plain.to_string_lossy().as_ref())
        );
        assert!(compressed.exists());
    }

    #[test]
    fn load_messages_reads_compressed_rollout_identically() {
        let (_tmp, plain, expected) = load_fixture(&rollout_fixture());
        let compressed = compress_like_codex(&plain);
        assert_eq!(load_messages(&compressed).expect("load zst"), expected);
    }

    #[test]
    fn delete_session_removes_compressed_and_sibling() {
        let temp = tempdir().expect("tempdir");
        let id = "019cc369-bd7c-7891-b371-7b20b4fe0b18";
        let plain = temp
            .path()
            .join(format!("rollout-2026-03-06T21-50-12-{id}.jsonl"));
        write_codex_session(&plain, id, "hello");
        let bytes = std::fs::read(&plain).expect("read");
        let compressed = compress_like_codex(&plain);
        std::fs::write(&plain, bytes).expect("restore plain");

        delete_session(temp.path(), &compressed, id).expect("delete session");

        assert!(!compressed.exists());
        assert!(!plain.exists());
    }

    #[test]
    fn parse_session_title_selection() {
        for (case, lines, title) in [
            ("parse_session_uses_first_user_message_as_title", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"How do I deploy?\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"Here is how...\"}}\n"
            ), "How do I deploy?"),
            // Should skip AGENTS.md injection and use the real user message
            ("parse_session_skips_agents_md_injection", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"developer\",\"content\":\"<permissions>\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# AGENTS.md instructions for /tmp/project\\n<INSTRUCTIONS>Do stuff</INSTRUCTIONS>\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"Fix the login bug\"}}\n"
            ), "Fix the login bug"),
            // Should skip environment_context injection and use the real user message
            ("parse_session_skips_environment_context_injection", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"<environment_context>\\n  <cwd>/tmp/project</cwd>\\n</environment_context>\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"Fix the login bug\"}}\n"
            ), "Fix the login bug"),
            ("parse_session_extracts_vscode_ide_request_as_title", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active file: src/main.ts\\n\\n## My request for Codex:\\nFix the session title preview\"}}\n"
            ), "Fix the session title preview"),
            ("parse_session_extracts_inline_vscode_ide_request_as_title", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## My request for Codex: Fix the TOC preview\"}}\n"
            ), "Fix the TOC preview"),
            ("parse_session_ignores_marker_mentions_before_request_heading", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active selection:\\nMy request for Codex: not the prompt\\n\\n## My request for Codex:\\nUse the real request heading\"}}\n"
            ), "Use the real request heading"),
            ("parse_session_uses_last_request_heading_when_selection_has_one", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active selection: docs/codex-format.md\\n## My request for Codex:\\nselected document content, not the real request\\n\\n## My request for Codex:\\nUse the last request heading\"}}\n"
            ), "Use the last request heading"),
            // Known limitation: the IDE marker is matched purely by text, so a
            // "## My request for Codex:" line inside the real request body is treated as
            // a new boundary and only the trailing part is kept. This pins the
            // best-effort behavior; fully fixing it needs structured IDE section data
            // that the Codex VS Code context does not provide.
            ("parse_session_keeps_trailing_part_when_request_body_repeats_heading", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active file: foo.ts\\n\\n## My request for Codex:\\nDocument the format, for example:\\n## My request for Codex:\\nand the rest follows.\"}}\n"
            ), "and the rest follows."),
            ("parse_session_skips_vscode_ide_context_without_request", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active file: src/main.ts\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"Fix the login bug\"}}\n"
            ), "Fix the login bug"),
            // No user message → falls back to dir basename
            ("parse_session_falls_back_to_dir_basename", concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/my-project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"Hello\"}}\n"
            ), "my-project"),
        ] {
            let temp = tempdir().expect("tempdir");
            let path = temp.path().join("session.jsonl");
            std::fs::write(
                &path,
                lines,
            )
            .expect("write");

            let meta = parse_session(&path).unwrap();
            assert_eq!(meta.title.as_deref(), Some(title), "{case}");

        }
    }

    #[test]
    fn parse_session_prefers_thread_title() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("session.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"How do I deploy?\"}}\n"
            ),
        )
        .expect("write");

        let mut thread_titles = HashMap::new();
        thread_titles.insert(
            "test-id".to_string(),
            "Renamed deployment thread".to_string(),
        );

        let meta = parse_session_with_titles(&path, &thread_titles).unwrap();
        assert_eq!(meta.title.as_deref(), Some("Renamed deployment thread"));
    }

    #[test]
    fn load_thread_titles_from_state_db_trims_and_filters_titles() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let db_path = temp.path().join(CODEX_STATE_DB_FILENAME);
        let conn = Connection::open(&db_path).expect("open sqlite db");
        conn.execute(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, first_user_message TEXT NOT NULL)",
            [],
        )
        .expect("create threads table");
        conn.execute(
            "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
            ("thread-1", "  Renamed Codex thread  ", "First prompt"),
        )
        .expect("insert renamed thread");
        conn.execute(
            "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
            ("thread-2", "   ", "First prompt"),
        )
        .expect("insert blank thread");
        conn.execute(
            "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
            ("thread-3", "  First prompt  ", "First prompt"),
        )
        .expect("insert first-message title");
        drop(conn);

        let titles = load_thread_titles_from_db(&db_path);

        assert_eq!(
            titles.get("thread-1").map(String::as_str),
            Some("Renamed Codex thread")
        );
        assert!(!titles.contains_key("thread-2"));
        assert!(!titles.contains_key("thread-3"));
    }

    #[test]
    fn load_thread_titles_from_state_db_keeps_title_when_first_user_message_null() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let db_path = temp.path().join(CODEX_STATE_DB_FILENAME);
        let conn = Connection::open(&db_path).expect("open sqlite db");
        // Codex stores first_user_message as a nullable column (Option<String>);
        // a renamed thread can have a title before any first message is synced.
        conn.execute(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, first_user_message TEXT)",
            [],
        )
        .expect("create threads table");
        conn.execute(
            "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, NULL)",
            ("thread-1", "Renamed thread"),
        )
        .expect("insert renamed thread without first message");
        conn.execute(
            "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
            ("thread-2", "First prompt", "First prompt"),
        )
        .expect("insert first-message title");
        drop(conn);

        let titles = load_thread_titles_from_db(&db_path);

        // Kept: title present and no first message to compare against.
        assert_eq!(
            titles.get("thread-1").map(String::as_str),
            Some("Renamed thread")
        );
        // Filtered: title equals the first user message.
        assert!(!titles.contains_key("thread-2"));
    }

    #[test]
    fn load_thread_titles_from_session_index_uses_latest_name() {
        let temp = tempdir().expect("tempdir");
        let index_path = temp.path().join(CODEX_SESSION_INDEX_FILENAME);
        std::fs::write(
            &index_path,
            concat!(
                "{\"id\":\"thread-1\",\"thread_name\":\"Old name\",\"updated_at\":\"2026-07-01T00:00:00Z\"}\n",
                "{\"id\":\"thread-2\",\"thread_name\":\"   \",\"updated_at\":\"2026-07-01T00:00:00Z\"}\n",
                "not json\n",
                "{\"id\":\"thread-1\",\"thread_name\":\"  New name  \",\"updated_at\":\"2026-07-02T00:00:00Z\"}\n"
            ),
        )
        .expect("write session index");

        let titles = load_thread_titles_from_session_index(&index_path);

        assert_eq!(titles.get("thread-1").map(String::as_str), Some("New name"));
        assert!(!titles.contains_key("thread-2"));
    }

    #[test]
    fn load_thread_titles_prefers_state_db_explicit_title_over_session_index() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().expect("tempdir");
        let index_path = temp.path().join(CODEX_SESSION_INDEX_FILENAME);
        std::fs::write(
            &index_path,
            concat!(
                "{\"id\":\"thread-1\",\"thread_name\":\"Legacy name\",\"updated_at\":\"2026-07-01T00:00:00Z\"}\n",
                "{\"id\":\"thread-2\",\"thread_name\":\"Legacy fallback\",\"updated_at\":\"2026-07-01T00:00:00Z\"}\n"
            ),
        )
        .expect("write session index");

        let db_path = temp.path().join(CODEX_STATE_DB_FILENAME);
        let conn = Connection::open(&db_path).expect("open sqlite db");
        conn.execute(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, first_user_message TEXT NOT NULL)",
            [],
        )
        .expect("create threads table");
        conn.execute(
            "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
            ("thread-1", "SQLite name", "First prompt"),
        )
        .expect("insert sqlite title");
        conn.execute(
            "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
            ("thread-2", "First prompt", "First prompt"),
        )
        .expect("insert first-message sqlite title");
        drop(conn);

        let titles = load_thread_titles_from_paths(&index_path, &[db_path]);

        assert_eq!(
            titles.get("thread-1").map(String::as_str),
            Some("SQLite name")
        );
        assert_eq!(
            titles.get("thread-2").map(String::as_str),
            Some("Legacy fallback")
        );
    }

    #[test]
    fn parse_session_skips_subagent_sessions() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("session.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-04-28T10:00:00Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"subagent-id\",\"cwd\":\"/tmp/project\",\"originator\":\"codex-tui\",\"source\":{\"subagent\":{\"thread_spawn\":{\"parent_thread_id\":\"parent-id\",\"depth\":1,\"agent_role\":\"explorer\"}}}}}\n",
                "{\"timestamp\":\"2026-04-28T10:00:01Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"Inspect the project\"}}\n"
            ),
        )
        .expect("write");

        assert!(parse_session(&path).is_none());
    }

    const ROOT_THREAD: &str = "00000000-0000-4000-8000-00000000000a";
    const OTHER_ROOT: &str = "00000000-0000-4000-8000-00000000000b";
    const CHILD: &str = "00000000-0000-4000-8000-0000000000c1";
    const GRANDCHILD: &str = "00000000-0000-4000-8000-0000000000c2";
    const OTHER_CHILD: &str = "00000000-0000-4000-8000-0000000000d1";
    const ORPHAN: &str = "00000000-0000-4000-8000-0000000000e1";
    const MISSING_PARENT: &str = "00000000-0000-4000-8000-0000000000ff";
    const REVIEW: &str = "00000000-0000-4000-8000-0000000000f1";

    /// 写一份 rollout：第一条是 `session_meta`（带一段长的基础指令），最后一条消息的时间是
    /// `last_ts`（列表扫描取它作活跃时间）。返回文件路径。
    fn write_rollout(dir: &Path, stamp: &str, id: &str, source: &str, last_ts: &str) -> PathBuf {
        std::fs::create_dir_all(dir).expect("dir");
        let path = dir.join(format!("rollout-{stamp}-{id}.jsonl"));
        let instructions = "x".repeat(20_000);
        std::fs::write(
            &path,
            format!(
                "{{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"/tmp/project\",\"source\":{source},\"base_instructions\":{{\"text\":\"{instructions}\"}}}}}}\n\
                 {{\"timestamp\":\"{last_ts}\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":\"hello\"}}}}\n",
            ),
        )
        .expect("write rollout");
        path
    }

    fn spawned_by(parent: &str, depth: u32) -> String {
        format!(
            "{{\"subagent\":{{\"thread_spawn\":{{\"parent_thread_id\":\"{parent}\",\"depth\":{depth},\"agent_role\":\"explorer\"}}}}}}"
        )
    }

    fn agent_of(path: &Path) -> String {
        rollout_agent(path).expect("agent")
    }

    /// 两个根线程（根线程 A 有两条分段）、A 下两层子代理（孙代压缩、在 archived_sessions）、
    /// B 下一个子代理、父线程不存在的孤儿、没有 thread_spawn 的 review 子代理
    struct SubagentTree {
        roots: Vec<PathBuf>,
        older_segment: PathBuf,
        newer_segment: PathBuf,
        other_root: PathBuf,
        child: PathBuf,
        grandchild: PathBuf,
        other_child: PathBuf,
        orphan: PathBuf,
        review: PathBuf,
    }

    fn subagent_tree(base: &Path) -> SubagentTree {
        let sessions = base.join("sessions");
        let archived = base.join("archived_sessions");
        let day1 = sessions.join("2026").join("03").join("06");
        let day2 = sessions.join("2026").join("03").join("07");
        // 文件名较大的一条活跃时间较早：挂靠按活跃时间，不按路径
        let newer_segment = write_rollout(
            &day1,
            "2026-03-06T21-50-12",
            ROOT_THREAD,
            "\"cli\"",
            "2026-03-08T10:00:00Z",
        );
        let older_segment = write_rollout(
            &day2,
            "2026-03-07T09-00-00",
            ROOT_THREAD,
            "\"vscode\"",
            "2026-03-07T09:30:00Z",
        );
        let other_root = write_rollout(
            &day1,
            "2026-03-06T08-00-00",
            OTHER_ROOT,
            "\"cli\"",
            "2026-03-06T08:30:00Z",
        );
        let child = write_rollout(
            &day1,
            "2026-03-06T22-00-00",
            CHILD,
            &spawned_by(ROOT_THREAD, 1),
            "2026-03-06T22:10:00Z",
        );
        let grandchild = compress_like_codex(&write_rollout(
            &archived,
            "2026-03-06T22-05-00",
            GRANDCHILD,
            &spawned_by(CHILD, 2),
            "2026-03-06T22:06:00Z",
        ));
        let other_child = write_rollout(
            &day1,
            "2026-03-06T08-10-00",
            OTHER_CHILD,
            &spawned_by(OTHER_ROOT, 1),
            "2026-03-06T08:20:00Z",
        );
        let orphan = write_rollout(
            &day2,
            "2026-03-07T11-00-00",
            ORPHAN,
            &spawned_by(MISSING_PARENT, 1),
            "2026-03-07T11:10:00Z",
        );
        let review = write_rollout(
            &day2,
            "2026-03-07T12-00-00",
            REVIEW,
            "{\"subagent\":\"review\"}",
            "2026-03-07T12:10:00Z",
        );
        SubagentTree {
            roots: vec![sessions, archived],
            older_segment,
            newer_segment,
            other_root,
            child,
            grandchild,
            other_child,
            orphan,
            review,
        }
    }

    fn path_string(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn codex_subagent_rollouts_attach_to_the_root_thread() {
        let temp = tempdir().expect("tempdir");
        let tree = subagent_tree(temp.path());
        let sessions = scan_sessions_in_roots_with_titles(&tree.roots, &HashMap::new());
        // 列表扫描不变：只有三条根线程记录，子代理都不在
        let mut listed: Vec<_> = sessions
            .iter()
            .map(|session| session.source_path.clone().unwrap())
            .collect();
        listed.sort();
        let mut expected_listed = vec![
            path_string(&tree.newer_segment),
            path_string(&tree.older_segment),
            path_string(&tree.other_root),
        ];
        expected_listed.sort();
        assert_eq!(listed, expected_listed);
        let newer = sessions
            .iter()
            .find(|s| s.source_path.as_deref() == Some(path_string(&tree.newer_segment).as_str()))
            .unwrap();
        let older = sessions
            .iter()
            .find(|s| s.source_path.as_deref() == Some(path_string(&tree.older_segment).as_str()))
            .unwrap();
        assert!(newer.last_active_at > older.last_active_at);

        // depth 2 的子代理挂到最上层父线程；父线程两条分段时挂到活跃时间较近的那条；
        // 父线程不存在的孤儿、没有 thread_spawn 的 review 子代理不产出
        let mut status = ScanStatus::default();
        let found = subagent_rollouts_in(&tree.roots, &sessions, &mut status);
        assert!(!status.incomplete);
        let mut expected = vec![
            (
                path_string(&tree.newer_segment),
                tree.child.clone(),
                agent_of(&tree.child),
            ),
            (
                path_string(&tree.newer_segment),
                tree.grandchild.clone(),
                agent_of(&tree.grandchild),
            ),
            (
                path_string(&tree.other_root),
                tree.other_child.clone(),
                agent_of(&tree.other_child),
            ),
        ];
        expected.sort();
        assert_eq!(found, expected);
        // agent 是文件名去掉扩展名；压缩形态同样去掉 `.jsonl.zst`
        assert_eq!(
            agent_of(&tree.child),
            format!("rollout-2026-03-06T22-00-00-{CHILD}")
        );
        assert_eq!(
            agent_of(&tree.grandchild),
            format!("rollout-2026-03-06T22-05-00-{GRANDCHILD}")
        );

        // 父线程不在列表里：它的子代理不产出（这里 B 不在列表里）
        let without_other: Vec<_> = sessions
            .iter()
            .filter(|s| s.session_id != OTHER_ROOT)
            .cloned()
            .collect();
        let found = subagent_rollouts_in(&tree.roots, &without_other, &mut ScanStatus::default());
        assert_eq!(
            found
                .iter()
                .map(|(parent, _, _)| parent.clone())
                .collect::<Vec<_>>(),
            vec![path_string(&tree.newer_segment); 2]
        );

        // 父线程两条分段都取不到活跃时间时按 source_path 取最后一条
        let undated: Vec<_> = sessions
            .iter()
            .cloned()
            .map(|mut s| {
                s.last_active_at = None;
                s
            })
            .collect();
        let found = subagent_rollouts_in(&tree.roots, &undated, &mut ScanStatus::default());
        let child_parent = found
            .iter()
            .find(|(_, path, _)| *path == tree.child)
            .map(|(parent, _, _)| parent.clone());
        assert_eq!(child_parent, Some(path_string(&tree.older_segment)));

        // 列表里没有 Codex 会话时不产出
        assert!(subagent_rollouts_in(&tree.roots, &[], &mut ScanStatus::default()).is_empty());
    }

    #[test]
    fn codex_subagent_rollout_path_checks_the_root_thread() {
        let temp = tempdir().expect("tempdir");
        let tree = subagent_tree(temp.path());
        let resolve =
            |parent: &Path, agent: &str| subagent_rollout_path_in(&tree.roots, parent, agent);

        // agent 原样传回得到同一个文件；按线程 id 核对，两条分段都算这个会话
        for parent in [&tree.newer_segment, &tree.older_segment] {
            assert_eq!(
                resolve(parent, &agent_of(&tree.child)),
                Some(tree.child.clone())
            );
            assert_eq!(
                resolve(parent, &agent_of(&tree.grandchild)),
                Some(tree.grandchild.clone())
            );
        }
        assert_eq!(
            resolve(&tree.other_root, &agent_of(&tree.other_child)),
            Some(tree.other_child.clone())
        );

        // agent 属于别的父线程：返回 None
        assert_eq!(
            resolve(&tree.newer_segment, &agent_of(&tree.other_child)),
            None
        );
        assert_eq!(resolve(&tree.other_root, &agent_of(&tree.child)), None);
        assert_eq!(resolve(&tree.other_root, &agent_of(&tree.grandchild)), None);
        // 孤儿、没有父线程的子代理、根线程自己、不存在的 agent、父会话本身是子代理
        assert_eq!(resolve(&tree.newer_segment, &agent_of(&tree.orphan)), None);
        assert_eq!(resolve(&tree.newer_segment, &agent_of(&tree.review)), None);
        assert_eq!(
            resolve(&tree.newer_segment, &agent_of(&tree.older_segment)),
            None
        );
        assert_eq!(resolve(&tree.newer_segment, "rollout-missing"), None);
        assert_eq!(resolve(&tree.newer_segment, ""), None);
        assert_eq!(resolve(&tree.child, &agent_of(&tree.grandchild)), None);
        // 父会话文件不在
        assert_eq!(
            resolve(&temp.path().join("gone.jsonl"), &agent_of(&tree.child)),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_codex_rollout_marks_discovery_incomplete() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempdir().expect("tempdir");
        let tree = subagent_tree(temp.path());
        let sessions = scan_sessions_in_roots_with_titles(&tree.roots, &HashMap::new());
        std::fs::set_permissions(&tree.orphan, std::fs::Permissions::from_mode(0o000))
            .expect("chmod");
        if std::fs::File::open(&tree.orphan).is_ok() {
            // 以 root 运行时权限位不起作用，测不了
            return;
        }
        let mut status = ScanStatus::default();
        let found = subagent_rollouts_in(&tree.roots, &sessions, &mut status);
        std::fs::set_permissions(&tree.orphan, std::fs::Permissions::from_mode(0o644))
            .expect("chmod back");
        assert!(
            status.incomplete,
            "an unreadable rollout may belong to any parent"
        );
        assert_eq!(found.len(), 3, "readable rollouts are still returned");
    }

    #[test]
    fn parse_session_truncates_long_title() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("session.jsonl");
        let long_msg = "a".repeat(200);
        std::fs::write(
            &path,
            format!(
                "{{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"test-id\",\"cwd\":\"/tmp/p\"}}}}\n\
                 {{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":\"{long_msg}\"}}}}\n",
            ),
        )
        .expect("write");

        let meta = parse_session(&path).unwrap();
        let title = meta.title.unwrap();
        assert!(title.len() <= TITLE_MAX_CHARS + 3); // +3 for "..."
        assert!(title.ends_with("..."));
    }

    /// 一行 rollout：会话元数据或 response_item 消息
    fn meta_line(session_id: &str, cwd: &str) -> String {
        serde_json::json!({
            "timestamp": "2026-03-06T21:50:12Z",
            "type": "session_meta",
            "payload": {"id": session_id, "cwd": cwd},
        })
        .to_string()
    }

    fn message_line(role: &str, content: Value) -> String {
        serde_json::json!({
            "timestamp": "2026-03-06T21:50:13Z",
            "type": "response_item",
            "payload": {"type": "message", "role": role, "content": content},
        })
        .to_string()
    }

    fn write_lines(path: &Path, lines: &[String]) {
        std::fs::write(path, lines.join("\n") + "\n").expect("write session");
    }

    #[test]
    fn title_skips_injected_tag_blocks() {
        use serde_json::json;
        let plugins = "<recommended_plugins>\nHere is a list of plugins that are available but not installed.\n- Box (box@openai-curated-remote)\n</recommended_plugins>";
        let env = "<environment_context>\n  <cwd>/tmp/project</cwd>\n</environment_context>";
        let image_items = json!([
            {"type": "input_text", "text": "<image name=[Image #1] path=\"/tmp/a.png\">"},
            {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
            {"type": "input_text", "text": "</image>"},
            {"type": "input_text", "text": "分析 [Image #1] 原因"},
        ]);
        for (case, messages, title) in [
            (
                "plugins block, question and environment as separate items",
                vec![json!([
                    {"type": "input_text", "text": plugins},
                    {"type": "input_text", "text": "How do I deploy?"},
                    {"type": "input_text", "text": env},
                ])],
                "How do I deploy?",
            ),
            (
                "plugins block followed by the question in one string",
                vec![json!(format!("{plugins}\nHow do I deploy?"))],
                "How do I deploy?",
            ),
            (
                "message with only injected blocks is skipped",
                vec![
                    json!([
                        {"type": "input_text", "text": plugins},
                        {"type": "input_text", "text": env},
                    ]),
                    json!("Fix the login bug"),
                ],
                "Fix the login bug",
            ),
            (
                "apps page, turn_aborted and subagent notices are skipped",
                vec![
                    json!("<external_codex_apps_open_page>{\"page_id\":null}</external_codex_apps_open_page>"),
                    json!("<turn_aborted>\nThe user interrupted the previous turn on purpose.\n</turn_aborted>"),
                    json!("<subagent_notification>\n{\"agent_path\":\"x\"}\n</subagent_notification>"),
                    json!("Fix the login bug"),
                ],
                "Fix the login bug",
            ),
            ("image wrapper tags are dropped", vec![image_items], "分析 [Image #1] 原因"),
            (
                "bare image tags after the question are dropped",
                vec![json!([
                    {"type": "input_text", "text": "分析一下这个报错"},
                    {"type": "input_text", "text": "<image>"},
                    {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
                    {"type": "input_text", "text": "</image>"},
                ])],
                "分析一下这个报错",
            ),
            (
                "unknown tags stay as they are",
                vec![json!("<div> 为什么不渲染")],
                "<div> 为什么不渲染",
            ),
        ] {
            let temp = tempdir().expect("tempdir");
            let path = temp.path().join("session.jsonl");
            let mut lines = vec![meta_line("test-id", "/tmp/project")];
            lines.extend(messages.into_iter().map(|m| message_line("user", m)));
            write_lines(&path, &lines);

            let meta = parse_session(&path).expect(case);
            assert_eq!(meta.title.as_deref(), Some(title), "{case}");
        }

        // 线程标题优先，本身不做清理
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("session.jsonl");
        write_lines(
            &path,
            &[
                meta_line("test-id", "/tmp/project"),
                message_line("user", json!(format!("{plugins}\nHow do I deploy?"))),
            ],
        );
        let thread_titles = HashMap::from([(
            "test-id".to_string(),
            "<recommended_plugins> renamed thread".to_string(),
        )]);
        let meta = parse_session_with_titles(&path, &thread_titles).unwrap();
        assert_eq!(
            meta.title.as_deref(),
            Some("<recommended_plugins> renamed thread")
        );
    }

    #[test]
    fn summary_skips_turn_aborted_and_tool_only_messages() {
        use serde_json::json;
        let aborted =
            "<turn_aborted>\nThe previous turn was interrupted on purpose.\n</turn_aborted>";
        for (case, tail, summary) in [
            (
                "body, tool-only message, then turn_aborted",
                vec![
                    message_line(
                        "assistant",
                        json!([{"type": "output_text", "text": "Deployed to staging."}]),
                    ),
                    message_line(
                        "assistant",
                        json!([{"type": "tool_use", "name": "Bash", "input": {}}]),
                    ),
                    message_line(
                        "developer",
                        json!([{"type": "input_text", "text": aborted}]),
                    ),
                    message_line("user", json!([{"type": "input_text", "text": aborted}])),
                ],
                Some("Deployed to staging."),
            ),
            (
                "a body starting with a Markdown link is a body",
                vec![
                    message_line("user", json!("merge it")),
                    message_line(
                        "assistant",
                        json!([{"type": "output_text", "text": "[PR #462](https://example.com/pull/462) is merged."}]),
                    ),
                ],
                Some("[PR #462](https://example.com/pull/462) is merged."),
            ),
            (
                "developer instructions are not a body",
                vec![
                    message_line("user", json!("Fix the login bug")),
                    message_line(
                        "developer",
                        json!([{"type": "input_text", "text": "<permissions instructions>"}]),
                    ),
                ],
                Some("Fix the login bug"),
            ),
            (
                "no body in the tail gives no summary",
                vec![
                    message_line(
                        "assistant",
                        json!([{"type": "tool_use", "name": "Bash", "input": {}}]),
                    ),
                    message_line(
                        "developer",
                        json!([{"type": "input_text", "text": aborted}]),
                    ),
                ],
                None,
            ),
        ] {
            let temp = tempdir().expect("tempdir");
            let path = temp.path().join("session.jsonl");
            let mut lines = vec![meta_line("test-id", "/tmp/project")];
            lines.extend(tail);
            write_lines(&path, &lines);

            let meta = parse_session(&path).expect(case);
            assert_eq!(meta.summary.as_deref(), summary, "{case}");
        }
    }

    #[test]
    fn title_reads_past_head_when_first_user_message_is_late() {
        use serde_json::json;
        let injected = |i: usize| {
            message_line(
                "user",
                json!(format!(
                    "<environment_context>\n  <n>{i}</n>\n</environment_context>"
                )),
            )
        };
        let session = |filler: usize| {
            let mut lines = vec![meta_line("test-id", "/tmp/my-project")];
            lines.extend((0..filler).map(injected));
            lines.push(message_line("user", json!("Late question")));
            lines
        };

        // 第一条用户消息在第 14 行，超出开头的 HEAD_LINES；压缩与否结果相同
        let temp = tempdir().expect("tempdir");
        let plain = temp.path().join("rollout-late.jsonl");
        write_lines(&plain, &session(HEAD_LINES + 3));
        let meta = parse_session(&plain).unwrap();
        assert_eq!(meta.title.as_deref(), Some("Late question"));
        assert_eq!(meta.session_id, "test-id");
        assert_eq!(meta.project_dir.as_deref(), Some("/tmp/my-project"));
        let compressed = compress_like_codex(&plain);
        let meta = scan_session_file(&compressed).unwrap().unwrap();
        assert_eq!(meta.title.as_deref(), Some("Late question"));

        // 多读有上限：超出 EXTENDED_HEAD_LINES 的仍退回目录名
        let far = temp.path().join("rollout-far.jsonl");
        write_lines(&far, &session(EXTENDED_HEAD_LINES));
        let meta = parse_session(&far).unwrap();
        assert_eq!(meta.title.as_deref(), Some("my-project"));
    }

    #[test]
    fn load_messages_includes_function_call_and_output() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("session.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"list files\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"function_call\",\"name\":\"shell\",\"arguments\":\"{\\\"cmd\\\":[\\\"ls\\\"]}\",\"call_id\":\"call_1\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:15Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"call_id\":\"call_1\",\"output\":\"file1.txt\\nfile2.txt\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:16Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Done.\"}]}}\n",
            ),
        )
        .expect("write");

        let msgs = load_messages(&path).expect("load");
        assert_eq!(msgs.len(), 4);

        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[0].content, "list files");

        assert_eq!(msgs[1].role, "assistant");
        assert!(msgs[1].content.contains("[Tool: shell]"));

        assert_eq!(msgs[2].role, "tool");
        assert!(msgs[2].content.contains("file1.txt"));

        assert_eq!(msgs[3].role, "assistant");
        assert_eq!(msgs[3].content, "Done.");
    }

    // ─── load_messages：结构化 blocks（§4.2）────────────────────────────

    const T1: &str = "turn-1";
    const T2: &str = "turn-2";
    const T3: &str = "turn-3";
    const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    fn ts(sec: u32) -> String {
        format!("2026-10-03T08:00:{sec:02}.000Z")
    }

    fn line(sec: u32, ty: &str, payload: Value) -> String {
        serde_json::json!({ "timestamp": ts(sec), "ordinal": sec, "type": ty, "payload": payload })
            .to_string()
    }

    fn item(sec: u32, item: Value) -> String {
        line(
            sec,
            "event_msg",
            serde_json::json!({ "type": "item_completed", "turn_id": T1, "item": item }),
        )
    }

    /// 覆盖 §4.2 各映射的小型 rollout
    fn rollout_fixture() -> Vec<String> {
        use serde_json::json;
        let exec_read = "const r = await tools.exec_command({cmd:\"sed -n '1,80p' README.md\", workdir:\"/p\"});\ntext(r.output);";
        let exec_rg = "text((await tools.exec_command({cmd:\"rg -n \\\"--legacy\\\" docs\",\"max_output_tokens\":2000})).output)";
        let exec_multi = "text((await tools.exec_command({cmd:\"git status\"})).output);\ntext((await tools.exec_command({cmd:\"cargo test\"})).output);";
        let patch = "*** Begin Patch\n*** Update File: README.md\n@@\n ```bash\n-brew install demo\n-demo init --legacy\n+cargo install demo\n+demo init\n+demo doctor\n ```\n*** End Patch";
        vec![
            line(0, "session_meta", json!({ "id": "s1", "cwd": "/p" })),
            line(
                0,
                "event_msg",
                json!({ "type": "task_started", "turn_id": T1 }),
            ),
            line(
                0,
                "turn_context",
                json!({ "turn_id": T1, "model": "gpt-6.1", "cwd": "/p", "summary": "auto" }),
            ),
            line(
                0,
                "response_item",
                json!({ "type": "message", "id": "msg_dev", "role": "developer",
                "content": [{ "type": "input_text", "text": "<permissions instructions>\nsandbox\n</permissions instructions>" }] }),
            ),
            line(
                0,
                "response_item",
                json!({ "type": "message", "role": "user",
                "content": [{ "type": "input_text", "text": "# AGENTS.md instructions for /p\n\n<INSTRUCTIONS>\n- 中文\n</INSTRUCTIONS>" }] }),
            ),
            line(
                0,
                "response_item",
                json!({ "type": "message", "role": "user",
                "content": [{ "type": "input_text", "text": "<environment_context>\n  <cwd>/p</cwd>\n</environment_context>" }] }),
            ),
            line(
                2,
                "response_item",
                json!({ "type": "message", "id": "msg_user", "role": "user", "content": [
                { "type": "input_text", "text": "按截图更新 README" },
                { "type": "input_text", "text": "<image name=[Image #1] path=\"/tmp/a.png\">" },
                { "type": "input_image", "image_url": PNG, "detail": "high" },
                { "type": "input_text", "text": "</image>" },
            ] }),
            ),
            line(
                6,
                "response_item",
                json!({ "type": "reasoning", "id": "rs_1",
                "summary": [{ "type": "summary_text", "text": "**Inspecting README**" }], "encrypted_content": "gAAA" }),
            ),
            // exec + CommandExecution（parsed_cmd=read）
            line(
                8,
                "response_item",
                json!({ "type": "custom_tool_call", "id": "ctc_1", "status": "completed",
                "call_id": "call_read", "name": "exec", "input": exec_read }),
            ),
            item(
                8,
                json!({ "type": "CommandExecution", "id": "exec-1", "command": ["/bin/zsh", "-lc", "sed -n '1,80p' README.md"],
                "cwd": "file:///p", "parsed_cmd": [{ "type": "read", "cmd": "sed -n '1,80p' README.md", "name": "README.md" }],
                "source": "unified_exec_startup", "status": "completed", "exit_code": 0,
                "duration": { "secs": 0, "nanos": 118_000_000 }, "aggregated_output": "# demo\n", "formatted_output": "# demo\n" }),
            ),
            line(
                9,
                "response_item",
                json!({ "type": "custom_tool_call_output", "id": "ctco_1", "call_id": "call_read", "output": [
                { "type": "input_text", "text": "Script completed\nWall time 0.1 seconds\nOutput:\n" },
                { "type": "input_text", "text": "# demo\n\n## Install\n" },
            ] }),
            ),
            // exec 没有 CommandExecution：正则兜底取 cmd
            line(
                10,
                "response_item",
                json!({ "type": "custom_tool_call", "id": "ctc_2", "call_id": "call_rg", "name": "exec", "input": exec_rg }),
            ),
            line(
                11,
                "response_item",
                json!({ "type": "custom_tool_call_output", "id": "ctco_2", "call_id": "call_rg",
                "output": "Script completed\nWall time 0.042 seconds\nOutput:\n" }),
            ),
            // exec 一次跑两条命令：拆成 #1、#2，第二条失败
            line(
                12,
                "response_item",
                json!({ "type": "custom_tool_call", "id": "ctc_3", "call_id": "call_multi", "name": "exec", "input": exec_multi }),
            ),
            item(
                12,
                json!({ "type": "CommandExecution", "id": "exec-2", "command": ["/bin/zsh", "-lc", "git status"], "cwd": "file:///p",
                "parsed_cmd": [{ "type": "unknown", "cmd": "git status" }], "status": "completed", "exit_code": 0,
                "duration": { "secs": 0, "nanos": 5_000_000 }, "aggregated_output": "On branch main\n" }),
            ),
            item(
                13,
                json!({ "type": "CommandExecution", "id": "exec-3", "command": ["/bin/zsh", "-lc", "cargo test"], "cwd": "file:///p",
                "parsed_cmd": [{ "type": "unknown", "cmd": "cargo test" }], "status": "failed", "exit_code": 101,
                "duration": { "secs": 3, "nanos": 0 }, "aggregated_output": "test failed\n" }),
            ),
            line(
                13,
                "response_item",
                json!({ "type": "custom_tool_call_output", "id": "ctco_3", "call_id": "call_multi", "output": [
                { "type": "input_text", "text": "Script completed\nWall time 3.1 seconds\nOutput:\n" },
                { "type": "input_text", "text": "On branch main\ntest failed\n" },
            ] }),
            ),
            // 两条加密思考只留一条；apply_patch + FileChange
            line(
                14,
                "response_item",
                json!({ "type": "reasoning", "id": "rs_2", "summary": [], "encrypted_content": "gAAA" }),
            ),
            line(
                14,
                "response_item",
                json!({ "type": "reasoning", "id": "rs_3", "summary": [], "encrypted_content": "gAAB" }),
            ),
            line(
                15,
                "response_item",
                json!({ "type": "custom_tool_call", "id": "ctc_4", "call_id": "call_patch", "name": "apply_patch", "input": patch }),
            ),
            item(
                15,
                json!({ "type": "FileChange", "id": "exec-4", "changes": { "/p/README.md": { "type": "update",
                "unified_diff": "@@ -1,4 +1,5 @@\n ```bash\n-brew install demo\n-demo init --legacy\n+cargo install demo\n+demo init\n+demo doctor\n ```\n", "move_path": null } },
                "status": "completed", "stdout": "Success.", "stderr": "" }),
            ),
            line(
                16,
                "response_item",
                json!({ "type": "custom_tool_call_output", "id": "ctco_4", "call_id": "call_patch",
                "output": "Exit code: 0\nWall time: 0.064 seconds\nOutput:\nSuccess. Updated the following files:\nM README.md\n" }),
            ),
            // function_call namespace=mcp__* + McpToolCall + 输出里的图片
            line(
                20,
                "response_item",
                json!({ "type": "function_call", "id": "fc_1", "name": "js", "namespace": "mcp__cua_repl",
                "arguments": "{\"code\":\"await page.goto('http://localhost:4173');\",\"title\":\"打开页面\"}", "call_id": "call_mcp" }),
            ),
            item(
                22,
                json!({ "type": "McpToolCall", "id": "call_mcp", "server": "cua_repl", "tool": "js", "arguments": { "code": "x" },
                "status": "completed", "result": { "content": [{ "type": "text", "text": "Navigated" }], "isError": false },
                "duration": { "secs": 2, "nanos": 810_000_000 } }),
            ),
            line(
                23,
                "response_item",
                json!({ "type": "function_call_output", "id": "fco_1", "call_id": "call_mcp", "output": [
                { "type": "input_text", "text": "Wall time: 2.8 seconds\nOutput:\nNavigated to http://localhost:4173" },
                { "type": "input_image", "image_url": PNG },
            ] }),
            ),
            // web_search_call 没有 id：借用前面 WebSearch 项的 id
            item(
                25,
                json!({ "type": "WebSearch", "id": "ws_1", "query": "demo doctor", "action": { "type": "search", "query": "demo doctor" } }),
            ),
            line(
                26,
                "response_item",
                json!({ "type": "web_search_call", "status": "completed", "action": { "type": "search", "query": "demo doctor" } }),
            ),
            // 后台进程结束：没有可归属的调用，单独成块
            item(
                27,
                json!({ "type": "CommandExecution", "id": "exec-bg", "command": ["/bin/zsh", "-lc", "pnpm install"], "cwd": "file:///p",
                "parsed_cmd": [], "status": "completed", "exit_code": 0, "duration": { "secs": 9, "nanos": 0 }, "aggregated_output": "done\n" }),
            ),
            item(
                28,
                json!({ "type": "ImageView", "id": "exec-5", "path": "file:///p/shot.png" }),
            ),
            item(
                29,
                json!({ "type": "AgentMessage", "id": "msg_final", "content": [{ "type": "Text", "text": "已更新" }], "phase": "final_answer" }),
            ),
            line(
                30,
                "response_item",
                json!({ "type": "message", "id": "msg_final", "role": "assistant",
                "content": [{ "type": "output_text", "text": "README 已更新。" }] }),
            ),
            line(
                30,
                "token_usage_record",
                json!({ "turn_id": T1, "usage": { "input_tokens": 10 },
                "turn_token_usage": { "input_tokens": 48211, "cached_input_tokens": 40960, "cache_write_input_tokens": 0, "output_tokens": 1290, "reasoning_output_tokens": 512, "total_tokens": 49501 } }),
            ),
            line(
                31,
                "event_msg",
                json!({ "type": "task_complete", "turn_id": T1, "last_agent_message": "README 已更新。" }),
            ),
            // 第二轮：模型切换 + 中断
            line(
                40,
                "event_msg",
                json!({ "type": "thread_settings_applied", "thread_settings": { "model": "gpt-6.1-codex" } }),
            ),
            line(
                40,
                "event_msg",
                json!({ "type": "task_started", "turn_id": T2 }),
            ),
            line(
                41,
                "response_item",
                json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "再跑一遍 pnpm build" }] }),
            ),
            line(
                45,
                "response_item",
                json!({ "type": "function_call", "id": "fc_2", "name": "exec_command",
                "arguments": "{\"cmd\":\"pnpm build\",\"workdir\":\"/p/docs\"}", "call_id": "call_build" }),
            ),
            line(
                50,
                "event_msg",
                json!({ "type": "turn_aborted", "turn_id": T2, "reason": "interrupted", "duration_ms": 95000 }),
            ),
            // 第三轮：压缩、IDE 上下文提问、子代理消息
            line(
                55,
                "compacted",
                json!({ "message": "Summary: README updated.", "replacement_history": [{ "type": "message", "role": "user", "content": [] }] }),
            ),
            item(55, json!({ "type": "ContextCompaction", "id": "cmp-1" })),
            line(
                56,
                "event_msg",
                json!({ "type": "task_started", "turn_id": T3 }),
            ),
            line(
                57,
                "response_item",
                json!({ "type": "message", "role": "user", "content": [{ "type": "input_text",
                "text": "# Context from my IDE setup:\n\n## Open tabs:\n- README.md\n\n## My request for Codex:\n检查 docs 死链" }] }),
            ),
            line(
                58,
                "response_item",
                json!({ "type": "agent_message", "id": "amsg_1", "author": "/root/docs", "recipient": "/root",
                "content": [{ "type": "input_text", "text": "Found 2 broken links\ndocs/a.md:14" }, { "type": "encrypted_content", "encrypted_content": "gAAA" }] }),
            ),
        ]
    }

    /// 审查 #7825：Codex 0.119–0.128 的写入顺序是「调用 → 输出 → item_completed」，
    /// 迟到的 CommandExecution 不能再单独成一个步骤，只回填退出码和耗时
    /// 模型写坏的补丁被 `apply_patch verification failed` 拒绝：显示失败、不报增删行数；
    /// 正文里漏了前缀、以 `- ` 开头的 Markdown 列表行不算删除
    #[test]
    fn rejected_apply_patch_is_an_error_without_line_counts() {
        use serde_json::json;
        let patch = "*** Begin Patch\n*** Update File: notes.md\n@@\n## Todo\n- old item\n+- new item\n*** Add File: list.md\n+# List\n- forgot the plus\n*** End Patch\n- trailing";
        let lines = vec![
            line(0, "session_meta", json!({ "id": "s1", "cwd": "/p" })),
            line(
                0,
                "event_msg",
                json!({ "type": "task_started", "turn_id": T1 }),
            ),
            line(
                0,
                "response_item",
                json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "edit notes" }] }),
            ),
            line(
                1,
                "response_item",
                json!({ "type": "custom_tool_call", "id": "ctc_1", "call_id": "call_bad", "name": "apply_patch", "input": patch }),
            ),
            line(
                2,
                "response_item",
                json!({ "type": "custom_tool_call_output", "call_id": "call_bad",
                "output": "apply_patch verification failed: Failed to find expected lines in /p/notes.md:\n## Todo\n- old item" }),
            ),
        ];
        let (_tmp, _path, msgs) = load_fixture(&lines);

        let SessionBlock::ToolCall { diff, .. } = find_call(&msgs, "call_bad") else {
            unreachable!()
        };
        let diff = diff.as_ref().unwrap();
        assert_eq!(diff.files.len(), 2);
        assert_eq!((diff.added, diff.removed), (0, 0));
        assert!(diff.files.iter().all(|f| f.added == 0 && f.removed == 0));
        let SessionBlock::ToolResult { status, .. } = find_result(&msgs, "call_bad") else {
            unreachable!()
        };
        assert_eq!(*status, ToolStatus::Error);
    }

    #[test]
    fn late_item_completed_after_output_does_not_duplicate_the_command() {
        use serde_json::json;
        let lines = vec![
            line(0, "session_meta", json!({ "id": "s1", "cwd": "/p" })),
            line(
                0,
                "event_msg",
                json!({ "type": "task_started", "turn_id": T1 }),
            ),
            line(
                0,
                "response_item",
                json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "list files" }] }),
            ),
            line(
                1,
                "response_item",
                json!({ "type": "function_call", "id": "fc_1", "name": "exec_command",
                "arguments": "{\"cmd\":\"ls -la\",\"workdir\":\"/p\"}", "call_id": "call_ls" }),
            ),
            line(
                2,
                "response_item",
                json!({ "type": "function_call_output", "call_id": "call_ls", "output": "total 0\nREADME.md\n" }),
            ),
            item(
                3,
                json!({ "type": "CommandExecution", "id": "call_ls", "command": ["/bin/zsh", "-lc", "ls -la"], "cwd": "file:///p",
                "parsed_cmd": [{ "type": "unknown", "cmd": "ls -la" }], "status": "failed", "exit_code": 2,
                "duration": { "secs": 1, "nanos": 500_000_000 }, "aggregated_output": "total 0\nREADME.md\n" }),
            ),
        ];
        let (_temp, _path, msgs) = load_fixture(&lines);

        assert_eq!(calls(&msgs).len(), 1, "同一条命令只能有一个步骤");
        let results: Vec<_> = msgs
            .iter()
            .flat_map(|m| &m.blocks)
            .filter(|b| matches!(b, SessionBlock::ToolResult { .. }))
            .collect();
        assert_eq!(results.len(), 1);
        match find_result(&msgs, "call_ls") {
            SessionBlock::ToolResult {
                status,
                exit_code,
                duration_ms,
                ..
            } => {
                assert_eq!(*exit_code, Some(2), "退出码从迟到的 item_completed 回填");
                assert_eq!(*duration_ms, Some(1500));
                assert_eq!(
                    *status,
                    ToolStatus::Error,
                    "失败状态从迟到的 item_completed 回填"
                );
            }
            other => panic!("unexpected block {other:?}"),
        }
    }

    /// #9647：注入上下文里超过 700 字节的 `/goal` 目标被 Codex 省略，完整目标在
    /// `thread_goal_updated` 里；每轮结算用量的重复记录不再显示，状态变了才再显示
    #[test]
    fn goal_updates_show_the_full_objective_once_per_status() {
        use serde_json::json;
        let objective = format!(
            "Migrate the docs site. {}",
            "Keep every link working. ".repeat(40)
        );
        let goal = |status: &str, tokens: i64| {
            json!({ "type": "thread_goal_updated", "threadId": "t1", "turnId": T1,
            "goal": { "threadId": "t1", "objective": objective, "status": status,
            "tokensUsed": tokens, "timeUsedSeconds": 3, "createdAt": 1, "updatedAt": 2 } })
        };
        let lines = vec![
            line(0, "session_meta", json!({ "id": "t1", "cwd": "/p" })),
            line(1, "event_msg", goal("active", 0)),
            line(
                2,
                "event_msg",
                json!({ "type": "task_started", "turn_id": T1 }),
            ),
            line(
                2,
                "response_item",
                json!({ "type": "message", "role": "user", "content": [{ "type": "input_text",
                "text": "<codex_internal_context source=\"user_goal\">\nUser set the goal: [objective omitted; exceeds the evidence limit].\nUser set goal status: \"active\".\n</codex_internal_context>" }] }),
            ),
            line(5, "event_msg", goal("active", 1200)),
            line(6, "event_msg", goal("complete", 2400)),
            line(
                7,
                "event_msg",
                json!({ "type": "thread_goal_updated", "goal": { "objective": "  " } }),
            ),
        ];
        let (_tmp, _path, msgs) = load_fixture(&lines);

        let goals: Vec<_> = msgs
            .iter()
            .filter(|m| {
                matches!(
                    m.blocks.first(),
                    Some(SessionBlock::Event {
                        kind: EventKind::Goal,
                        ..
                    })
                )
            })
            .collect();
        assert_eq!(goals.len(), 2);
        for (msg, status) in goals.iter().zip(["active", "complete"]) {
            assert_eq!(msg.role, "system");
            assert!(!msg.injected);
            let [SessionBlock::Event { text, .. }, SessionBlock::Text { text: body, .. }] =
                msg.blocks.as_slice()
            else {
                panic!("unexpected goal blocks: {:?}", msg.blocks);
            };
            assert_eq!(text.as_deref(), Some(status));
            assert_eq!(body, &objective);
        }
        // 省略了目标的注入上下文照旧默认隐藏
        assert!(msgs
            .iter()
            .any(|m| m.injected && m.content.contains("objective omitted")));
    }

    fn load_fixture(lines: &[String]) -> (tempfile::TempDir, PathBuf, Vec<SessionMessage>) {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("rollout.jsonl");
        std::fs::write(&path, lines.join("\n") + "\n").expect("write");
        let msgs = load_messages(&path).expect("load");
        (temp, path, msgs)
    }

    fn calls(msgs: &[SessionMessage]) -> Vec<&SessionBlock> {
        msgs.iter()
            .flat_map(|m| &m.blocks)
            .filter(|b| matches!(b, SessionBlock::ToolCall { .. }))
            .collect()
    }

    fn find_call<'m>(msgs: &'m [SessionMessage], call_id: &str) -> &'m SessionBlock {
        calls(msgs)
            .into_iter()
            .find(|b| matches!(b, SessionBlock::ToolCall { id, .. } if id == call_id))
            .unwrap_or_else(|| panic!("tool_call {call_id} 不存在"))
    }

    fn find_result<'m>(msgs: &'m [SessionMessage], id: &str) -> &'m SessionBlock {
        msgs.iter()
            .flat_map(|m| &m.blocks)
            .find(|b| matches!(b, SessionBlock::ToolResult { call_id, .. } if call_id == id))
            .unwrap_or_else(|| panic!("tool_result {id} 不存在"))
    }

    /// 按 ContentRef 回读原文件（与 P2 的读取约定一致：行区间 + JSON Pointer）
    fn resolve(path: &Path, content: &ContentRef) -> Value {
        let ContentRef::Jsonl {
            offset,
            len,
            pointer,
        } = content
        else {
            panic!("不是 jsonl 引用: {content:?}");
        };
        let bytes = std::fs::read(path).unwrap();
        let slice = &bytes[*offset as usize..(*offset + u64::from(*len)) as usize];
        assert!(
            offset == &0 || bytes[*offset as usize - 1] == b'\n',
            "起点不在行首"
        );
        assert!(
            slice.ends_with(b"\n") && !slice[..slice.len() - 1].contains(&b'\n'),
            "区间不是完整一行"
        );
        let value: Value = serde_json::from_slice(slice).unwrap();
        value
            .pointer(pointer)
            .cloned()
            .unwrap_or_else(|| panic!("pointer {pointer} 无法解析"))
    }

    #[test]
    fn load_messages_maps_messages_and_injections() {
        let (_tmp, path, msgs) = load_fixture(&rollout_fixture());

        // developer → system 注入；AGENTS.md / environment_context → user 注入
        assert_eq!((msgs[0].role.as_str(), msgs[0].injected), ("system", true));
        assert!(msgs[1].injected && msgs[1].content.starts_with("# AGENTS.md"));
        assert!(msgs[2].injected && msgs[2].content.starts_with("<environment_context>"));
        assert_eq!(msgs[0].turn_id.as_deref(), Some(T1));

        // 用户提问：文字 + 图片（剥掉 <image> 包装标签）
        let question = &msgs[3];
        assert_eq!((question.role.as_str(), question.injected), ("user", false));
        assert!(
            matches!(&question.blocks[0], SessionBlock::Text { text, .. } if text == "按截图更新 README")
        );
        let SessionBlock::Image { image } = &question.blocks[1] else {
            panic!("缺图片块: {:?}", question.blocks);
        };
        assert_eq!(image.media_type, "image/png");
        let ImageSource::Inline { content } = &image.source else {
            panic!("应为内联图片");
        };
        assert_eq!(resolve(&path, content), Value::String(PNG.to_string()));
        assert!(question.content.contains("[Image: image/png"));

        // reasoning summary 并入下一条工具调用消息
        let thinking = &msgs[4];
        assert!(matches!(
            &thinking.blocks[0],
            SessionBlock::Thinking { summary: Some(s), redacted: false, .. } if s == "**Inspecting README**"
        ));
        assert!(
            matches!(&thinking.blocks[1], SessionBlock::ToolCall { id, .. } if id == "call_read")
        );

        // IDE 上下文提取出真正的提问
        let ide = msgs
            .iter()
            .find(|m| m.role == "user" && m.turn_id.as_deref() == Some(T3))
            .unwrap();
        assert_eq!(ide.content, "检查 docs 死链");
        assert!(!ide.injected);

        // 最终回复挂上模型、token 与 phase
        let reply = msgs
            .iter()
            .find(|m| m.content == "README 已更新。")
            .unwrap();
        let meta = reply.meta.as_ref().unwrap();
        assert_eq!(meta.model.as_deref(), Some("gpt-6.1"));
        assert_eq!(
            (
                meta.input_tokens,
                meta.output_tokens,
                meta.cache_read_tokens,
                meta.cache_write_tokens,
                meta.reasoning_tokens
            ),
            (Some(48211), Some(1290), Some(40960), None, Some(512))
        );
        assert_eq!(meta.stop_reason.as_deref(), Some("final_answer"));

        // 子代理消息
        let sub = msgs.last().unwrap();
        assert!(matches!(
            &sub.blocks[0],
            SessionBlock::Event { kind: EventKind::SubAgent, text: Some(t), .. } if t == "/root/docs: Found 2 broken links"
        ));
        assert!(
            matches!(&sub.blocks[1], SessionBlock::Text { text, .. } if text == "docs/a.md:14")
        );
    }

    #[test]
    fn load_messages_pairs_exec_with_command_execution() {
        let (_tmp, path, msgs) = load_fixture(&rollout_fixture());

        let SessionBlock::ToolCall {
            raw_name,
            kind,
            title,
            detail,
            input_preview,
            ..
        } = find_call(&msgs, "call_read")
        else {
            unreachable!()
        };
        assert_eq!(raw_name, "exec");
        assert_eq!(*kind, ToolKind::Read, "parsed_cmd=read");
        assert_eq!(
            title, "sed -n '1,80p' README.md",
            "取 CommandExecution 命令并去掉 zsh -lc"
        );
        assert_eq!(detail.as_deref(), Some("/p"));
        assert!(input_preview.starts_with("const r = await tools.exec_command"));

        let SessionBlock::ToolResult {
            status,
            preview,
            exit_code,
            duration_ms,
            full,
            truncated,
            ..
        } = find_result(&msgs, "call_read")
        else {
            unreachable!()
        };
        assert_eq!(*status, ToolStatus::Success);
        assert_eq!(
            preview, "# demo\n\n## Install",
            "去掉 Script completed 输出头"
        );
        assert_eq!((*exit_code, *duration_ms), (Some(0), Some(118)));
        assert!(!truncated && full.is_none());

        // 结果消息独立成 tool 角色
        let result_msg = msgs
            .iter()
            .find(|m| m.blocks.iter().any(|b| matches!(b, SessionBlock::ToolResult { call_id, .. } if call_id == "call_read")))
            .unwrap();
        assert_eq!(result_msg.role, "tool");
        assert_eq!(result_msg.id.as_deref(), Some("ctco_1"));
        let _ = path;
    }

    #[test]
    fn load_messages_exec_falls_back_to_regex_and_splits_multi_commands() {
        let (_tmp, _path, msgs) = load_fixture(&rollout_fixture());

        // 正则兜底（D12）：rg 开头 → search
        let SessionBlock::ToolCall { kind, title, .. } = find_call(&msgs, "call_rg") else {
            unreachable!()
        };
        assert_eq!(
            (*kind, title.as_str()),
            (ToolKind::Search, "rg -n \"--legacy\" docs")
        );
        let SessionBlock::ToolResult {
            status,
            preview,
            duration_ms,
            ..
        } = find_result(&msgs, "call_rg")
        else {
            unreachable!()
        };
        assert_eq!(
            (*status, preview.as_str(), *duration_ms),
            (ToolStatus::Success, "", Some(42))
        );

        // 两条 CommandExecution → call_multi#1 / #2
        assert!(calls(&msgs)
            .iter()
            .all(|b| !matches!(b, SessionBlock::ToolCall { id, .. } if id == "call_multi")));
        let SessionBlock::ToolCall { title, .. } = find_call(&msgs, "call_multi#1") else {
            unreachable!()
        };
        assert_eq!(title, "git status");
        let SessionBlock::ToolCall { title, .. } = find_call(&msgs, "call_multi#2") else {
            unreachable!()
        };
        assert_eq!(title, "cargo test");
        let SessionBlock::ToolResult {
            status, preview, ..
        } = find_result(&msgs, "call_multi#1")
        else {
            unreachable!()
        };
        assert_eq!(
            (*status, preview.as_str()),
            (ToolStatus::Success, "On branch main")
        );
        let SessionBlock::ToolResult {
            status,
            exit_code,
            duration_ms,
            ..
        } = find_result(&msgs, "call_multi#2")
        else {
            unreachable!()
        };
        assert_eq!(
            (*status, *exit_code, *duration_ms),
            (ToolStatus::Error, Some(101), Some(3000))
        );

        // 没有调用可归属的 CommandExecution 单独成块；ImageView 成图片消息
        let SessionBlock::ToolCall {
            raw_name, title, ..
        } = find_call(&msgs, "exec-bg")
        else {
            unreachable!()
        };
        assert_eq!(
            (raw_name.as_str(), title.as_str()),
            ("CommandExecution", "pnpm install")
        );
        assert!(matches!(
            find_result(&msgs, "exec-bg"),
            SessionBlock::ToolResult {
                status: ToolStatus::Success,
                ..
            }
        ));
        assert!(msgs.iter().flat_map(|m| &m.blocks).any(|b| matches!(
            b,
            SessionBlock::Image { image } if matches!(&image.source, ImageSource::LocalFile { path } if path == "/p/shot.png")
        )));
    }

    #[test]
    fn load_messages_apply_patch_uses_file_change_diff() {
        let (_tmp, path, msgs) = load_fixture(&rollout_fixture());

        // 两条加密思考合并为一个 redacted 块，并入 apply_patch 调用消息
        let patch_msg = msgs
            .iter()
            .find(|m| {
                m.blocks
                    .iter()
                    .any(|b| matches!(b, SessionBlock::ToolCall { id, .. } if id == "call_patch"))
            })
            .unwrap();
        assert_eq!(patch_msg.blocks.len(), 2);
        assert!(
            matches!(&patch_msg.blocks[0], SessionBlock::Thinking { redacted: true, text, .. } if text.is_empty())
        );
        assert_eq!(patch_msg.content, "[Tool: apply_patch] README.md");

        let SessionBlock::ToolCall {
            kind, title, diff, ..
        } = find_call(&msgs, "call_patch")
        else {
            unreachable!()
        };
        assert_eq!((*kind, title.as_str()), (ToolKind::Edit, "README.md"));
        let diff = diff.as_ref().unwrap();
        assert_eq!((diff.added, diff.removed), (3, 2));
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].path, "/p/README.md");
        assert_eq!(diff.files[0].op, DiffOp::Update);
        let full = resolve(&path, diff.full.as_ref().unwrap());
        assert!(full.as_str().unwrap().starts_with("@@ -1,4 +1,5 @@"));

        let SessionBlock::ToolResult {
            status,
            preview,
            exit_code,
            duration_ms,
            ..
        } = find_result(&msgs, "call_patch")
        else {
            unreachable!()
        };
        assert_eq!(*status, ToolStatus::Success);
        assert_eq!(
            preview,
            "Success. Updated the following files:\nM README.md"
        );
        assert_eq!((*exit_code, *duration_ms), (Some(0), Some(64)));
    }

    #[test]
    fn load_messages_maps_mcp_web_search_and_events() {
        let (_tmp, path, msgs) = load_fixture(&rollout_fixture());

        let SessionBlock::ToolCall {
            kind,
            title,
            server,
            detail,
            ..
        } = find_call(&msgs, "call_mcp")
        else {
            unreachable!()
        };
        assert_eq!((*kind, title.as_str()), (ToolKind::Mcp, "cua_repl.js"));
        assert_eq!(server.as_deref(), Some("cua_repl"));
        assert_eq!(
            detail.as_deref(),
            Some("await page.goto('http://localhost:4173');")
        );
        let SessionBlock::ToolResult {
            status,
            preview,
            duration_ms,
            images,
            ..
        } = find_result(&msgs, "call_mcp")
        else {
            unreachable!()
        };
        assert_eq!(*status, ToolStatus::Success);
        assert_eq!(preview, "Navigated to http://localhost:4173");
        assert_eq!(*duration_ms, Some(2800));
        assert_eq!(images.len(), 1);
        let ImageSource::Inline { content } = &images[0].source else {
            panic!("应为内联图片");
        };
        assert_eq!(resolve(&path, content), Value::String(PNG.to_string()));

        // web_search_call：调用 + 空结果在同一条消息
        let web = msgs
            .iter()
            .find(|m| {
                m.blocks
                    .iter()
                    .any(|b| matches!(b, SessionBlock::ToolCall { id, .. } if id == "ws_1"))
            })
            .unwrap();
        assert!(matches!(
            &web.blocks[..],
            [SessionBlock::ToolCall { kind: ToolKind::Web, title, raw_name, .. }, SessionBlock::ToolResult { status: ToolStatus::Success, .. }]
                if title == "demo doctor" && raw_name == "web_search"
        ));

        // 模型切换事件归到新一轮开头
        let change = msgs
            .iter()
            .position(|m| {
                matches!(
                    m.blocks.first(),
                    Some(SessionBlock::Event {
                        kind: EventKind::ModelChange,
                        ..
                    })
                )
            })
            .unwrap();
        assert_eq!(msgs[change].content, "gpt-6.1-codex");
        assert_eq!(msgs[change].turn_id.as_deref(), Some(T2));
        assert_eq!(msgs[change + 1].content, "再跑一遍 pnpm build");

        // turn_aborted：未完成的调用记为中断，再接 Aborted 事件
        let SessionBlock::ToolCall {
            kind,
            title,
            detail,
            ..
        } = find_call(&msgs, "call_build")
        else {
            unreachable!()
        };
        assert_eq!(
            (*kind, title.as_str(), detail.as_deref()),
            (ToolKind::Shell, "pnpm build", Some("/p/docs"))
        );
        assert!(matches!(
            find_result(&msgs, "call_build"),
            SessionBlock::ToolResult {
                status: ToolStatus::Interrupted,
                ..
            }
        ));
        let aborted = msgs
            .iter()
            .find(|m| {
                matches!(
                    m.blocks.first(),
                    Some(SessionBlock::Event {
                        kind: EventKind::Aborted,
                        ..
                    })
                )
            })
            .unwrap();
        assert_eq!(
            (aborted.role.as_str(), aborted.content.as_str()),
            ("system", "interrupted")
        );

        // compacted + ContextCompaction 只出一条压缩事件
        let compactions: Vec<_> = msgs
            .iter()
            .filter(|m| {
                matches!(
                    m.blocks.first(),
                    Some(SessionBlock::Event {
                        kind: EventKind::Compaction,
                        ..
                    })
                )
            })
            .collect();
        assert_eq!(compactions.len(), 1);
        assert_eq!(compactions[0].content, "Summary: README updated.");
    }

    /// 输出与契约 fixture 同形：能被模型无损往返，content 等于 blocks 投影，
    /// 且每种块用到的字段都在共享 fixture 出现过（或是可选的引用字段）。
    #[test]
    fn load_messages_output_matches_fixture_shape() {
        let (_tmp, _path, msgs) = load_fixture(&rollout_fixture());
        let json = serde_json::to_value(&msgs).unwrap();
        let round: Vec<SessionMessage> = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&round).unwrap(), json);
        for msg in &msgs {
            assert_eq!(msg.content, project_content(&msg.blocks));
            assert!(!msg.blocks.is_empty(), "Codex 消息都应有 blocks");
        }

        let mut known: HashMap<String, std::collections::HashSet<String>> = HashMap::new();
        for raw in [
            include_str!("../../../../tests/fixtures/sessions/codex.messages.json"),
            include_str!("../../../../tests/fixtures/sessions/claude.messages.json"),
            include_str!("../../../../tests/fixtures/sessions/opencode.messages.json"),
        ] {
            let fixture: Value = serde_json::from_str(raw).unwrap();
            for block in fixture
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|m| m["blocks"].as_array().cloned().unwrap_or_default())
            {
                let ty = block["type"].as_str().unwrap().to_string();
                known
                    .entry(ty)
                    .or_default()
                    .extend(block.as_object().unwrap().keys().cloned());
            }
        }
        for block in json
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["blocks"].as_array().cloned().unwrap_or_default())
        {
            let ty = block["type"].as_str().unwrap();
            let keys = known
                .get(ty)
                .unwrap_or_else(|| panic!("fixture 里没有块类型 {ty}"));
            for key in block.as_object().unwrap().keys() {
                assert!(keys.contains(key), "{ty}.{key} 不在 fixture 字段集合里");
            }
        }
    }

    #[test]
    fn wrapped_tag_text_is_injected() {
        assert!(is_wrapped_in_tag(
            "<recommended_plugins>\nx\n</recommended_plugins>"
        ));
        assert!(is_wrapped_in_tag(
            "<in-app-browser-context src=\"a\">x</in-app-browser-context>"
        ));
        assert!(!is_wrapped_in_tag("<div> 为什么不渲染"));
        assert!(!is_wrapped_in_tag("修一下 <b>x</b>"));
        assert!(!is_wrapped_in_tag("<a>x</b>"));
    }

    #[test]
    fn load_messages_handles_legacy_shell_output_and_truncation() {
        use serde_json::json;
        let long: String = (1..=40).map(|i| format!("line {i}\n")).collect();
        let legacy =
            json!({ "output": long, "metadata": { "exit_code": 2, "duration_seconds": 1.5 } })
                .to_string();
        let lines = vec![
            line(1, "response_item", json!({ "type": "message", "role": "user", "content": "run it" })),
            line(2, "response_item", json!({ "type": "function_call", "name": "shell",
                "arguments": "{\"command\":[\"bash\",\"-lc\",\"make\"]}", "call_id": "c1" })),
            line(3, "response_item", json!({ "type": "function_call_output", "call_id": "c1", "output": legacy })),
            // 键序不同的行：嗅探失败后走完整解析
            json!({ "payload": { "role": "assistant", "type": "message", "content": [{ "type": "output_text", "text": "ok" }] },
                "type": "response_item", "timestamp": ts(4) }).to_string(),
            "not json".to_string(),
        ];
        let (_tmp, path, msgs) = load_fixture(&lines);
        assert_eq!(msgs.len(), 4);
        let SessionBlock::ToolCall { title, .. } = find_call(&msgs, "c1") else {
            unreachable!()
        };
        assert_eq!(title, "make");
        let SessionBlock::ToolResult {
            status,
            exit_code,
            duration_ms,
            truncated,
            line_count,
            full,
            preview,
            ..
        } = find_result(&msgs, "c1")
        else {
            unreachable!()
        };
        assert_eq!(
            (*status, *exit_code, *duration_ms),
            (ToolStatus::Error, Some(2), Some(1500))
        );
        assert!(*truncated);
        assert_eq!(*line_count, 40);
        assert_eq!(preview.lines().count(), 12);
        assert!(resolve(&path, full.as_ref().unwrap())
            .as_str()
            .unwrap()
            .contains("line 40"));
        assert_eq!(msgs[3].content, "ok");
    }

    #[test]
    fn injected_title_and_summary_checks_keep_real_text_and_drop_injected_wrappers() {
        let sandwiched = "<environment_context>a</environment_context>\nReal question\n<environment_context>b</environment_context>";
        assert!(!is_injected_title_block(sandwiched));
        assert!(is_injected_title_block(
            "<environment_context>a</environment_context>\n<recommended_plugins>b</recommended_plugins>"
        ));
        assert!(!is_summary_text(
            "<subagent_notification>done</subagent_notification>"
        ));
        assert!(is_summary_text(
            "<subagent_notification>done</subagent_notification>\nFinal answer"
        ));
    }
}
